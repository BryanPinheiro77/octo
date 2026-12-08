use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::config::Config;
use crate::fsutil;
use crate::install;
use crate::launch::{default_shell, installed_kinds};
use crate::login_path;
use crate::model::AgentKind;
use crate::paths::user_home;
use crate::pwa::hub::Hub;
use crate::tui::format::display_path;

pub const MIN_PORT: u16 = 1024;

pub const SHELL_RULE: &str = if cfg!(windows) { "pwsh, then powershell" } else { "your $SHELL, then bash" };

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub config: Config,
    pub path: String,
    pub agents: Vec<AgentStatus>,
    pub default_shell: String,
    pub shell_rule: &'static str,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub kind: AgentKind,
    pub installed: bool,
    pub install: Option<String>,
}

pub fn read(hub: &Hub) -> Settings {
    let config = hub.launcher().config().clone();
    let agents = statuses(&installed_kinds(&config));
    let default_shell = default_shell(&Config { shell: None, ..config.clone() }).0;
    let local = std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows)).map(PathBuf::from);
    let path = shown(&hub.store().home().config_file(), local.as_deref(), user_home().as_deref());
    Settings { config, path, agents, default_shell, shell_rule: SHELL_RULE }
}

pub fn statuses(installed: &[AgentKind]) -> Vec<AgentStatus> {
    AgentKind::ALL
        .into_iter()
        .filter(|kind| kind.is_ai())
        .map(|kind| AgentStatus { kind, installed: installed.contains(&kind), install: install::shown(kind) })
        .collect()
}

pub fn recheck(hub: &Hub) -> Vec<AgentStatus> {
    login_path::refresh();
    hub.recheck_kinds();
    statuses(&hub.kinds())
}

fn shown(path: &Path, local_app_data: Option<&Path>, home: Option<&Path>) -> String {
    match local_app_data.and_then(|local| path.strip_prefix(local).ok()) {
        Some(rest) => format!("%LOCALAPPDATA%{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => display_path(path, home),
    }
}

pub fn tidy(mut config: Config) -> Result<Config, String> {
    if config.pwa_port < MIN_PORT {
        return Err(format!("The local port has to be between {MIN_PORT} and 65535."));
    }
    config.plan_warn_percent = config.plan_warn_percent.clamp(1, 100);
    config.shell = config.shell.map(|shell| shell.trim().to_string()).filter(|shell| !shell.is_empty());
    config.notify_command =
        config.notify_command.map(|command| command.trim().to_string()).filter(|command| !command.is_empty());
    let defaults = Config::default();
    for kind in AgentKind::ALL.into_iter().filter(|kind| kind.is_ai()) {
        let command = command_mut(&mut config, kind);
        *command = command.trim().to_string();
        if command.is_empty() {
            *command = defaults.agent(kind).map(|(default, _)| default.to_string()).unwrap_or_default();
        }
    }
    Ok(config)
}

fn command_mut(config: &mut Config, kind: AgentKind) -> &mut String {
    match kind {
        AgentKind::Claude => &mut config.claude_command,
        AgentKind::Codex => &mut config.codex_command,
        AgentKind::Kilo => &mut config.kilo_command,
        AgentKind::Opencode => &mut config.opencode_command,
        AgentKind::Antigravity => &mut config.agy_command,
        AgentKind::Grok => &mut config.grok_command,
        AgentKind::Qwen => &mut config.qwen_command,
        AgentKind::Kimi => &mut config.kimi_command,
        AgentKind::Pi => &mut config.pi_command,
        AgentKind::Cursor => &mut config.cursor_command,
        AgentKind::Kiro => &mut config.kiro_command,
        AgentKind::Terminal => unreachable!("a terminal has no command of its own"),
    }
}

pub fn save(hub: &Hub, config: Config) -> Result<Config, String> {
    let config = tidy(config)?;
    fsutil::write_json_atomic(&hub.store().home().config_file(), &config).map_err(|err| err.to_string())?;
    hub.reconfigure(config.clone()).map_err(|err| err.to_string())?;
    Ok(config)
}

pub fn fields(config: &Config) -> Map<String, Value> {
    match serde_json::to_value(config) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

pub fn keys() -> Vec<String> {
    fields(&Config::default()).keys().cloned().collect()
}

pub fn set(config: &Config, key: &str, text: &str) -> Result<Config, String> {
    let mut entries = fields(config);
    let current = entries.get(key).ok_or_else(|| format!("unknown setting {key}; use one of {}", keys().join(", ")))?;
    let optional = fields(&Config::default()).get(key).is_some_and(Value::is_null);
    let value = match current {
        Value::Bool(_) => Value::Bool(text.parse().map_err(|_| format!("{key} is true or false"))?),
        Value::Number(_) => Value::Number(text.parse().map_err(|_| format!("{key} is a number"))?),
        Value::Array(_) => serde_json::from_str(text).map_err(|_| format!("{key} is a JSON list of texts"))?,
        _ if optional && text.is_empty() => Value::Null,
        Value::Null | Value::String(_) | Value::Object(_) => Value::String(text.to_string()),
    };
    entries.insert(key.to_string(), value.clone());
    let changed: Config = serde_json::from_value(Value::Object(entries))
        .map_err(|err| format!("{key} does not accept {text:?}: {err}"))?;
    match fields(&changed).get(key) {
        Some(kept) if value.is_number() && kept.as_f64() != value.as_f64() => {
            Err(format!("{key} does not accept {text}: it is out of range (the closest value allowed is {kept})"))
        }
        _ => Ok(changed),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use crate::launch::Launcher;
    use crate::paths::Home;
    use crate::store::Store;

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
            "orkai-core-settings-{name}-{}-{}",
            std::process::id(),
            crate::util::now_ms()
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
        let commands = ["claude", "codex", "kilo", "opencode", "agy", "grok", "qwen", "kimi", "pi", "cursor", "kiro"];
        let fields: Vec<String> =
            commands.iter().map(|name| format!(r#""{name}_command":"orkai-no-such-program""#)).collect();
        let config: Config = serde_json::from_str(&format!("{{{}}}", fields.join(","))).unwrap();
        fx.hub.reconfigure(config).unwrap();
        let settings = read(&fx.hub);
        let kinds: Vec<AgentKind> = settings.agents.iter().map(|agent| agent.kind).collect();
        let expected: Vec<AgentKind> = AgentKind::ALL.into_iter().filter(|kind| kind.is_ai()).collect();
        assert_eq!(kinds, expected);
        for agent in &settings.agents {
            assert_eq!(agent.installed, fx.hub.kinds().contains(&agent.kind), "{:?}", agent.kind);
            assert_eq!(agent.install, install::shown(agent.kind), "the dialog shows the line of the table");
            assert!(agent.install.is_some(), "{:?}", agent.kind);
        }
        assert!(settings.path.ends_with("config.json"), "{}", settings.path);
        assert!(!settings.default_shell.is_empty());
        assert!(!settings.config.island, "the island stays off until someone turns it on");
    }

    #[test]
    fn a_program_that_appears_after_the_app_started_shows_up_on_recheck_with_the_config_untouched() {
        let fx = fixture("recheck");
        let program = fx.dir.join(if cfg!(windows) { "newcli.exe" } else { "newcli" });
        let config = Config { grok_command: program.display().to_string(), ..Config::default() };
        fx.hub.reconfigure(config.clone()).unwrap();
        assert!(!fx.hub.kinds().contains(&AgentKind::Grok));
        std::fs::write(&program, b"").unwrap();
        assert!(!fx.hub.kinds().contains(&AgentKind::Grok), "the kinds are a snapshot until someone rechecks");
        let statuses = recheck(&fx.hub);
        assert!(fx.hub.kinds().contains(&AgentKind::Grok), "the task box lists it without a restart");
        assert!(statuses.iter().any(|agent| agent.kind == AgentKind::Grok && agent.installed));
        assert_eq!(fx.hub.launcher().config(), &config);
    }

    #[test]
    fn saved_settings_land_in_the_file_and_in_the_hub_right_away() {
        let fx = fixture("save");
        let exe = std::env::current_exe().unwrap().display().to_string();
        let config = Config {
            claude_command: format!("  {exe} "),
            codex_command: String::new(),
            claude_args: vec!["--model".into(), "opus".into()],
            shell: Some("   ".into()),
            notify_sound: false,
            island: true,
            ..Config::default()
        };
        let saved = save(&fx.hub, config).unwrap();
        assert!(saved.island, "the island is saved with the rest");
        assert_eq!(saved.claude_command, exe, "commands are trimmed");
        assert_eq!(saved.codex_command, "codex", "an empty command goes back to the default");
        assert_eq!(saved.shell, None, "a blank shell means the default one");
        let written: Config =
            serde_json::from_slice(&std::fs::read(fx.hub.store().home().config_file()).unwrap()).unwrap();
        assert_eq!(written, saved);
        assert_eq!(fx.hub.launcher().config(), &saved);
        assert!(fx.hub.kinds().contains(&AgentKind::Claude), "claude now points at a program that exists");
        assert!(read(&fx.hub).agents.iter().any(|agent| agent.kind == AgentKind::Claude && agent.installed));
    }

    #[test]
    fn the_plan_warning_and_the_automatic_handoff_are_saved_and_the_percent_stays_in_range() {
        let fx = fixture("plan");
        let saved =
            save(&fx.hub, Config { plan_warn_percent: 65, plan_auto_continue: true, ..Config::default() }).unwrap();
        assert_eq!((saved.plan_warn_percent, saved.plan_auto_continue), (65, true));
        assert_eq!(fx.hub.plan_warn(), 65, "the hub warns from the new percent right away");
        assert_eq!(save(&fx.hub, Config { plan_warn_percent: 0, ..Config::default() }).unwrap().plan_warn_percent, 1);
        assert_eq!(
            save(&fx.hub, Config { plan_warn_percent: 250, ..Config::default() }).unwrap().plan_warn_percent,
            100
        );
    }

    #[test]
    fn a_port_below_the_reserved_range_is_refused_and_nothing_changes() {
        let fx = fixture("port");
        let before = std::fs::read(fx.hub.store().home().config_file()).unwrap();
        let err = save(&fx.hub, Config { pwa_port: 80, ..Config::default() }).unwrap_err();
        assert!(err.contains("1024"), "{err}");
        assert_eq!(std::fs::read(fx.hub.store().home().config_file()).unwrap(), before);
        assert_eq!(fx.hub.launcher().config().pwa_port, Config::default().pwa_port);
    }

    #[test]
    fn the_config_file_is_named_the_way_the_system_names_its_folder() {
        let local = Path::new("C:/Users/ana/AppData/Local");
        let file = local.join("Octo").join("config.json");
        let text = shown(&file, Some(local), None);
        assert!(text.starts_with("%LOCALAPPDATA%"), "{text}");
        assert!(text.ends_with("config.json") && text.contains("Octo"), "{text}");
        let home = Path::new("/home/ana");
        assert_eq!(shown(&home.join(".orkai/config.json"), None, Some(home)), "~/.orkai/config.json");
    }

    #[test]
    fn a_setting_is_changed_by_name_and_typed_like_the_file() {
        let config = Config::default();
        assert!(!set(&config, "notify", "false").unwrap().notify);
        assert_eq!(set(&config, "pwa_port", "4100").unwrap().pwa_port, 4100);
        assert_eq!(set(&config, "notify_volume", "30").unwrap().notify_volume, 30);
        let too_loud = set(&config, "notify_volume", "300").unwrap_err();
        assert!(too_loud.contains("out of range") && too_loud.contains("100"), "{too_loud}");
        assert!(set(&config, "plan_warn_percent", "0").unwrap_err().contains("out of range"));
        assert_eq!(set(&config, "plan_warn_percent", "100").unwrap().plan_warn_percent, 100);
        assert_eq!(set(&config, "claude_command", "my-claude").unwrap().claude_command, "my-claude");
        assert_eq!(set(&config, "shell", "pwsh").unwrap().shell.as_deref(), Some("pwsh"));
        assert_eq!(set(&Config { shell: Some("pwsh".into()), ..config.clone() }, "shell", "").unwrap().shell, None);
        assert_eq!(
            set(&config, "claude_args", r#"["--model","opus"]"#).unwrap().claude_args,
            vec!["--model".to_string(), "opus".to_string()]
        );
        assert_eq!(
            set(&config, "pwa_tunnel", "tailscale").unwrap().pwa_tunnel,
            crate::pwa::tunnel::TunnelKind::Tailscale
        );
        assert_eq!(set(&config, "notify", "true").unwrap(), config, "the rest stays as it was");
    }

    #[test]
    fn an_unknown_setting_or_a_value_of_the_wrong_type_is_refused() {
        let config = Config::default();
        let err = set(&config, "colour", "red").unwrap_err();
        assert!(err.contains("unknown setting colour") && err.contains("notify_sound"), "{err}");
        assert!(set(&config, "notify", "maybe").unwrap_err().contains("true or false"));
        assert!(set(&config, "pwa_port", "many").unwrap_err().contains("a number"));
        assert!(set(&config, "pwa_port", "70000").is_err());
        assert!(set(&config, "claude_args", "--model opus").unwrap_err().contains("JSON list"));
        assert!(set(&config, "pwa_tunnel", "carrier-pigeon").is_err());
    }

    #[test]
    fn every_setting_of_the_file_can_be_named() {
        let keys = keys();
        for key in ["shell", "claude_command", "notify", "pwa_port", "island", "plan_warn_percent", "transcribe_mic"] {
            assert!(keys.iter().any(|known| known == key), "{key}");
        }
        assert!(!keys.is_empty());
    }
}
