use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use orkai::client;
use orkai::fsutil;
use orkai::model::{AgentKind, ExitInfo, NewAgent};
use orkai::paths::{HOME_ENV, Home};
use orkai::protocol::ClientMsg;
use orkai::routines;
use orkai::store::Store;
use orkai::util::now_ms;
use serde_json::{Value, json};

struct Fixture {
    dir: PathBuf,
    store: Store,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for record in self.store.list_agents().unwrap_or_default() {
            if let Ok(Some(runtime)) = self.store.read_runtime(record.id) {
                let _ = client::deliver(&runtime, &ClientMsg::Kill);
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static FIXTURES: AtomicU32 = AtomicU32::new(0);

fn fixture() -> Fixture {
    let number = FIXTURES.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("octo-cli-call-{}-{}-{number}", std::process::id(), now_ms()));
    let store = Store::open(Home::at(dir.join("home"))).unwrap();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    std::fs::create_dir_all(dir.join("claude")).unwrap();
    std::fs::create_dir_all(dir.join("codex")).unwrap();
    Fixture { dir, store }
}

impl Fixture {
    fn work(&self) -> String {
        self.dir.join("work").to_string_lossy().into_owned()
    }

    fn agent(&self, kind: AgentKind, name: &str) -> u32 {
        self.store
            .create_agent(NewAgent {
                session: "team".into(),
                name: name.into(),
                kind,
                cwd: self.dir.join("work"),
                task: "write tests".into(),
            })
            .unwrap()
            .id
    }
}

impl Fixture {
    fn stopped_agent(&self, kind: AgentKind, name: &str) -> u32 {
        let id = self.agent(kind, name);
        let exit = ExitInfo { code: Some(0), error: None, at_ms: now_ms() };
        fsutil::write_json_atomic(&self.store.home().exit_file(id), &exit).unwrap();
        id
    }
}

fn run(fx: &Fixture, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_orkai"))
        .args(args)
        .env(HOME_ENV, fx.store.home().root())
        .env("CLAUDE_CONFIG_DIR", fx.dir.join("claude"))
        .env("CODEX_HOME", fx.dir.join("codex"))
        .current_dir(&fx.dir)
        .output()
        .unwrap()
}

fn replies(output: &Output) -> Vec<Value> {
    let text = String::from_utf8_lossy(&output.stdout);
    let value: Value =
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("stdout is not one JSON document ({err}): {text}"));
    value.as_array().unwrap_or_else(|| panic!("not an array: {value}")).clone()
}

fn succeeds(fx: &Fixture, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let output = run(fx, &all);
    assert!(output.status.success(), "{args:?} failed: {}{}", text(&output.stdout), text(&output.stderr));
    replies(&output)
}

fn fails(fx: &Fixture, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let output = run(fx, &all);
    assert!(!output.status.success(), "{args:?} should fail: {}", text(&output.stdout));
    let value: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    match value {
        Value::Array(list) => list,
        other => vec![other],
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn notice_text(replies: &[Value]) -> String {
    replies.iter().filter(|reply| reply["type"] == "notice").map(|reply| reply["text"].as_str().unwrap()).collect()
}

fn tone(replies: &[Value]) -> &str {
    replies[0]["tone"].as_str().unwrap()
}

#[test]
fn call_runs_any_request_and_prints_the_replies_as_one_array() {
    let fx = fixture();
    let replies = succeeds(&fx, &["call", r#"{"type":"session","name":"crew"}"#]);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["type"], "notice");
    assert_eq!(tone(&replies), "success");
    assert!(fx.store.load_sessions().unwrap().iter().any(|session| session.name == "crew"));

    let trash = succeeds(&fx, &["call", r#"{"type":"trash"}"#]);
    assert_eq!(trash[0]["type"], "trash");
}

#[test]
fn call_without_json_prints_notices_as_text_and_other_replies_as_pretty_json() {
    let fx = fixture();
    let output = run(&fx, &["call", r#"{"type":"session","name":"crew"}"#]);
    assert!(output.status.success());
    assert_eq!(text(&output.stdout).trim(), "session crew created");
    let output = run(&fx, &["call", r#"{"type":"trash"}"#]);
    let shown: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    assert_eq!(shown["type"], "trash");
}

#[test]
fn call_refuses_an_invalid_request_before_doing_anything() {
    let fx = fixture();
    for invalid in ["{nope", r#"{"type":"nothing"}"#, r#"{"type":"stop"}"#, ""] {
        let reply = fails(&fx, &["call", invalid]);
        assert_eq!(reply.len(), 1, "{reply:?}");
        assert!(reply[0]["error"].as_str().unwrap().starts_with("invalid request: "), "{reply:?}");
    }
    let output = run(&fx, &["call", "{nope"]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("invalid request"));
    assert!(output.stdout.is_empty());
}

#[test]
fn an_error_or_warning_notice_fails_the_command_but_the_replies_are_still_printed() {
    let fx = fixture();
    succeeds(&fx, &["session", "new", "crew"]);
    let again = fails(&fx, &["session", "new", "crew"]);
    assert_eq!(again[0]["type"], "notice");
    assert_eq!(again[0]["tone"], "error");

    let warning = fails(&fx, &["queue", "add", "999", "hello"]);
    assert_eq!(warning[0]["tone"], "warn");

    let output = run(&fx, &["session", "new", "crew"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[test]
fn state_json_is_the_overview_the_app_shows() {
    let fx = fixture();
    let id = fx.agent(AgentKind::Terminal, "lead");
    let output = run(&fx, &["state", "--json"]);
    assert!(output.status.success());
    let overview: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    assert!(overview.is_object());
    for field in ["host", "now", "session", "sessions", "agents", "kinds", "routines", "profiles", "trash", "handoff"] {
        assert!(overview.get(field).is_some(), "missing {field}");
    }
    assert!(overview["now"].as_u64().unwrap() > 0);
    let agent = overview["agents"].as_array().unwrap().iter().find(|agent| agent["id"] == id).unwrap();
    assert_eq!(agent["name"], "lead");
    assert_eq!(agent["session"], "team");
    assert_eq!(agent["kind"], "terminal");
    let team = overview["sessions"].as_array().unwrap().iter().find(|session| session["name"] == "team").unwrap();
    assert_eq!(team["name"], "team");
}

#[test]
fn state_without_json_is_a_short_summary() {
    let fx = fixture();
    let output = run(&fx, &["state"]);
    assert!(output.status.success());
    let shown = text(&output.stdout);
    assert!(shown.contains("no agents"), "{shown}");
    fx.agent(AgentKind::Terminal, "lead");
    let shown = text(&run(&fx, &["state"]).stdout);
    assert!(shown.contains("lead"), "{shown}");
    assert!(shown.contains("0 in the trash"), "{shown}");
}

#[test]
fn agent_rename_and_move_change_the_stored_agent() {
    let fx = fixture();
    let id = fx.agent(AgentKind::Terminal, "lead").to_string();
    succeeds(&fx, &["agent", "rename", &id, "chief"]);
    assert_eq!(fx.store.load_agent(id.parse().unwrap()).unwrap().name, "chief");
    succeeds(&fx, &["session", "new", "other"]);
    succeeds(&fx, &["agent", "move", &id, "other"]);
    assert_eq!(fx.store.load_agent(id.parse().unwrap()).unwrap().session, "other");
}

#[test]
fn agent_commands_report_what_cannot_be_done() {
    let fx = fixture();
    let id = fx.agent(AgentKind::Terminal, "lead").to_string();
    let renamed = fails(&fx, &["agent", "rename", &id, ""]);
    assert_ne!(tone(&renamed), "success");
    let moved = fails(&fx, &["agent", "move", &id, "nowhere"]);
    assert_ne!(tone(&moved), "success");
    assert!(succeeds(&fx, &["agent", "rename", "999", "x"]).is_empty());
}

#[test]
fn agent_remove_and_erase_take_a_stopped_agent_away() {
    let fx = fixture();
    let first = fx.stopped_agent(AgentKind::Terminal, "one").to_string();
    let second = fx.stopped_agent(AgentKind::Terminal, "two").to_string();
    let running = fails(&fx, &["agent", "remove", &fx.agent(AgentKind::Terminal, "live").to_string()]);
    assert_eq!(tone(&running), "warn");
    succeeds(&fx, &["agent", "remove", &first]);
    succeeds(&fx, &["agent", "erase", &second]);
    assert_eq!(fx.store.list_agents().unwrap().len(), 1);
}

#[test]
fn agent_read_commands_answer_or_explain() {
    let fx = fixture();
    let id = fx.agent(AgentKind::Terminal, "lead").to_string();
    let details = succeeds(&fx, &["agent", "details", &id]);
    assert_eq!(details[0]["type"], "details");
    let peek = succeeds(&fx, &["agent", "peek", &id, "--rows", "3"]);
    assert_eq!(peek[0]["type"], "peek");
    assert!(fails(&fx, &["agent", "diff", &id])[0]["type"].is_string());
    succeeds(&fx, &["agent", "seen", &id]);
    succeeds(&fx, &["agent", "pr-alerted", &id, "sig"]);
}

#[test]
fn session_commands_create_rename_delete_and_recover() {
    let fx = fixture();
    succeeds(&fx, &["session", "new", "crew"]);
    let renamed = succeeds(&fx, &["session", "rename", "crew", "squad"]);
    assert!(notice_text(&renamed).contains("squad"));
    let names: Vec<String> = fx.store.load_sessions().unwrap().into_iter().map(|session| session.name).collect();
    assert!(names.contains(&"squad".to_string()) && !names.contains(&"crew".to_string()));
    succeeds(&fx, &["session", "recover", "squad"]);
    succeeds(&fx, &["session", "delete", "squad"]);
    assert!(fx.store.load_sessions().unwrap().iter().all(|session| session.name != "squad"));
    let missing = fails(&fx, &["session", "rename", "ghost", "x"]);
    assert_eq!(tone(&missing), "error");
}

#[test]
fn queue_commands_keep_the_messages_of_a_running_agent_in_order() {
    let fx = fixture();
    let id = fx.agent(AgentKind::Claude, "lead");
    let arg = id.to_string();
    succeeds(&fx, &["queue", "add", &arg, "first", "message"]);
    succeeds(&fx, &["queue", "add", &arg, "second"]);
    succeeds(&fx, &["queue", "add", &arg, "third"]);
    let texts =
        || -> Vec<String> { fx.store.read_queue(id).unwrap().items().iter().map(|item| item.text.clone()).collect() };
    assert_eq!(texts(), ["first message", "second", "third"]);
    let ids: Vec<u64> = fx.store.read_queue(id).unwrap().items().iter().map(|item| item.id).collect();
    succeeds(&fx, &["queue", "move", &arg, &ids[2].to_string(), "-1"]);
    assert_eq!(texts(), ["first message", "third", "second"]);
    succeeds(&fx, &["queue", "edit", &arg, &ids[0].to_string(), "changed"]);
    succeeds(&fx, &["queue", "rm", &arg, &ids[1].to_string()]);
    assert_eq!(texts(), ["changed", "third"]);
}

#[test]
fn queue_commands_refuse_an_agent_that_cannot_take_messages() {
    let fx = fixture();
    let shell = fx.agent(AgentKind::Terminal, "shell").to_string();
    assert_eq!(tone(&fails(&fx, &["queue", "add", &shell, "hello"])), "warn");
    assert_eq!(tone(&fails(&fx, &["queue", "add", "999", "hello"])), "warn");
    let lead = fx.agent(AgentKind::Claude, "lead").to_string();
    assert_eq!(tone(&fails(&fx, &["queue", "rm", &lead, "42"])), "warn");
    assert!(fx.store.read_queue(lead.parse().unwrap()).unwrap().items().is_empty());
}

#[test]
fn trash_commands_list_restore_purge_and_empty() {
    let fx = fixture();
    let listed = succeeds(&fx, &["trash", "list"]);
    assert_eq!(listed[0]["type"], "trash");
    assert!(listed[0]["items"].as_array().unwrap().is_empty());
    fx.stopped_agent(AgentKind::Terminal, "lead");
    succeeds(&fx, &["session", "delete", "team"]);
    let listed = succeeds(&fx, &["trash", "list"]);
    let items = listed[0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{listed:?}");
    let id = items[0]["id"].as_u64().unwrap().to_string();
    succeeds(&fx, &["trash", "restore", &id]);
    assert!(succeeds(&fx, &["trash", "list"])[0]["items"].as_array().unwrap().is_empty());
    assert!(fx.store.load_sessions().unwrap().iter().any(|session| session.name == "team"));
    succeeds(&fx, &["session", "delete", "team"]);
    let id = succeeds(&fx, &["trash", "list"])[0]["items"][0]["id"].as_u64().unwrap().to_string();
    succeeds(&fx, &["trash", "purge", &id]);
    assert!(succeeds(&fx, &["trash", "list"])[0]["items"].as_array().unwrap().is_empty());
    succeeds(&fx, &["trash", "empty"]);
}

#[test]
fn trash_commands_fail_on_an_item_that_is_not_there() {
    let fx = fixture();
    assert_ne!(tone(&fails(&fx, &["trash", "restore", "42"])), "success");
    assert_ne!(tone(&fails(&fx, &["trash", "purge", "42"])), "success");
}

#[test]
fn folder_commands_browse_search_and_make_folders() {
    let fx = fixture();
    let work = fx.work();
    std::fs::create_dir_all(fx.dir.join("work").join("alpha").join("needle-dir")).unwrap();
    let listed = succeeds(&fx, &["folders", &work]);
    assert_eq!(listed[0]["type"], "folders");
    assert!(listed[0]["dirs"].as_array().unwrap().iter().any(|dir| dir["name"] == "alpha"), "{listed:?}");
    let found = succeeds(&fx, &["folder-search", &work, "needle"]);
    assert_eq!(found[0]["type"], "folderSearch");
    assert!(!found[0]["hits"].as_array().unwrap().is_empty(), "{found:?}");
    let made = succeeds(&fx, &["make-folder", &work, "fresh"]);
    assert_eq!(made[0]["type"], "folderMade");
    assert!(fx.dir.join("work").join("fresh").is_dir());
    let again = succeeds(&fx, &["make-folder", &work, "fresh"]);
    assert_eq!(again[0]["problem"], "exists");
}

#[test]
fn search_answers_with_hits_even_when_nothing_matches() {
    let fx = fixture();
    fx.agent(AgentKind::Terminal, "lead");
    let result = succeeds(&fx, &["search", "no-such-text-anywhere"]);
    assert_eq!(result[0]["type"], "searchResults");
    assert!(result[0]["hits"].as_array().unwrap().is_empty());
    let agents = succeeds(&fx, &["search", "--want", "agents", "lead"]);
    assert_eq!(agents[0]["type"], "searchResults");
}

#[test]
fn skills_models_and_consumption_are_listed() {
    let fx = fixture();
    let models = succeeds(&fx, &["models", "claude"]);
    assert_eq!(models[0]["type"], "models");
    let skills = succeeds(&fx, &["skills", "claude", "-C", &fx.work()]);
    assert_eq!(skills[0]["type"], "skills");
    let consumption = succeeds(&fx, &["consumption"]);
    assert_eq!(consumption[0]["type"], "consumption");
}

#[test]
fn skill_run_race_and_start_refuse_what_cannot_start() {
    let fx = fixture();
    let unknown = fails(&fx, &["skill", "run", "claude", "no-such-skill", "-C", &fx.work()]);
    assert_eq!(tone(&unknown), "error");
    let race = fails(&fx, &["race", "-C", &fx.work(), "claude"]);
    assert_eq!(tone(&race), "error");
    let missing = fails(&fx, &["start", "-C", &fx.dir.join("nowhere").to_string_lossy(), "-k", "terminal", "ls"]);
    assert_ne!(tone(&missing), "success");
    let attach = fails(&fx, &["start", "-C", &fx.work(), "-k", "claude", "--attach", "missing.txt", "fix"]);
    assert_ne!(tone(&attach), "success");
    let session = fails(&fx, &["start", "-C", &fx.work(), "-s", "nope", "-k", "terminal", "ls"]);
    assert_eq!(tone(&session), "error");
    let profile = fails(&fx, &["start", "-C", &fx.work(), "--profile", "99", "-k", "terminal", "ls"]);
    assert_ne!(tone(&profile), "success");
    assert!(fx.store.list_agents().unwrap().is_empty());
}

#[test]
fn start_launches_an_agent_that_agent_stop_then_stops() {
    let fx = fixture();
    let started = succeeds(&fx, &["start", "-C", &fx.work(), "-k", "terminal", "-s", "default", "sleep"]);
    assert!(notice_text(&started).contains("started"), "{started:?}");
    let record = fx.store.list_agents().unwrap().pop().expect("the agent was recorded");
    assert_eq!((record.kind, record.session.as_str()), (AgentKind::Terminal, "default"));
    let stopped = succeeds(&fx, &["agent", "stop", &record.id.to_string()]);
    assert!(stopped.iter().all(|reply| reply["tone"] != "error"), "{stopped:?}");
}

#[test]
fn project_trust_reports_a_folder_that_is_not_a_repository() {
    let fx = fixture();
    let reply = fails(&fx, &["project", "trust", "-C", &fx.work()]);
    assert_eq!(tone(&reply), "error");
    assert_eq!(succeeds(&fx, &["agent", "seen", "999"]), Vec::<Value>::new());
}

#[test]
fn bad_arguments_exit_non_zero_without_touching_the_home() {
    let fx = fixture();
    for args in
        [&["agent", "stop", "nobody"][..], &["agent", "continue", "1", "--kind", "nope"], &["queue", "add", "1"]]
    {
        let output = run(&fx, args);
        assert!(!output.status.success(), "{args:?}");
    }
}

#[test]
fn running_a_command_does_not_start_the_background_work_of_the_hub() {
    let fx = fixture();
    let saved = json!({
        "type": "saveRoutine",
        "routine": {
            "name": "Nightly",
            "folder": fx.work(),
            "agent": "claude",
            "instruction": "update the dependencies",
            "schedule": { "kind": "daily", "at": 60 },
            "missed": "skip"
        }
    });
    succeeds(&fx, &["call", &saved.to_string()]);
    let file = routines::path(fx.store.home());
    let mut stored: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    stored["routines"][0]["nextDue"] = json!(1);
    std::fs::write(&file, stored.to_string()).unwrap();
    assert!(routines::load(fx.store.home()).routines()[0].due(now_ms()));

    succeeds(&fx, &["agent", "seen", "1"]);
    let output = run(&fx, &["state", "--json"]);
    assert!(output.status.success());
    std::thread::sleep(Duration::from_millis(1500));

    let after = routines::load(fx.store.home());
    assert!(after.routines()[0].due(now_ms()), "the routine is still waiting");
    assert!(after.routines()[0].last_run.is_none() && after.routines()[0].history.is_empty());
    assert!(fx.store.list_agents().unwrap().is_empty());
}
