use std::io::BufRead;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use orkai::paths::{HOME_ENV, Home};
use orkai::pwa::bridge;
use orkai::pwa::crypto::{self, Secret};
use orkai::store::Store;
use orkai::update::BASE_URL_ENV;
use orkai::util::now_ms;
use serde_json::Value;

const UNREACHABLE: &str = "http://127.0.0.1:1";
const QUICK: &str = "20";

static FIXTURES: AtomicU32 = AtomicU32::new(0);

struct Octos {
    dir: PathBuf,
    server: Child,
    port: u16,
    secret: Secret,
}

impl Drop for Octos {
    fn drop(&mut self) {
        drop(self.server.stdin.take());
        let _ = self.server.kill();
        let _ = self.server.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Octos {
    fn here(&self) -> PathBuf {
        self.dir.join("here")
    }

    fn link(&self) -> String {
        bridge::pairing_link(&format!("http://127.0.0.1:{}", self.port), &self.secret)
    }

    fn run(&self, home: PathBuf, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_orkai"))
            .args(args)
            .env(HOME_ENV, home)
            .env(BASE_URL_ENV, UNREACHABLE)
            .env("CLAUDE_CONFIG_DIR", self.dir.join("claude"))
            .env("CODEX_HOME", self.dir.join("codex"))
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn local(&self, args: &[&str]) -> Output {
        self.run(self.here(), args)
    }

    fn remote(&self, args: &[&str]) -> Output {
        let mut all = vec!["--device", "far"];
        all.extend_from_slice(args);
        self.run(self.here(), &all)
    }

    fn json(&self, output: Output) -> Value {
        assert!(output.status.success(), "{}{}", text(&output.stdout), text(&output.stderr));
        serde_json::from_str(&text(&output.stdout)).unwrap()
    }

    fn sessions(&self, device: bool) -> Vec<String> {
        let output = if device { self.remote(&["--json", "state"]) } else { self.local(&["--json", "state"]) };
        self.json(output)["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["name"].as_str().unwrap().to_string())
            .collect()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn octos(tag: &str) -> Octos {
    let number = FIXTURES.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("octo-on-device-{tag}-{}-{}-{number}", std::process::id(), now_ms()));
    std::fs::create_dir_all(dir.join("claude")).unwrap();
    std::fs::create_dir_all(dir.join("codex")).unwrap();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    assert!(
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir.join("work"))
            .args(["init", "-q", "-b", "main"])
            .status()
            .unwrap()
            .success()
    );
    Store::open(Home::at(dir.join("here"))).unwrap();
    let there = Store::open(Home::at(dir.join("there"))).unwrap();
    there.create_session("only-there").unwrap();
    let installed = env!("CARGO_BIN_EXE_orkai");
    orkai::fsutil::write_json_atomic(
        &there.home().config_file(),
        &serde_json::json!({ "claude_command": installed, "codex_command": installed }),
    )
    .unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_orkai"))
        .args(["__serve", "--port", "0"])
        .env(HOME_ENV, dir.join("there"))
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("CODEX_HOME", dir.join("codex"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(server.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let (port, secret) = orkai::pwa::serve::parse_ready(&line).expect("the server says where it listens");
    let octos = Octos { dir, server, port, secret };
    let added = octos.local(&["--json", "device", "add", &octos.link(), "--wait", QUICK]);
    assert!(added.status.success(), "{}{}", text(&added.stdout), text(&added.stderr));
    let id = octos.json(added)["id"].as_str().unwrap().to_string();
    let renamed = octos.local(&["device", "rename", &id, "far"]);
    assert!(renamed.status.success(), "{}", text(&renamed.stderr));
    octos
}

#[test]
fn state_shows_the_other_octo_and_not_this_one() {
    let octos = octos("state");
    assert!(!octos.sessions(false).contains(&"only-there".to_string()));
    let far = octos.sessions(true);
    assert!(far.contains(&"only-there".to_string()), "{far:?}");

    let plain = octos.remote(&["state"]);
    assert!(plain.status.success(), "{}", text(&plain.stderr));
    assert!(text(&plain.stdout).contains("session only-there"), "{}", text(&plain.stdout));
}

#[test]
fn a_request_runs_on_the_other_octo_and_prints_its_answer_like_a_local_run() {
    let octos = octos("message");
    let created = octos.remote(&["session", "new", "team"]);
    assert!(created.status.success(), "{}", text(&created.stderr));
    assert_eq!(text(&created.stdout).trim(), "session team created");
    assert!(octos.sessions(true).contains(&"team".to_string()));
    assert!(!octos.sessions(false).contains(&"team".to_string()), "this Octo was left alone");

    let again = octos.remote(&["session", "new", "team"]);
    assert!(!again.status.success(), "the error of the other Octo is an error here too");
    assert!(!text(&again.stderr).is_empty());

    let local = octos.local(&["--json", "session", "new", "team"]);
    let remote = octos.remote(&["--json", "session", "new", "second"]);
    let (local, remote) = (octos.json(local), octos.json(remote));
    assert_eq!(local[0]["type"], remote[0]["type"]);
    assert_eq!(remote[0]["tone"], "success");
}

#[test]
fn lists_and_patches_read_the_other_octo() {
    let octos = octos("list");
    let work = octos.dir.join("work").to_string_lossy().into_owned();
    let added = octos.remote(&["routine", "add", "nightly", "--daily", "09:00", "-C", &work, "-i", "update deps"]);
    assert!(added.status.success(), "{}{}", text(&added.stdout), text(&added.stderr));

    let there = octos.json(octos.remote(&["--json", "routine", "list"]));
    assert_eq!(there.as_array().unwrap().len(), 1);
    assert_eq!(there[0]["name"], "nightly");
    assert_eq!(octos.json(octos.local(&["--json", "routine", "list"])), serde_json::json!([]));

    let id = there[0]["id"].to_string();
    let edited = octos.remote(&["routine", "edit", &id, "--name", "weekly"]);
    assert!(edited.status.success(), "{}{}", text(&edited.stdout), text(&edited.stderr));
    let there = octos.json(octos.remote(&["--json", "routine", "list"]));
    assert_eq!(there[0]["name"], "weekly");

    let shown = octos.json(octos.remote(&["--json", "routine", "show", &id]));
    assert_eq!(shown[0]["type"], "routine");
    assert_eq!((shown[0]["name"].as_str(), shown[0]["folder"].as_str()), (Some("weekly"), Some(work.as_str())));
    assert_eq!(shown[0]["instruction"], "update deps", "an edit keeps what it was not asked to change");
}

#[test]
fn a_bot_is_made_listed_and_edited_on_the_other_octo_and_not_on_this_one() {
    let octos = octos("bot");
    let work = octos.dir.join("work").to_string_lossy().into_owned();
    let added = octos.remote(&["--json", "bot", "add", "nightly", "-C", &work, "-i", "update deps", "--cap", "2.50"]);
    assert!(added.status.success(), "{}{}", text(&added.stdout), text(&added.stderr));
    let made = octos.json(added);
    assert_eq!((made[0]["type"].as_str(), made[0]["dailyCap"].as_u64()), (Some("bot"), Some(2_500_000)));
    let id = made[0]["id"].to_string();

    let there = octos.json(octos.remote(&["--json", "bot", "list"]));
    assert_eq!(there[0]["bots"][0]["name"], "nightly");
    assert_eq!(octos.json(octos.local(&["--json", "bot", "list"]))[0]["bots"], serde_json::json!([]));

    let edited = octos.remote(&["bot", "edit", &id, "--name", "weekly", "--no-cap"]);
    assert!(edited.status.success(), "{}{}", text(&edited.stdout), text(&edited.stderr));
    let shown = octos.json(octos.remote(&["--json", "bot", "show", &id]));
    assert_eq!((shown[0]["name"].as_str(), shown[0]["instructions"].as_str()), (Some("weekly"), Some("update deps")));
    assert!(shown[0]["dailyCap"].is_null());
    let removed = octos.remote(&["bot", "rm", &id]);
    assert!(removed.status.success());
    assert!(!octos.remote(&["bot", "show", &id]).status.success());
}

#[test]
fn a_folder_is_taken_as_written_on_the_other_computer() {
    let octos = octos("folder");
    let relative = octos.remote(&["routine", "add", "a", "--daily", "09:00", "-C", "work"]);
    assert!(!relative.status.success());
    assert!(text(&relative.stderr).contains("full path"), "{}", text(&relative.stderr));
    let folders = octos.json(octos.remote(&["--json", "folders", &octos.dir.to_string_lossy()]));
    let names: Vec<&str> =
        folders[0]["dirs"].as_array().unwrap().iter().filter_map(|dir| dir["name"].as_str()).collect();
    assert!(names.contains(&"work"), "{names:?}");
}

#[test]
fn an_unknown_device_fails_listing_the_known_ones() {
    let octos = octos("unknown");
    let output = octos.run(octos.here(), &["--device", "nowhere", "state"]);
    assert!(!output.status.success());
    let message = text(&output.stderr);
    assert!(message.contains("no device is called nowhere") && message.contains("far ("), "{message}");

    let json = octos.run(octos.here(), &["--json", "--device", "nowhere", "state"]);
    assert!(!json.status.success());
    assert!(text(&json.stdout).contains("no device is called nowhere"), "{}", text(&json.stdout));
}

#[test]
fn commands_with_no_message_to_carry_them_fail_instead_of_running_here() {
    let octos = octos("local");
    for (args, name) in [
        (&["settings", "show"][..], "settings"),
        (&["agents", "list"], "agents"),
        (&["defender", "status"], "defender"),
        (&["commit", "1", "abc"], "commit"),
        (&["ls"], "ls"),
        (&["home"], "home"),
    ] {
        let output = octos.remote(args);
        assert!(!output.status.success(), "{args:?}");
        assert!(text(&output.stderr).contains(name), "{args:?}: {}", text(&output.stderr));
        assert!(text(&output.stderr).contains("cannot run on a device yet"), "{args:?}: {}", text(&output.stderr));
        assert!(text(&output.stdout).is_empty(), "{args:?} printed something");
    }
    let device = octos.remote(&["device", "list"]);
    assert!(!device.status.success());
    assert!(text(&device.stderr).contains("leave out --device"), "{}", text(&device.stderr));
}

#[test]
fn a_device_that_does_not_know_this_computer_says_so_instead_of_waiting() {
    let octos = octos("unpaired");
    let stranger = bridge::pairing_link(&format!("http://127.0.0.1:{}", octos.port), &crypto::secret().unwrap());
    let added = octos.local(&["--json", "device", "add", &stranger, "--wait", QUICK]);
    let id = octos.json(added)["id"].as_str().unwrap().to_string();
    let output = octos.run(octos.here(), &["--device", &id, "state"]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("no longer paired"), "{}", text(&output.stderr));
}

#[test]
fn text_is_sent_to_an_agent_of_the_other_octo_and_a_missing_one_is_refused() {
    let octos = octos("send");
    let missing = octos.remote(&["send", "9", "hello"]);
    assert!(!missing.status.success());
    assert!(text(&missing.stderr).contains("agent 9 not found on far"), "{}", text(&missing.stderr));
    let missing = octos.run(octos.here(), &["--json", "--device", "far", "send", "9", "hello"]);
    assert!(!missing.status.success());
    assert!(text(&missing.stdout).contains("agent 9 not found"), "{}", text(&missing.stdout));
}

#[test]
fn attach_to_a_device_needs_a_terminal_and_never_prints_json() {
    let octos = octos("attach");
    let output = octos.run(octos.here(), &["--json", "--device", "far", "attach", "1"]);
    assert!(!output.status.success());
    assert!(text(&output.stdout).contains("attach"), "{}", text(&output.stdout));
}

#[test]
fn text_typed_on_a_device_reaches_the_terminal_of_its_agent() {
    let octos = octos("typed");
    let work = octos.dir.join("work").to_string_lossy().into_owned();
    let started = octos.remote(&["start", "--kind", "terminal", "-C", &work]);
    assert!(started.status.success(), "{}{}", text(&started.stdout), text(&started.stderr));
    let id = wait_for_agent(&octos);
    let sent = octos.remote(&["--json", "send", &id.to_string(), "echo", "marker-from-a-device"]);
    assert_eq!(octos.json(sent), serde_json::json!({ "id": id, "submitted": true }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let logs = octos.run(octos.dir.join("there"), &["logs", &id.to_string()]);
        if text(&logs.stdout).matches("marker-from-a-device").count() >= 2 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the agent never ran the typed command: {}", text(&logs.stdout));
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let stopped = octos.remote(&["agent", "stop", &id.to_string()]);
    assert!(stopped.status.success(), "{}", text(&stopped.stderr));
}

fn wait_for_agent(octos: &Octos) -> u64 {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let state = octos.json(octos.remote(&["--json", "state"]));
        if let Some(agent) = state["agents"].as_array().and_then(|agents| agents.first())
            && agent["starting"] == false
            && agent["state"] != "lost"
        {
            return agent["id"].as_u64().unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "the agent never came up");
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}
