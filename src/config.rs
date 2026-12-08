use std::io;
use std::time::SystemTime;

use serde::{Deserialize, Deserializer, Serialize};

use crate::fsutil;
use crate::model::AgentKind;
use crate::paths::Home;
use crate::pwa::bridge;
use crate::pwa::tunnel::TunnelKind;
use crate::transcribe;

pub type Stamp = Option<(SystemTime, u64)>;
pub const FULL_VOLUME: u8 = 100;
pub const DEFAULT_PLAN_WARN_PERCENT: u8 = 80;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub shell: Option<String>,
    pub shell_args: Vec<String>,
    pub claude_command: String,
    pub claude_args: Vec<String>,
    pub codex_command: String,
    pub codex_args: Vec<String>,
    pub kilo_command: String,
    pub kilo_args: Vec<String>,
    pub opencode_command: String,
    pub opencode_args: Vec<String>,
    pub agy_command: String,
    pub agy_args: Vec<String>,
    pub grok_command: String,
    pub grok_args: Vec<String>,
    pub qwen_command: String,
    pub qwen_args: Vec<String>,
    pub kimi_command: String,
    pub kimi_args: Vec<String>,
    pub pi_command: String,
    pub pi_args: Vec<String>,
    pub cursor_command: String,
    pub cursor_args: Vec<String>,
    pub kiro_command: String,
    pub kiro_args: Vec<String>,
    pub notify: bool,
    pub notify_sound: bool,
    #[serde(deserialize_with = "volume_within_range")]
    pub notify_volume: u8,
    pub notify_command: Option<String>,
    pub notify_args: Vec<String>,
    pub pwa_tunnel: TunnelKind,
    pub pwa_port: u16,
    pub island: bool,
    pub defender_offered: bool,
    pub transcribe_enabled: bool,
    pub transcribe_engine: transcribe::Engine,
    pub transcribe_model: String,
    pub transcribe_compute: transcribe::Compute,
    pub transcribe_language: String,
    pub transcribe_mic: Option<String>,
    pub transcribe_shortcut: String,
    pub transcribe_pill: bool,
    #[serde(deserialize_with = "percent_within_range")]
    pub plan_warn_percent: u8,
    pub plan_auto_continue: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            shell: None,
            shell_args: Vec::new(),
            claude_command: "claude".to_string(),
            claude_args: Vec::new(),
            codex_command: "codex".to_string(),
            codex_args: Vec::new(),
            kilo_command: "kilo".to_string(),
            kilo_args: Vec::new(),
            opencode_command: "opencode".to_string(),
            opencode_args: Vec::new(),
            agy_command: "agy".to_string(),
            agy_args: Vec::new(),
            grok_command: "grok".to_string(),
            grok_args: Vec::new(),
            qwen_command: "qwen".to_string(),
            qwen_args: Vec::new(),
            kimi_command: "kimi".to_string(),
            kimi_args: Vec::new(),
            pi_command: "pi".to_string(),
            pi_args: Vec::new(),
            cursor_command: "cursor-agent".to_string(),
            cursor_args: Vec::new(),
            kiro_command: "kiro-cli".to_string(),
            kiro_args: Vec::new(),
            notify: true,
            notify_sound: true,
            notify_volume: FULL_VOLUME,
            notify_command: None,
            notify_args: Vec::new(),
            pwa_tunnel: TunnelKind::default(),
            pwa_port: bridge::DEFAULT_PORT,
            island: false,
            defender_offered: false,
            transcribe_enabled: false,
            transcribe_engine: transcribe::Engine::default(),
            transcribe_model: transcribe::DEFAULT_MODEL.to_string(),
            transcribe_compute: transcribe::Compute::default(),
            transcribe_language: String::new(),
            transcribe_mic: None,
            transcribe_shortcut: transcribe::DEFAULT_SHORTCUT.to_string(),
            transcribe_pill: false,
            plan_warn_percent: DEFAULT_PLAN_WARN_PERCENT,
            plan_auto_continue: false,
        }
    }
}

fn volume_within_range<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let volume = f64::deserialize(deserializer)?;
    Ok(volume.clamp(0.0, f64::from(FULL_VOLUME)).round() as u8)
}

fn percent_within_range<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let percent = f64::deserialize(deserializer)?;
    Ok(percent.clamp(1.0, 100.0).round() as u8)
}

impl Config {
    pub fn agent(&self, kind: AgentKind) -> Option<(&str, &[String])> {
        let (command, args) = match kind {
            AgentKind::Claude => (&self.claude_command, &self.claude_args),
            AgentKind::Codex => (&self.codex_command, &self.codex_args),
            AgentKind::Kilo => (&self.kilo_command, &self.kilo_args),
            AgentKind::Opencode => (&self.opencode_command, &self.opencode_args),
            AgentKind::Antigravity => (&self.agy_command, &self.agy_args),
            AgentKind::Grok => (&self.grok_command, &self.grok_args),
            AgentKind::Qwen => (&self.qwen_command, &self.qwen_args),
            AgentKind::Kimi => (&self.kimi_command, &self.kimi_args),
            AgentKind::Pi => (&self.pi_command, &self.pi_args),
            AgentKind::Cursor => (&self.cursor_command, &self.cursor_args),
            AgentKind::Kiro => (&self.kiro_command, &self.kiro_args),
            AgentKind::Terminal => return None,
        };
        Some((command.as_str(), args.as_slice()))
    }

    pub fn load_or_init(home: &Home) -> io::Result<Self> {
        let path = home.config_file();
        match fsutil::read_json_opt::<Config>(&path)? {
            Some(config) => Ok(config),
            None => {
                let config = Config::default();
                fsutil::write_json_atomic(&path, &config)?;
                Ok(config)
            }
        }
    }
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = std::fs::metadata(home.config_file()).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_config_uses_defaults_for_missing_fields() {
        let config: Config = serde_json::from_str(r#"{"claude_args":["--model","opus"]}"#).unwrap();
        assert_eq!(config.claude_command, "claude");
        assert_eq!(config.claude_args, vec!["--model", "opus"]);
        assert_eq!(config.codex_command, "codex");
        assert_eq!(config.kimi_command, "kimi");
        assert_eq!(config.pi_command, "pi");
        assert!(config.pi_args.is_empty(), "a config written before Pi still loads");
        assert_eq!(config.cursor_command, "cursor-agent");
        assert!(config.cursor_args.is_empty(), "a config written before Cursor still loads");
        assert_eq!(config.kiro_command, "kiro-cli");
        assert!(config.kiro_args.is_empty(), "a config written before Kiro still loads");
        assert!(config.kilo_args.is_empty());
        assert!(config.shell.is_none());
        assert!(config.notify);
        assert!(config.notify_sound);
        assert!(config.notify_command.is_none());
        assert!(config.notify_args.is_empty());
        assert_eq!(config.pwa_tunnel, TunnelKind::Cloudflare);
        assert_eq!(config.pwa_port, bridge::DEFAULT_PORT);
        assert!(!config.island, "the island only shows up for whoever turns it on");
    }

    #[test]
    fn the_island_is_remembered_once_it_is_turned_on() {
        let config: Config = serde_json::from_str(r#"{"island":true}"#).unwrap();
        assert!(config.island);
        let saved = serde_json::to_string(&config).unwrap();
        assert!(serde_json::from_str::<Config>(&saved).unwrap().island);
    }

    #[test]
    fn the_pwa_can_use_tailscale_on_another_port() {
        let config: Config = serde_json::from_str(r#"{"pwa_tunnel":"tailscale","pwa_port":9100}"#).unwrap();
        assert_eq!(config.pwa_tunnel, TunnelKind::Tailscale);
        assert_eq!(config.pwa_port, 9100);
    }

    #[test]
    fn notifications_can_be_turned_off_or_sent_to_a_command() {
        let config: Config = serde_json::from_str(
            r#"{"notify":false,"notify_sound":false,"notify_command":"ntfy","notify_args":["publish","orkai"]}"#,
        )
        .unwrap();
        assert!(!config.notify);
        assert!(!config.notify_sound);
        assert_eq!(config.notify_command.as_deref(), Some("ntfy"));
        assert_eq!(config.notify_args, vec!["publish", "orkai"]);
    }

    #[test]
    fn the_volume_defaults_to_full_and_stays_within_its_range() {
        assert_eq!(Config::default().notify_volume, FULL_VOLUME);
        let old: Config = serde_json::from_str(r#"{"notify":true,"notify_sound":true}"#).unwrap();
        assert_eq!(old.notify_volume, FULL_VOLUME, "a config written before the volume keeps today's loudness");
        let volume = |text: &str| serde_json::from_str::<Config>(text).unwrap().notify_volume;
        assert_eq!(volume(r#"{"notify_volume":40}"#), 40);
        assert_eq!(volume(r#"{"notify_volume":0}"#), 0);
        assert_eq!(volume(r#"{"notify_volume":150}"#), FULL_VOLUME);
        assert_eq!(volume(r#"{"notify_volume":100000}"#), FULL_VOLUME);
        assert_eq!(volume(r#"{"notify_volume":-5}"#), 0);
        assert_eq!(volume(r#"{"notify_volume":40.6}"#), 41);
        let saved = serde_json::to_string(&Config { notify_volume: 40, ..Config::default() }).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&saved).unwrap().notify_volume, 40);
    }

    #[test]
    fn the_plan_warning_defaults_to_80_percent_and_the_automatic_handoff_to_off() {
        let old: Config = serde_json::from_str(r#"{"notify":true}"#).unwrap();
        assert_eq!(old.plan_warn_percent, DEFAULT_PLAN_WARN_PERCENT);
        assert!(!old.plan_auto_continue, "an automatic handoff only happens for whoever turns it on");
        let percent = |text: &str| serde_json::from_str::<Config>(text).unwrap().plan_warn_percent;
        assert_eq!(percent(r#"{"plan_warn_percent":65}"#), 65);
        assert_eq!(percent(r#"{"plan_warn_percent":0}"#), 1);
        assert_eq!(percent(r#"{"plan_warn_percent":400}"#), 100);
        let saved = serde_json::to_string(&Config { plan_auto_continue: true, ..Config::default() }).unwrap();
        assert!(serde_json::from_str::<Config>(&saved).unwrap().plan_auto_continue);
    }

    #[test]
    fn every_ai_agent_has_its_own_command_and_args() {
        let config: Config = serde_json::from_str(
            r#"{"opencode_command":"/opt/oc","opencode_args":["--model","x/y"],"grok_args":["--minimal"]}"#,
        )
        .unwrap();
        let args = ["--model".to_string(), "x/y".to_string()];
        assert_eq!(config.agent(AgentKind::Opencode), Some(("/opt/oc", &args[..])));
        assert_eq!(config.agent(AgentKind::Grok).unwrap().1, ["--minimal"]);
        assert_eq!(config.agent(AgentKind::Terminal), None);
        let defaults = Config::default();
        for kind in AgentKind::ALL.into_iter().filter(|kind| kind.is_ai()) {
            let (command, _) = defaults.agent(kind).unwrap();
            let expected = match kind {
                AgentKind::Cursor => "cursor-agent",
                AgentKind::Kiro => "kiro-cli",
                _ => kind.label(),
            };
            assert_eq!(command, expected, "the default command of {kind:?} is its own name");
        }
    }

    #[test]
    fn load_or_init_writes_default_file() {
        let dir = std::env::temp_dir().join(format!("orkai-config-{}-{}", std::process::id(), crate::util::now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        let config = Config::load_or_init(&home).unwrap();
        assert_eq!(config, Config::default());
        assert!(home.config_file().exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
