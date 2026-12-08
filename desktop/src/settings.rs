use std::thread;
use std::time::Duration;

use orkai::config::{Config, FULL_VOLUME};
use orkai::hooks::parse_version;
use orkai::install;
use orkai::model::{AgentId, AgentKind};
use orkai::pwa::hub::Hub;
use orkai::settings::{self as core, AgentStatus};
use orkai::sound::{Chime, Player};
use orkai::update::{self, Source};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::link::Link;
use crate::{island, transcribe, updates};

pub const CHANGED_EVENT: &str = "settings-changed";
const CHECK_EVERY: Duration = Duration::from_secs(2);

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub config: Config,
    pub path: String,
    pub agents: Vec<AgentStatus>,
    pub default_shell: String,
    pub shell_rule: &'static str,
    pub store_updates: bool,
    pub island_available: bool,
    pub defender_available: bool,
    pub transcribe_available: bool,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub latest: String,
    pub newer: bool,
    pub ready: bool,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    Waiting,
    Done,
}

pub fn read(hub: &Hub) -> Settings {
    let core = core::read(hub);
    Settings {
        config: core.config,
        path: core.path,
        agents: core.agents,
        default_shell: core.default_shell,
        shell_rule: core.shell_rule,
        store_updates: updates::from_store(),
        island_available: island::SUPPORTED,
        defender_available: orkai::defender::AVAILABLE,
        transcribe_available: transcribe::AVAILABLE,
    }
}

pub fn save(hub: &Hub, config: Config) -> Result<Settings, String> {
    core::save(hub, config)?;
    Ok(read(hub))
}

pub fn check(source: &Source) -> Result<UpdateCheck, String> {
    let manifest = source.manifest().map_err(|err| err.to_string())?;
    let newer = parse_version(&manifest.version)
        .zip(parse_version(&update::VERSION))
        .is_some_and(|(latest, running)| latest > running);
    Ok(UpdateCheck { latest: manifest.version, newer, ready: false })
}

fn changed(applied: &mut Config, current: &Config) -> bool {
    if applied == current {
        return false;
    }
    *applied = current.clone();
    true
}

pub fn on_launch(app: &AppHandle) {
    let app = app.clone();
    let _ = thread::Builder::new().name("orkai-desktop-settings-watch".into()).spawn(move || {
        let mut applied = app.state::<Link>().hub().launcher().config().clone();
        loop {
            thread::sleep(CHECK_EVERY);
            let current = app.state::<Link>().hub().launcher().config().clone();
            if changed(&mut applied, &current) {
                island::apply(&app, current.island);
                transcribe::apply(&app);
                let _ = app.emit(CHANGED_EVENT, ());
            }
        }
    });
}

#[tauri::command]
pub fn settings(link: State<'_, Link>) -> Settings {
    read(link.hub())
}

#[tauri::command]
pub fn save_settings(app: tauri::AppHandle, link: State<'_, Link>, config: Config) -> Result<Settings, String> {
    let settings = save(link.hub(), config)?;
    island::apply(&app, settings.config.island);
    transcribe::apply(&app);
    Ok(settings)
}

#[tauri::command]
pub fn play_chime(link: State<'_, Link>, sound: Sound) -> bool {
    let chime = match sound {
        Sound::Waiting => Chime::Waiting,
        Sound::Done => Chime::Done,
    };
    let volume = preview_volume(link.hub().launcher().config());
    Player::new(link.hub().store().home(), volume).is_some_and(|player| player.play(chime))
}

fn preview_volume(config: &Config) -> u8 {
    if config.notify_volume == 0 { FULL_VOLUME } else { config.notify_volume }
}

#[tauri::command(async)]
pub fn install_agent(link: State<'_, Link>, kind: AgentKind, session: String) -> Result<AgentId, String> {
    install::start(link.hub(), kind, &session)
}

#[tauri::command(async)]
pub fn recheck_agents(link: State<'_, Link>) -> Vec<AgentStatus> {
    core::recheck(link.hub())
}

#[tauri::command]
pub async fn check_update(app: tauri::AppHandle) -> Result<UpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut checked = check(&Source::from_env())?;
        if checked.newer && updates::updates_itself() {
            checked.ready = updates::install_and_announce(&app)?.is_some();
        }
        Ok(checked)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use orkai::launch::Launcher;
    use orkai::paths::Home;
    use orkai::store::Store;

    use super::*;

    struct Fixture {
        dir: PathBuf,
        hub: Arc<Hub>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!(
            "orkai-desktop-settings-{name}-{}-{}",
            std::process::id(),
            orkai::util::now_ms()
        ));
        let home = Home::at(dir.join("home"));
        let store = Store::open(home.clone()).unwrap();
        let config = Config::load_or_init(&home).unwrap();
        let launcher = Launcher::new(store, config, &std::env::current_exe().unwrap()).unwrap();
        Fixture { hub: Hub::new(launcher, "testhost".into()), dir }
    }

    #[test]
    fn the_settings_list_every_ai_agent_with_whether_it_is_installed() {
        let fx = fixture("read");
        let settings = read(&fx.hub);
        let kinds: Vec<AgentKind> = settings.agents.iter().map(|agent| agent.kind).collect();
        let expected: Vec<AgentKind> = AgentKind::ALL.into_iter().filter(|kind| kind.is_ai()).collect();
        assert_eq!(kinds, expected);
        for agent in &settings.agents {
            assert_eq!(agent.installed, fx.hub.kinds().contains(&agent.kind), "{:?}", agent.kind);
        }
        for agent in &settings.agents {
            assert_eq!(agent.install, install::shown(agent.kind), "the dialog shows the line of the table");
            assert!(agent.install.is_some(), "{:?}", agent.kind);
        }
        assert!(settings.path.ends_with("config.json"), "{}", settings.path);
        assert!(!settings.default_shell.is_empty());
        assert!(!settings.config.island, "the island stays off until someone turns it on");
        assert_eq!(settings.island_available, island::SUPPORTED);
        assert_eq!(serde_json::to_value(&settings).unwrap()["islandAvailable"], island::SUPPORTED);
    }

    #[test]
    fn saved_settings_come_back_with_what_only_the_window_knows() {
        let fx = fixture("save");
        let settings = save(&fx.hub, Config { island: true, notify_sound: false, ..Config::default() }).unwrap();
        assert!(settings.config.island && !settings.config.notify_sound);
        assert_eq!(settings.island_available, island::SUPPORTED);
        assert_eq!(fx.hub.launcher().config(), &settings.config);
    }

    #[test]
    fn the_window_can_only_name_a_kind_and_a_session_to_install() {
        let code = include_str!("settings.rs");
        assert!(
            code.contains(
                "pub fn install_agent(link: State<'_, Link>, kind: AgentKind, session: String) -> Result<AgentId, String>"
            ),
            "the command takes a kind and a session, and no text that could run"
        );
    }

    #[test]
    fn a_setting_changed_outside_the_window_is_applied_once() {
        let mut applied = Config::default();
        assert!(!changed(&mut applied, &Config::default()), "nothing to apply while the settings are the same");
        let outside = Config { island: true, transcribe_enabled: true, ..Config::default() };
        assert!(changed(&mut applied, &outside), "the CLI turned the island on");
        assert_eq!(applied, outside);
        assert!(!changed(&mut applied, &outside), "the same change is not applied twice");
    }

    #[test]
    fn the_preview_plays_at_the_saved_volume_and_is_heard_even_at_zero() {
        assert_eq!(preview_volume(&Config { notify_volume: 30, ..Config::default() }), 30);
        assert_eq!(preview_volume(&Config { notify_volume: 0, ..Config::default() }), FULL_VOLUME);
        assert_eq!(preview_volume(&Config { notify: false, notify_sound: false, ..Config::default() }), FULL_VOLUME);
    }

    #[test]
    fn an_unreachable_release_server_is_reported_instead_of_hanging() {
        let err = check(&Source::at("http://127.0.0.1:9")).unwrap_err();
        assert!(!err.is_empty());
    }
}
