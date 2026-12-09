use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use orkai::paths::HOME_ENV;
use orkai::util::now_ms;
use orkai::vault::BACKEND_ENV;
use serde_json::Value;

#[allow(dead_code)]
#[path = "../src/telegram/fake.rs"]
mod fake;

use fake::Fake;

const TOKEN: &str = "123456:abcdefghijklmnopqrstuvwxyz_-0123";
const API_ENV: &str = "OCTO_TELEGRAM_API";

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
    let dir = std::env::temp_dir().join(format!("octo-cli-channel-{}-{}-{number}", std::process::id(), now_ms()));
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let installed = env!("CARGO_BIN_EXE_orkai");
    let config = serde_json::json!({ "claude_command": installed, "codex_command": installed });
    std::fs::write(dir.join("home").join("config.json"), config.to_string()).unwrap();
    Fixture { dir }
}

fn run(fx: &Fixture, api: &str, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orkai"))
        .args(args)
        .env(HOME_ENV, fx.dir.join("home"))
        .env(BACKEND_ENV, "file")
        .env(API_ENV, api)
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

fn succeeds(fx: &Fixture, api: &str, args: &[&str], stdin: Option<&str>) -> Value {
    let output = run(fx, api, args, stdin);
    assert!(output.status.success(), "{args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("stdout is not one JSON document ({err}): {text}"))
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

fn holds(data: &[u8], text: &str) -> bool {
    data.windows(text.len()).any(|window| window == text.as_bytes())
}

#[test]
fn the_token_comes_on_stdin_is_checked_with_telegram_and_never_shows_up_anywhere() {
    let fx = fixture();
    let fake = Fake::start(TOKEN);
    let api = fake.base();

    let before = succeeds(&fx, &api, &["channel", "telegram", "status", "--json"], None);
    assert_eq!(before[0]["type"], "telegram");
    assert_eq!(before[0]["configured"], false);
    assert_eq!(before[0]["enabled"], false);

    let set = succeeds(&fx, &api, &["channel", "telegram", "set-token", "--json"], Some(&format!("{TOKEN}\n")));
    assert_eq!(set[0]["configured"], true);
    assert_eq!(set[0]["enabled"], true);
    assert_eq!(set[0]["username"], "octo_test_bot");
    assert!(fake.paths().iter().any(|path| path == &format!("/bot{TOKEN}/getMe")));

    let status = run(&fx, &api, &["channel", "telegram", "status", "--json"], None);
    let text = String::from_utf8_lossy(&status.stdout).into_owned();
    assert!(!text.contains(TOKEN) && !text.contains("token"), "{text}");
    let readable = run(&fx, &api, &["channel", "telegram", "status"], None);
    let readable = String::from_utf8_lossy(&readable.stdout).into_owned();
    assert!(readable.contains("@octo_test_bot") && readable.contains("on") && !readable.contains(TOKEN), "{readable}");

    let link = succeeds(&fx, &api, &["channel", "telegram", "link", "--json"], None);
    assert_eq!(link[0]["type"], "telegramLink");
    let code = link[0]["code"].as_str().unwrap();
    assert_eq!(code.len(), 6);
    let waiting = succeeds(&fx, &api, &["channel", "telegram", "status", "--json"], None);
    assert!(waiting[0]["linkingUntil"].is_u64());
    assert!(
        !String::from_utf8_lossy(&run(&fx, &api, &["channel", "telegram", "status", "--json"], None).stdout)
            .contains(code)
    );

    let off = succeeds(&fx, &api, &["channel", "telegram", "off", "--json"], None);
    assert_eq!(off[0]["enabled"], false);
    let on = succeeds(&fx, &api, &["channel", "telegram", "on", "--json"], None);
    assert_eq!(on[0]["enabled"], true);
    let approvals = succeeds(&fx, &api, &["channel", "telegram", "approvals", "on", "--json"], None);
    assert_eq!(approvals[0]["approvals"], true);
    let unknown_bot = run(&fx, &api, &["channel", "telegram", "default-bot", "9"], None);
    assert!(!unknown_bot.status.success());
    let unknown_contact = run(&fx, &api, &["channel", "telegram", "rm-contact", "5"], None);
    assert!(!unknown_contact.status.success());
    let contacts = succeeds(&fx, &api, &["channel", "telegram", "contacts", "--json"], None);
    assert!(contacts[0]["contacts"].as_array().unwrap().is_empty());

    for file in everything_under(&fx.dir) {
        let data = std::fs::read(&file).unwrap();
        assert!(!holds(&data, TOKEN), "{} holds the token", file.display());
    }

    let removed = succeeds(&fx, &api, &["channel", "telegram", "rm", "--json"], None);
    assert_eq!(removed[0]["configured"], false);
    assert_eq!(removed[0]["enabled"], false);
    assert!(!fx.dir.join("home").join("channels.json").exists());
}

#[test]
fn a_bad_token_is_refused_before_it_is_kept_and_a_token_cannot_be_given_as_an_argument() {
    let fx = fixture();
    let fake = Fake::start(TOKEN);
    let api = fake.base();
    let malformed = run(&fx, &api, &["channel", "telegram", "set-token"], Some("not a token\n"));
    assert!(!malformed.status.success());
    assert!(fake.paths().is_empty(), "a malformed token is not even sent to Telegram");
    let wrong = "999999:wrongwrongwrongwrongwrongwrong";
    let refused = run(&fx, &api, &["channel", "telegram", "set-token"], Some(&format!("{wrong}\n")));
    assert!(!refused.status.success());
    let shown = format!("{}{}", String::from_utf8_lossy(&refused.stdout), String::from_utf8_lossy(&refused.stderr));
    assert!(!shown.contains(wrong), "{shown}");
    let argument = run(&fx, &api, &["channel", "telegram", "set-token", TOKEN], None);
    assert!(!argument.status.success());
    let status = succeeds(&fx, &api, &["channel", "telegram", "status", "--json"], None);
    assert_eq!(status[0]["configured"], false);
    let link = run(&fx, &api, &["channel", "telegram", "link"], None);
    assert!(!link.status.success(), "a code needs a token first");
}
