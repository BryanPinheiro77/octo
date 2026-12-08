use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use orkai::paths::HOME_ENV;
use orkai::pwa::bridge;
use orkai::pwa::crypto;
use orkai::update::BASE_URL_ENV;
use orkai::util::now_ms;
use serde_json::Value;

const QUICK: &str = "8";
const UNREACHABLE: &str = "http://127.0.0.1:1";
const PASSWORD: &str = "s3cret-never-saved";

struct Fixture {
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static FIXTURES: AtomicU32 = AtomicU32::new(0);

fn fixture(tag: &str) -> Fixture {
    let number = FIXTURES.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("octo-cli-device-{tag}-{}-{}-{number}", std::process::id(), now_ms()));
    std::fs::create_dir_all(dir.join("home")).unwrap();
    Fixture { dir }
}

fn run(fx: &Fixture, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orkai"))
        .args(args)
        .env(HOME_ENV, fx.dir.join("home"))
        .env(BASE_URL_ENV, UNREACHABLE)
        .env("CLAUDE_CONFIG_DIR", fx.dir.join("claude"))
        .env("CODEX_HOME", fx.dir.join("codex"))
        .current_dir(&fx.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        pipe.write_all(text.as_bytes()).unwrap();
    }
    drop(pipe);
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(fx: &Fixture, args: &[&str]) -> Value {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let output = run(fx, &all, None);
    assert!(output.status.success(), "{args:?} failed: {}{}", text(&output.stdout), text(&output.stderr));
    serde_json::from_str(&text(&output.stdout)).unwrap()
}

fn unreachable_link() -> (String, String) {
    let secret = crypto::secret().unwrap();
    (bridge::pairing_link(UNREACHABLE, &secret), crypto::encode(&secret))
}

fn devices(fx: &Fixture) -> Vec<Value> {
    json(fx, &["device", "list", "--wait", QUICK])["devices"].as_array().unwrap().clone()
}

#[test]
fn no_device_is_listed_until_one_is_added() {
    let fx = fixture("empty");
    let listing = json(&fx, &["device", "list"]);
    assert_eq!(listing["devices"], serde_json::json!([]));
    assert_eq!(listing["here"], serde_json::json!({ "agents": 0, "working": 0, "waiting": 0 }));
    let plain = run(&fx, &["device", "list"], None);
    assert!(plain.status.success());
    assert!(text(&plain.stdout).contains("no other devices"), "{}", text(&plain.stdout));
}

#[test]
fn a_link_that_is_not_a_pairing_link_is_refused_and_nothing_is_kept() {
    let fx = fixture("invalid");
    for link in ["hello", "https://octo.example/"] {
        let output = run(&fx, &["device", "add", link], None);
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains("not a pairing link"), "{}", text(&output.stderr));
    }
    assert!(devices(&fx).is_empty());
}

#[test]
fn a_link_to_an_unreachable_octo_is_kept_shown_offline_renamed_and_forgotten_without_its_key_ever_showing() {
    let fx = fixture("link");
    let (link, key) = unreachable_link();
    let started = Instant::now();
    let added = run(&fx, &["--json", "device", "add", &link, "--wait", QUICK], None);
    assert!(added.status.success(), "{}{}", text(&added.stdout), text(&added.stderr));
    assert!(started.elapsed() < Duration::from_secs(20), "an unreachable host does not hang the command");
    let added: Value = serde_json::from_str(&text(&added.stdout)).unwrap();
    assert_eq!((added["kind"].clone(), added["phase"].clone()), ("link".into(), "offline".into()));
    assert_eq!(added["address"], "127.0.0.1:1");
    let id = added["id"].as_str().unwrap().to_string();

    let listed = run(&fx, &["--json", "device", "list", "--wait", QUICK], None);
    assert!(!text(&listed.stdout).contains(&key), "the key never reaches the output");
    assert!(!text(&added.to_string().into_bytes()).contains(&key));
    let all = devices(&fx);
    assert_eq!((all.len(), all[0]["id"].as_str()), (1, Some(id.as_str())));
    assert_eq!(all[0]["phase"], "offline");

    let again = json(&fx, &["device", "add", &link, "--wait", QUICK]);
    assert_eq!(again["id"], id.as_str(), "the same link is the same device");
    assert_eq!(devices(&fx).len(), 1);

    json(&fx, &["device", "rename", &id, "Studio Mac"]);
    assert_eq!(devices(&fx)[0]["name"], "Studio Mac");
    let retried = run(&fx, &["--json", "device", "retry", &id, "--wait", QUICK], None);
    assert!(!retried.status.success(), "a device that does not answer is a failed retry");
    let shown: Value = serde_json::from_str(&text(&retried.stdout)).unwrap();
    assert_eq!(shown["phase"], "offline");

    let unlock = run(&fx, &["device", "unlock", &id], Some("x\n"));
    assert!(text(&unlock.stderr).contains("not a server"), "{}", text(&unlock.stderr));
    json(&fx, &["device", "forget", &id]);
    assert!(devices(&fx).is_empty());
    let gone = run(&fx, &["device", "forget", &id], None);
    assert!(!gone.status.success() && text(&gone.stderr).contains("not on the list"));
    let missing = run(&fx, &["device", "rename", &id, "x"], None);
    assert!(!missing.status.success() && text(&missing.stderr).contains("not on the list"));
}

#[test]
fn a_server_reached_by_ssh_is_kept_without_its_password_and_a_failed_install_is_a_failed_command() {
    let fx = fixture("ssh");
    let output = run(
        &fx,
        &[
            "--json",
            "device",
            "add-server",
            "127.0.0.1",
            "--user",
            "deploy",
            "--port",
            "2",
            "--password-stdin",
            "--wait",
            QUICK,
        ],
        Some(&format!("{PASSWORD}\n")),
    );
    assert!(!output.status.success(), "a server that never answered is not an added server that works");
    let shown = text(&output.stdout);
    assert!(!shown.contains(PASSWORD) && !text(&output.stderr).contains(PASSWORD), "{shown}");
    let added: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!((added["kind"].clone(), added["address"].clone()), ("ssh".into(), "deploy@127.0.0.1:2".into()));
    assert_eq!(added["phase"], "offline");

    let kept = std::fs::read_to_string(fx.dir.join("home").join("devices.json")).unwrap();
    assert!(kept.contains(r#""user": "deploy""#) && !kept.contains(PASSWORD), "{kept}");
    let listing = run(&fx, &["--json", "device", "list", "--wait", QUICK], None);
    assert!(!text(&listing.stdout).contains(PASSWORD));
    assert_eq!(devices(&fx)[0]["kind"], "ssh");

    for bad in [["-oProxyCommand=calc", "--user", "deploy"], ["host", "--user", "a b"]] {
        let mut args = vec!["device", "add-server"];
        args.extend(bad);
        let output = run(&fx, &args, None);
        assert!(!output.status.success());
    }
    let empty = run(&fx, &["device", "add-server", "127.0.0.1", "--user", "deploy", "--password-stdin"], Some("\n"));
    assert!(text(&empty.stderr).contains("password"), "{}", text(&empty.stderr));
    assert_eq!(devices(&fx).len(), 1);
}

#[test]
fn a_link_can_be_read_from_stdin_so_its_key_never_shows_on_the_command_line() {
    let fx = fixture("stdin");
    let (link, key) = unreachable_link();
    let added = run(&fx, &["--json", "device", "add", "--link-stdin", "--wait", QUICK], Some(&format!("{link}\n")));
    assert!(added.status.success(), "{}{}", text(&added.stdout), text(&added.stderr));
    assert!(!text(&added.stdout).contains(&key));
    assert_eq!(devices(&fx).len(), 1);

    let empty = run(&fx, &["device", "add", "--link-stdin"], Some("\n"));
    assert!(!empty.status.success());
    assert!(text(&empty.stderr).contains("first line of stdin"), "{}", text(&empty.stderr));
    let both = run(&fx, &["device", "add", &link, "--link-stdin"], None);
    assert!(!both.status.success());
    assert_eq!(devices(&fx).len(), 1);
}

#[test]
fn a_command_on_an_offline_device_fails_in_seconds_and_says_how_to_wait_longer() {
    let fx = fixture("offline");
    let (link, _) = unreachable_link();
    let added = json(&fx, &["device", "add", &link, "--wait", QUICK]);
    let id = added["id"].as_str().unwrap().to_string();

    let started = Instant::now();
    let output = run(&fx, &["--device", &id, "--wait", "1", "state"], None);
    assert!(!output.status.success());
    assert!(started.elapsed() < Duration::from_secs(15), "took {:?}", started.elapsed());
    let said = text(&output.stderr);
    assert!(said.contains("offline") && said.contains("--wait"), "{said}");

    let alone = run(&fx, &["--wait", "1", "state"], None);
    assert!(!alone.status.success(), "--wait only makes sense with --device");
}
