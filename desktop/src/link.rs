use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use orkai::launch;
use orkai::model::{AgentId, AgentRecord};
use orkai::paths::Home;
use orkai::pwa::hub::{Event, Hub};
use orkai::pwa::protocol::PhoneMsg;
use orkai::pwa::server::{Outbox, Peer, welcome};
use orkai::util::lock;
use orkai::worktree;
use serde::Serialize;
use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, State, WindowEvent};

use crate::devices::{self, Devices};
use crate::dictate::Pill;
use crate::island::Island;
use crate::term::{self, Console};
use crate::transcribe::Transcribe;
use crate::updates::{self, Updates};
use crate::{
    agent_updates, alerts, defender, dictate, island, pair, paste, recover, settings, system_usage, transcribe,
};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri_plugin_dialog::DialogExt;

pub const MAIN_WINDOW: &str = "main";

pub struct Link {
    hub: Arc<Hub>,
    generation: Arc<AtomicU64>,
    inbox: Mutex<Option<Sender<Event>>>,
    devices: Devices,
    remote: Mutex<Option<String>>,
}

struct Webview {
    channel: Channel,
}

impl Outbox for Webview {
    fn deliver(&mut self, plain: &[u8]) -> io::Result<()> {
        let json = String::from_utf8(plain.to_vec()).map_err(io::Error::other)?;
        self.channel.send(InvokeResponseBody::Json(json)).map_err(io::Error::other)
    }
}

impl Link {
    pub(crate) fn new(hub: Arc<Hub>) -> Self {
        let devices = Devices::open(hub.store().home());
        Self {
            hub,
            generation: Arc::new(AtomicU64::new(0)),
            inbox: Mutex::new(None),
            devices,
            remote: Mutex::new(None),
        }
    }

    pub fn devices(&self) -> &Devices {
        &self.devices
    }

    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    pub fn shared_hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    pub fn shut_down(&self) {
        if let Some(octo) = self.hub.orchestrator() {
            octo.shut_down();
        }
    }

    fn attach(&self, channel: Channel, device: Option<String>) -> Result<(), String> {
        self.devices.unwatch();
        let Some(id) = device else {
            let inbox = watch(&self.hub, &self.generation, channel)?;
            *lock(&self.inbox) = Some(inbox);
            *lock(&self.remote) = None;
            return Ok(());
        };
        self.devices.watch(&id, Box::new(Webview { channel }))?;
        self.generation.fetch_add(1, Ordering::SeqCst);
        *lock(&self.inbox) = None;
        *lock(&self.remote) = Some(id);
        Ok(())
    }

    fn send(&self, message: PhoneMsg) -> Result<(), String> {
        if let Some(id) = lock(&self.remote).clone() {
            return self.devices.send(&id, &message);
        }
        let inbox = lock(&self.inbox).clone().ok_or_else(|| "the window is not attached yet".to_string())?;
        inbox.send(Event::Inbound(message)).map_err(|_| "Octo stopped listening to this window".to_string())
    }
}

pub fn watch(hub: &Arc<Hub>, current: &Arc<AtomicU64>, channel: Channel) -> Result<Sender<Event>, String> {
    let generation = current.fetch_add(1, Ordering::SeqCst) + 1;
    let (hub, current) = (Arc::clone(hub), Arc::clone(current));
    let (ready, inbox) = mpsc::channel();
    thread::Builder::new()
        .name("orkai-desktop-peer".into())
        .spawn(move || {
            let mut webview = Webview { channel };
            if webview.send(&welcome(&hub)).is_err() {
                return;
            }
            let mut peer = Peer::join(&hub);
            if ready.send(peer.inbox()).is_err() {
                return;
            }
            while current.load(Ordering::SeqCst) == generation && peer.wait(&mut webview).is_ok() {}
        })
        .map_err(|err| err.to_string())?;
    inbox.recv().map_err(|_| "the window could not join Octo".to_string())
}

#[tauri::command]
fn attach(link: State<'_, Link>, channel: Channel, device: Option<String>) -> Result<(), String> {
    link.attach(channel, device)
}

#[tauri::command]
fn send(link: State<'_, Link>, message: PhoneMsg) -> Result<(), String> {
    link.send(message)
}

#[tauri::command(async)]
fn pick_files(window: tauri::WebviewWindow) -> Vec<String> {
    window
        .dialog()
        .file()
        .set_parent(&window)
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|file| file.into_path().ok())
        .map(|path| path.display().to_string())
        .collect()
}

#[tauri::command]
fn home_dir() -> Option<String> {
    orkai::paths::user_home().map(|home| home.display().to_string())
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommitFileInfo {
    pub status: String,
    pub path: String,
    pub from: Option<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    pub files: Vec<CommitFileInfo>,
    pub more: usize,
    pub url: Option<String>,
}

fn describe_commit(record: &AgentRecord, hash: &str) -> Result<CommitInfo, String> {
    let dir = match &record.worktree {
        Some(mine) => mine.path.clone(),
        None => worktree::folder(&record.cwd).map_err(|err| err.to_string())?.repo,
    };
    let detail = worktree::commit_detail(&dir, hash).map_err(|err| err.to_string())?;
    Ok(CommitInfo {
        files: detail
            .files
            .into_iter()
            .map(|file| CommitFileInfo { status: file.status.to_string(), path: file.path, from: file.renamed_from })
            .collect(),
        more: detail.more,
        url: detail.url,
    })
}

#[tauri::command(async)]
fn commit_info(link: State<'_, Link>, agent: AgentId, hash: String) -> Result<CommitInfo, String> {
    let record = link.hub().record(agent).ok_or_else(|| format!("agent {agent} is gone"))?;
    describe_commit(&record, &hash)
}

#[tauri::command]
fn open_link(url: String) -> Result<(), String> {
    if !orkai::termlink::is_web_link(&url) {
        return Err(format!("{url} is not a web link"));
    }
    orkai::browser::open(url);
    Ok(())
}

fn open_hub(home: &Home) -> io::Result<Arc<Hub>> {
    let hub = Hub::open_orchestrating(home)?;
    launch::prune_holder_binaries(home, hub.launcher().holder_exe());
    Ok(hub)
}

pub fn run() -> io::Result<()> {
    orkai::migrate::adopt_on_launch();
    let home = Home::resolve()?;
    let hub = open_hub(&home)?;
    #[cfg(any(windows, target_os = "macos"))]
    crate::shell_icon::refresh(&home);
    #[cfg(windows)]
    crate::toast_app::register(&home);
    pair::keep_alive(Arc::clone(&hub));
    recover::on_launch(Arc::clone(&hub));
    let link = Link::new(hub);
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(link)
        .manage(Updates::default())
        .manage(Console::default())
        .manage(Island::default())
        .manage(Transcribe::default())
        .manage(Pill::default())
        .on_page_load(|webview, payload| {
            if webview.label() == MAIN_WINDOW && payload.event() == PageLoadEvent::Started {
                webview.state::<Console>().close_all();
            }
        })
        .on_window_event(|window, event| {
            if window.label() == MAIN_WINDOW && matches!(event, WindowEvent::Destroyed) {
                island::close(window.app_handle());
            }
        })
        .setup(|app| {
            #[cfg(target_os = "macos")]
            crate::window::open(app)?;
            updates::on_launch(app.handle());
            island::on_launch(app.handle());
            transcribe::on_launch(app.handle());
            system_usage::on_launch(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            attach,
            send,
            open_link,
            commit_info,
            home_dir,
            pick_files,
            settings::settings,
            settings::save_settings,
            settings::play_chime,
            settings::check_update,
            settings::install_agent,
            settings::recheck_agents,
            defender::defender_status,
            defender::defender_exclude,
            defender::defender_skip,
            transcribe::transcribe_status,
            transcribe::transcribe_install,
            transcribe::transcribe_mics,
            transcribe::transcribe_set_enabled,
            transcribe::transcribe_command,
            transcribe::transcribe_history,
            transcribe::transcribe_clear_history,
            transcribe::transcribe_meter,
            dictate::transcribe_pill_drag,
            dictate::transcribe_pill_fit,
            agent_updates::agent_updates,
            agent_updates::agent_version,
            agent_updates::update_agent,
            alerts::alert,
            pair::pairing,
            pair::set_phone,
            pair::renew_phone,
            devices::devices,
            devices::add_device,
            devices::add_server,
            devices::unlock_device,
            devices::rename_device,
            devices::forget_device,
            devices::retry_device,
            paste::paste_image,
            updates::update_ready,
            updates::restart_app,
            term::term_open,
            term::term_input,
            term::term_resize,
            term::term_close,
            island::island_attach,
            island::island_drag,
            island::island_layout,
            island::island_shape,
            island::island_notch,
            island::island_open
        ])
        .build(tauri::generate_context!())
        .map_err(io::Error::other)?
        .run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                app.state::<Link>().shut_down();
            }
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use orkai::config::Config;
    use orkai::launch::Launcher;
    use orkai::store::Store;
    use serde_json::Value;

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(20);

    struct Fixture {
        dir: PathBuf,
        link: Link,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(name: &str) -> Fixture {
        let dir =
            std::env::temp_dir().join(format!("orkai-desktop-{name}-{}-{}", std::process::id(), orkai::util::now_ms()));
        let store = Store::open(Home::at(dir.join("home"))).unwrap();
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        Fixture { link: Link::new(Hub::new(launcher, "testhost".into())), dir }
    }

    fn window() -> (Channel, Receiver<Value>) {
        let (tx, rx) = mpsc::channel();
        let channel = Channel::new(move |body| {
            if let InvokeResponseBody::Json(json) = body {
                let _ = tx.send(serde_json::from_str(&json).unwrap());
            }
            Ok(())
        });
        (channel, rx)
    }

    fn until(rx: &Receiver<Value>, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(message) if wanted(&message) => return message,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        panic!("the window never got the expected message");
    }

    fn of_type(kind: &'static str) -> impl Fn(&Value) -> bool {
        move |message| message["type"] == kind
    }

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn hovering_a_commit_of_an_agent_lists_its_files_from_the_folder_of_the_agent() {
        let fx = fixture("commit");
        let repo = fx.dir.join("project");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "octo@example.com"]);
        git(&repo, &["config", "user.name", "octo"]);
        std::fs::write(repo.join("readme.md"), "hi\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        let store = Store::open(Home::at(fx.dir.join("agents"))).unwrap();
        let record = store
            .create_agent(orkai::model::NewAgent {
                session: "default".into(),
                name: "docs".into(),
                kind: orkai::model::AgentKind::Terminal,
                cwd: repo.clone(),
                task: String::new(),
            })
            .unwrap();

        let info = describe_commit(&record, &git(&repo, &["rev-parse", "--short", "HEAD"])).unwrap();
        assert_eq!(info.files, [CommitFileInfo { status: "A".into(), path: "readme.md".into(), from: None }]);
        assert_eq!((info.more, info.url.as_deref()), (0, None));
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["files"][0]["status"], "A", "the window reads camelCase fields");
        assert!(describe_commit(&record, "--output=/tmp/x").unwrap_err().contains("not a commit hash"));
    }

    #[test]
    fn a_window_is_welcomed_and_then_sees_the_overview() {
        let fx = fixture("welcome");
        let (channel, rx) = window();
        fx.link.attach(channel, None).unwrap();
        let first = rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(first["type"], "welcome");
        assert_eq!(first["host"], "testhost");
        let overview = until(&rx, of_type("state"));
        assert_eq!(overview["host"], "testhost");
        assert!(overview["sessions"].as_array().unwrap().iter().any(|session| session["name"] == "default"));
    }

    #[test]
    fn what_the_window_sends_reaches_the_hub_and_comes_back() {
        let fx = fixture("send");
        std::fs::create_dir_all(fx.dir.join("alpha")).unwrap();
        let (channel, rx) = window();
        fx.link.attach(channel, None).unwrap();
        fx.link
            .send(PhoneMsg::Folders {
                path: fx.dir.to_string_lossy().into_owned(),
                hidden: false,
                places: false,
                seq: 4,
            })
            .unwrap();
        let folders = until(&rx, of_type("folders"));
        let names: Vec<&str> =
            folders["dirs"].as_array().unwrap().iter().filter_map(|dir| dir["name"].as_str()).collect();
        assert!(names.contains(&"alpha"), "{names:?}");
        assert_eq!(folders["seq"], 4, "the window can tell which listing a reply answers");
    }

    #[test]
    fn a_reloaded_window_replaces_the_previous_one_in_the_hub() {
        let fx = fixture("reload");
        let (first, _first_rx) = window();
        fx.link.attach(first, None).unwrap();
        assert_eq!(fx.link.hub.phones(), 1);
        let (second, second_rx) = window();
        fx.link.attach(second, None).unwrap();
        until(&second_rx, of_type("state"));
        let deadline = Instant::now() + TIMEOUT;
        while fx.link.hub.phones() != 1 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(fx.link.hub.phones(), 1, "the old window leaves the hub");
    }

    #[test]
    fn a_window_that_moves_to_another_device_leaves_this_hub_and_talks_to_that_one() {
        let fx = fixture("remote");
        let octo = crate::remote::tests::other_octo("window", "otherhost");
        let device = fx.link.devices().add(&octo.link()).unwrap();
        let (local, local_rx) = window();
        fx.link.attach(local, None).unwrap();
        assert_eq!(until(&local_rx, of_type("welcome"))["host"], "testhost");

        let (remote, remote_rx) = window();
        fx.link.attach(remote, Some(device.id.clone())).unwrap();
        assert_eq!(until(&remote_rx, of_type("welcome"))["host"], "otherhost");
        let deadline = Instant::now() + TIMEOUT;
        while fx.link.hub.phones() != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(fx.link.hub.phones(), 0, "the window stops watching this computer");
        fx.link.send(PhoneMsg::Session { name: "from-afar".into() }).unwrap();
        let named = |message: &Value| {
            message["type"] == "state"
                && message["sessions"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|session| session["name"] == "from-afar"))
        };
        until(&remote_rx, named);
        assert!(fx.link.hub.store().load_sessions().unwrap().iter().all(|session| session.name != "from-afar"));

        let (back, back_rx) = window();
        fx.link.attach(back, None).unwrap();
        assert_eq!(until(&back_rx, of_type("welcome"))["host"], "testhost");
        let unknown = fx.link.attach(window().0, Some("nope".into())).unwrap_err();
        assert!(unknown.contains("not on the list"), "{unknown}");
    }

    #[test]
    fn only_web_links_leave_the_app() {
        let err = open_link("file:///etc/passwd".into()).unwrap_err();
        assert!(err.contains("not a web link"), "{err}");
        assert!(open_link("javascript:alert(1)".into()).is_err());
    }

    #[test]
    fn a_window_that_never_attached_cannot_send() {
        let fx = fixture("detached");
        let err = fx.link.send(PhoneMsg::Sync).unwrap_err();
        assert!(err.contains("not attached"), "{err}");
    }

    #[test]
    fn opening_the_app_removes_the_holders_of_older_versions_but_keeps_the_ones_agents_still_run() {
        let dir =
            std::env::temp_dir().join(format!("orkai-desktop-prune-{}-{}", std::process::id(), orkai::util::now_ms()));
        let home = Home::at(dir.join("home"));
        home.ensure().unwrap();
        let suffix = std::env::consts::EXE_SUFFIX;
        let old = home.bin_dir().join(format!("{}0.0.1-0000000000000000{suffix}", launch::HOLDER_PREFIX));
        let legacy = home.bin_dir().join(format!("orkai-holder-0.0.2-0000000000000000{suffix}"));
        let running = home.bin_dir().join(format!("{}0.0.3-0000000000000000{suffix}", launch::HOLDER_PREFIX));
        let other = home.bin_dir().join(format!("cloudflared{suffix}"));
        for path in [&old, &legacy, &running, &other] {
            std::fs::write(path, b"binary").unwrap();
        }
        std::fs::create_dir_all(home.agent_dir(4)).unwrap();
        let runtime = orkai::model::RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port: 1,
            token: String::new(),
            started_at_ms: 1,
            protocol: 1,
            version: String::new(),
            exe: Some(running.clone()),
        };
        orkai::fsutil::write_json_atomic(&home.runtime_file(4), &runtime).unwrap();
        let hub = open_hub(&home).unwrap();
        assert!(!old.exists(), "a holder of an older version is removed");
        assert!(!legacy.exists(), "a holder from before the rename to Octo is removed");
        assert!(running.exists(), "an agent still running keeps the holder its hooks call");
        assert!(other.exists(), "only holders are removed");
        assert!(hub.launcher().holder_exe().exists(), "the holder of this version stays");
        let octo = hub.orchestrator().expect("the hub of the desktop app is the one that orchestrates");
        assert!(!octo.is_enabled() && !octo.is_awake(), "Octo watches nothing until it is turned on");
        let written: Vec<_> =
            std::fs::read_dir(home.orchestrator_dir()).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(written, ["desktop.lock"], "opening the app only says it is here, for the phone");
        assert!(orkai::orchestrator::relay::desktop_present(&home));
        Link::new(Arc::clone(&hub)).shut_down();
        drop(hub);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
