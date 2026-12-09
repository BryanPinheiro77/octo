use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use orkai::paths::HOME_ENV;
use orkai::util::now_ms;
use orkai::vault::BACKEND_ENV;
use serde_json::Value;

#[allow(dead_code)]
#[path = "../src/connectors/fake.rs"]
mod fake;

use fake::{Fake, Options};

const SECRET: &str = "sk-e2e-connector-secret";

struct Fixture {
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static FIXTURES: AtomicU32 = AtomicU32::new(0);

fn fixture() -> Fixture {
    let number = FIXTURES.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("octo-cli-connector-{}-{}-{number}", std::process::id(), now_ms()));
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let installed = env!("CARGO_BIN_EXE_orkai");
    let config = serde_json::json!({ "claude_command": installed, "codex_command": installed });
    std::fs::write(dir.join("home").join("config.json"), config.to_string()).unwrap();
    Fixture { dir }
}

fn run(fx: &Fixture, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orkai"))
        .args(args)
        .env(HOME_ENV, fx.dir.join("home"))
        .env(BACKEND_ENV, "file")
        .current_dir(&fx.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn json_of(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("stdout is not one JSON document ({err}): {text}"))
}

fn succeeds(fx: &Fixture, args: &[&str], stdin: Option<&str>) -> Value {
    let output = run(fx, args, stdin);
    assert!(output.status.success(), "{args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    json_of(&output)
}

fn everything_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            stack.extend(std::fs::read_dir(&path).unwrap().flatten().map(|entry| entry.path()));
        } else {
            files.push(path);
        }
    }
    files
}

#[test]
fn a_custom_server_is_added_with_an_api_key_from_stdin_tested_listed_and_removed() {
    let fx = fixture();
    let fake = Fake::start(Options { tools: 3, api_key: Some(SECRET.into()), ..Options::default() });
    let url = fake.mcp_url();

    let added = succeeds(
        &fx,
        &["connector", "add", &url, "--auth", "api-key", "--api-key-stdin", "--name", "Fake", "--json"],
        Some(&format!("{SECRET}\n")),
    );
    let connection = &added[0]["connections"][0];
    assert_eq!(connection["id"], "custom-1");
    assert_eq!(connection["status"], "connected");
    assert_eq!(connection["auth"], "api_key");
    assert!(added[0]["catalog"].as_array().unwrap().is_empty());
    assert_eq!(added[0]["connections"].as_array().unwrap().len(), 1);

    let tested = succeeds(&fx, &["connector", "test", "custom-1", "--json"], None);
    assert_eq!(tested[0]["type"], "connectorTest");
    assert_eq!(tested[0]["tools"], 3);

    let listed = succeeds(&fx, &["connector", "list", "--json"], None);
    assert_eq!(listed[0]["connections"].as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["connections"][0]["name"], "Fake");

    let readable = run(&fx, &["connector", "list"], None);
    let text = String::from_utf8_lossy(&readable.stdout).into_owned();
    assert!(text.contains("custom-1") && text.contains("connected") && text.contains("Fake"), "{text}");

    let disabled = succeeds(&fx, &["connector", "disable", "custom-1", "--json"], None);
    assert_eq!(disabled[0]["connections"][0]["status"], "disabled");
    let refused = run(&fx, &["connector", "test", "custom-1"], None);
    assert!(!refused.status.success());
    let enabled = succeeds(&fx, &["connector", "enable", "custom-1", "--json"], None);
    assert_eq!(enabled[0]["connections"][0]["status"], "connected");

    let removed = succeeds(&fx, &["connector", "rm", "custom-1", "--json"], None);
    assert!(removed[0]["connections"].as_array().unwrap().is_empty());
    let stored = std::fs::read_to_string(fx.dir.join("home").join("connectors.json")).unwrap();
    assert!(!stored.contains("custom-1\""), "{stored}");

    for file in everything_under(&fx.dir) {
        let data = std::fs::read(&file).unwrap();
        assert!(!data.windows(SECRET.len()).any(|window| window == SECRET.as_bytes()), "{}", file.display());
    }
    let seen = fake.seen_at("/mcp");
    assert!(seen.iter().all(|request| request.header("authorization") == Some(&format!("Bearer {SECRET}")[..])));
}

#[test]
fn adding_a_connector_prints_only_that_connector() {
    let fx = fixture();
    let fake = Fake::start(Options { tools: 1, api_key: Some(SECRET.into()), ..Options::default() });
    let url = fake.mcp_url();
    let first =
        succeeds(&fx, &["connector", "add", &url, "--auth", "api-key", "--api-key-stdin", "--json"], Some(SECRET));
    assert_eq!(first[0]["connections"].as_array().unwrap().len(), 1);
    let other = format!("{}/mcp?second=1", fake.base());
    let second =
        succeeds(&fx, &["connector", "add", &other, "--auth", "api-key", "--api-key-stdin", "--json"], Some(SECRET));
    let shown = second[0]["connections"].as_array().unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["id"], "custom-2");
    assert!(second[0]["catalog"].as_array().unwrap().is_empty());
    let listed = succeeds(&fx, &["connector", "list", "--json"], None);
    assert_eq!(listed[0]["connections"].as_array().unwrap().len(), 2);
    assert!(listed[0]["catalog"].as_array().unwrap().len() >= 30);
}

#[test]
fn the_key_never_shows_in_any_output_and_a_wrong_key_asks_for_a_new_login() {
    let fx = fixture();
    let fake = Fake::start(Options { tools: 1, api_key: Some(SECRET.into()), ..Options::default() });
    let url = fake.mcp_url();
    let added =
        run(&fx, &["connector", "add", &url, "--auth", "api-key", "--api-key-stdin", "--json"], Some("wrong-key\n"));
    assert!(added.status.success());
    let failed = run(&fx, &["connector", "test", "custom-1", "--json"], None);
    assert!(!failed.status.success());
    let shown = format!("{}{}", String::from_utf8_lossy(&failed.stdout), String::from_utf8_lossy(&failed.stderr));
    assert!(!shown.contains("wrong-key") && !shown.contains(SECRET), "{shown}");
    let listed = succeeds(&fx, &["connector", "list", "--json"], None);
    assert_eq!(listed[0]["connections"][0]["status"], "needs_login");
}

#[test]
fn the_key_cannot_be_given_as_an_argument_and_an_empty_stdin_is_refused() {
    let fx = fixture();
    let url = "https://mcp.example.com/mcp";
    assert!(!run(&fx, &["connector", "add", url, "--auth", "api-key", "--api-key", SECRET], None).status.success());
    let empty = run(&fx, &["connector", "add", url, "--auth", "api-key", "--api-key-stdin", "--json"], Some(""));
    assert!(!empty.status.success());
    let listed = succeeds(&fx, &["connector", "list", "--json"], None);
    assert!(listed[0]["connections"].as_array().unwrap().is_empty());
}

#[test]
fn the_catalog_lists_known_apps_and_filters_them() {
    let fx = fixture();
    let all = succeeds(&fx, &["connector", "catalog", "--json"], None);
    assert!(all.as_array().unwrap().len() >= 30);
    let github = succeeds(&fx, &["connector", "catalog", "--json", "github"], None);
    assert!(github.as_array().unwrap().iter().any(|entry| entry["id"] == "github"));
    let developer = succeeds(&fx, &["connector", "catalog", "--json", "--category", "developer"], None);
    assert!(developer.as_array().unwrap().iter().all(|entry| entry["category"] == "developer"));
}

#[test]
fn a_bot_can_name_the_connectors_it_uses() {
    let fx = fixture();
    let work = fx.dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let init = Command::new("git").args(["init", "-q"]).current_dir(&work).status().unwrap();
    assert!(init.success());
    let work = work.to_string_lossy().into_owned();
    let added = succeeds(
        &fx,
        &["bot", "add", "Helper", "-C", &work, "-i", "do the chores", "--connector", "github,notion", "--json"],
        None,
    );
    assert_eq!(added[0]["connectors"], serde_json::json!(["github", "notion"]));
}

#[test]
fn a_failed_command_names_its_reason_on_stderr_also_with_json() {
    let fx = fixture();
    let outside = fx.dir.join("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();
    let outside = outside.to_string_lossy().into_owned();
    let refused = run(&fx, &["bot", "add", "Helper", "-C", &outside, "-i", "chores", "--json"], None);
    assert!(!refused.status.success());
    let shown = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(shown.contains("is not inside a git repository"), "{shown}");
    assert!(json_of(&refused)[0]["text"].as_str().unwrap().contains("is not inside a git repository"));
}
