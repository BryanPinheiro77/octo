use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use orkai::model::{AgentKind, NewAgent};
use orkai::paths::{HOME_ENV, Home};
use orkai::store::Store;
use orkai::update::BASE_URL_ENV;
use orkai::util::now_ms;
use serde_json::{Value, json};

struct Fixture {
    dir: PathBuf,
    store: Store,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static FIXTURES: AtomicU32 = AtomicU32::new(0);

fn fixture() -> Fixture {
    let number = FIXTURES.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("octo-cli-json-{}-{}-{number}", std::process::id(), now_ms()));
    let store = Store::open(Home::at(dir.join("home"))).unwrap();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    Fixture { dir, store }
}

fn run_exe(exe: &Path, fx: &Fixture, args: &[&str]) -> Output {
    Command::new(exe)
        .args(args)
        .env(HOME_ENV, fx.store.home().root())
        .env(BASE_URL_ENV, "http://127.0.0.1:1")
        .current_dir(&fx.dir)
        .output()
        .unwrap()
}

fn run(fx: &Fixture, args: &[&str]) -> Output {
    run_exe(Path::new(env!("CARGO_BIN_EXE_orkai")), fx, args)
}

fn document(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("stdout is not one JSON document ({err}): {text}"))
}

fn succeeds(fx: &Fixture, args: &[&str]) -> Value {
    let output = run(fx, args);
    assert!(output.status.success(), "{args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    document(&output)
}

fn fails(fx: &Fixture, args: &[&str]) -> String {
    let output = run(fx, args);
    assert!(!output.status.success(), "{args:?} should fail");
    let value = document(&output);
    assert_eq!(value.as_object().unwrap().len(), 1, "{value}");
    value["error"].as_str().unwrap_or_else(|| panic!("no error field in {value}")).to_string()
}

fn stored_agent(fx: &Fixture) -> u32 {
    fx.store
        .create_agent(NewAgent {
            session: "team".into(),
            name: "lead".into(),
            kind: AgentKind::Terminal,
            cwd: fx.dir.join("work"),
            task: "write tests".into(),
        })
        .unwrap()
        .id
}

fn copy_as(fx: &Fixture, file_name: &str) -> PathBuf {
    let dir = fx.dir.join(file_name.replace('.', "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(file_name);
    std::fs::copy(env!("CARGO_BIN_EXE_orkai"), &exe).unwrap();
    exe
}

fn stdout_of(exe: &Path, fx: &Fixture, args: &[&str]) -> String {
    let output = run_exe(exe, fx, args);
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn the_program_name_follows_the_executable_file_name() {
    let fx = fixture();
    let octo = copy_as(&fx, if cfg!(windows) { "octo.exe" } else { "octo" });
    let orkai = copy_as(&fx, if cfg!(windows) { "orkai.exe" } else { "orkai" });

    let version = stdout_of(&octo, &fx, &["--version"]);
    assert!(version.starts_with("octo "), "{version}");
    let version = stdout_of(&orkai, &fx, &["--version"]);
    assert!(version.starts_with("orkai "), "{version}");

    let help = stdout_of(&octo, &fx, &["--help"]);
    assert!(help.contains("Usage: octo"), "{help}");
    assert!(help.contains("Octo CLI"), "{help}");
    let help = stdout_of(&orkai, &fx, &["--help"]);
    assert!(help.contains("Usage: orkai"), "{help}");

    let help = stdout_of(&octo, &fx, &["ls", "--help"]);
    assert!(help.contains("Usage: octo ls"), "{help}");
}

#[test]
fn the_json_flag_works_before_and_after_the_subcommand() {
    let fx = fixture();
    stored_agent(&fx);
    let after = succeeds(&fx, &["ls", "--json"]);
    let before = succeeds(&fx, &["--json", "ls"]);
    assert_eq!(after, before);
}

#[test]
fn ls_json_keeps_its_shape() {
    let fx = fixture();
    assert_eq!(succeeds(&fx, &["ls", "--json"]), json!([]));
    let id = stored_agent(&fx);
    let listing = succeeds(&fx, &["ls", "--json"]);
    let agent = &listing[0];
    assert_eq!(agent["id"], id);
    assert_eq!(agent["session"], "team");
    assert_eq!(agent["name"], "lead");
    assert_eq!(agent["kind"], "terminal");
    assert_eq!(agent["state"], "lost");
    assert_eq!(agent["task"], "write tests");
    assert!(agent["created_at_ms"].is_u64());
    for field in ["cwd", "project", "branch", "parent", "activity", "test"] {
        assert!(agent.get(field).is_some(), "missing {field}");
    }
    assert!(succeeds(&fx, &["ls", "--json", "-s", "other"]).as_array().unwrap().is_empty());
}

#[test]
fn ls_without_json_stays_human_readable() {
    let fx = fixture();
    let output = run(&fx, &["ls"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "no agents");
}

#[test]
fn sessions_json_lists_each_session_with_its_agent_count() {
    let fx = fixture();
    stored_agent(&fx);
    let sessions = succeeds(&fx, &["sessions", "--json"]);
    let team = sessions.as_array().unwrap().iter().find(|session| session["name"] == "team").unwrap();
    assert_eq!(team["agents"], 1);
}

#[test]
fn home_json_prints_the_data_directory() {
    let fx = fixture();
    let value = succeeds(&fx, &["home", "--json"]);
    assert_eq!(Path::new(value["path"].as_str().unwrap()), fx.store.home().root());
}

#[test]
fn recover_json_reports_nothing_to_recover_on_an_empty_home() {
    let fx = fixture();
    assert_eq!(succeeds(&fx, &["recover", "--json"]), json!({ "recovered": [], "failed": [] }));
}

#[test]
fn logs_json_returns_the_recorded_lines() {
    let fx = fixture();
    let id = stored_agent(&fx);
    let value = succeeds(&fx, &["logs", &id.to_string(), "--json", "-n", "5"]);
    assert_eq!(value, json!({ "id": id, "lines": [] }));
}

#[test]
fn rm_json_removes_a_stopped_agent() {
    let fx = fixture();
    let id = stored_agent(&fx);
    let value = succeeds(&fx, &["rm", &id.to_string(), "--json"]);
    assert_eq!(value, json!({ "id": id, "worktree": null }));
    assert!(succeeds(&fx, &["ls", "--json"]).as_array().unwrap().is_empty());
}

#[test]
fn pwa_stop_json_reports_the_pwa_as_off() {
    let fx = fixture();
    let value = succeeds(&fx, &["pwa", "--stop", "--json"]);
    assert_eq!(value, json!({ "state": "off", "tunnel": null, "link": null }));
}

#[test]
fn failures_print_the_error_as_json_and_exit_non_zero() {
    let fx = fixture();
    let missing = "999";
    assert!(fails(&fx, &["kill", missing, "--json"]).contains("not found"));
    assert!(fails(&fx, &["rm", missing, "--json"]).contains("not found"));
    assert!(fails(&fx, &["send", "--json", missing, "hi"]).contains("not found"));
    assert!(fails(&fx, &["wait", missing, "--json"]).contains("not found"));
    assert!(fails(&fx, &["logs", missing, "--json"]).contains("not found"));
    assert!(fails(&fx, &["--json", "new", "-k", "nope"]).contains("kind must be one of"));
    assert!(fails(&fx, &["trust", "--json", "-C", fx.dir.join("work").to_str().unwrap()]).len() > 1);
    assert!(!fails(&fx, &["update", "--json"]).is_empty());
}

#[test]
fn json_is_refused_by_the_interactive_commands() {
    let fx = fixture();
    let id = stored_agent(&fx).to_string();
    assert!(fails(&fx, &["attach", &id, "--json"]).contains("--json is not supported by attach"));
    assert!(fails(&fx, &["mcp", "--json"]).contains("--json is not supported by mcp"));
    assert!(fails(&fx, &["--json"]).contains("--json is not supported"));
}

#[test]
fn errors_stay_on_stderr_without_json() {
    let fx = fixture();
    let output = run(&fx, &["kill", "999"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not found"));
}
