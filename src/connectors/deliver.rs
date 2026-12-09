use std::fs;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value, json};

use super::Transport;
use super::service::{self, Credential};
use crate::fsutil;
use crate::model::{AgentId, AgentKind};
use crate::paths::Home;
use crate::util::now_ms;
use crate::vault::Vault;

const SERVER_PREFIX: &str = "octo-";
const ENV_PREFIX: &str = "OCTO_MCP_";
const ENV_SUFFIX: &str = "_TOKEN";
const CLAUDE_CONFIG_OPTION: &str = "--mcp-config";
const CODEX_CONFIG_OPTION: &str = "-c";
const STALE_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delivery {
    pub args: Vec<String>,
    pub mcp: Option<Value>,
    pub notes: Vec<String>,
}

pub fn supports(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex | AgentKind::Opencode | AgentKind::Kilo)
}

pub fn cleanup(home: &Home, agent: AgentId) {
    let _ = fsutil::remove_file_if_exists(&home.mcp_file(agent));
    let _ = fsutil::remove_file_if_exists(&home.mcp_env_file(agent));
}

pub fn secret_env(home: &Home, agent: AgentId) -> Vec<(String, String)> {
    fsutil::read_json_opt(&home.mcp_env_file(agent)).ok().flatten().unwrap_or_default()
}

pub fn take_secret_env(home: &Home, agent: AgentId) -> Vec<(String, String)> {
    let secrets = secret_env(home, agent);
    let _ = fsutil::remove_file_if_exists(&home.mcp_env_file(agent));
    secrets
}

pub fn drop_unused(home: &Home, agent: AgentId, args: &[String]) {
    let file = home.mcp_file(agent);
    let used = args.iter().any(|arg| arg.as_str() == file.to_string_lossy());
    if !used {
        let _ = fsutil::remove_file_if_exists(&file);
    }
}

fn is_stale(home: &Home, agent: AgentId, now: SystemTime) -> bool {
    if !home.agent_file(agent).exists() || home.exit_file(agent).exists() {
        return true;
    }
    if home.runtime_file(agent).exists() {
        return false;
    }
    [home.mcp_file(agent), home.mcp_env_file(agent)]
        .iter()
        .filter_map(|file| fs::metadata(file).ok()?.modified().ok())
        .all(|at| now.duration_since(at).is_ok_and(|age| age > STALE_AFTER))
}

pub fn sweep(home: &Home, now: SystemTime) {
    let Ok(folders) = fs::read_dir(home.agents_dir()) else { return };
    for folder in folders.flatten() {
        let Some(agent) = folder.file_name().to_str().and_then(|name| name.parse::<AgentId>().ok()) else { continue };
        let leftovers = [home.mcp_file(agent), home.mcp_env_file(agent)];
        if leftovers.iter().any(|file| file.exists()) && is_stale(home, agent, now) {
            cleanup(home, agent);
        }
    }
}

pub fn prepare(home: &Home, kind: AgentKind, agent: AgentId, ids: &[String]) -> Delivery {
    cleanup(home, agent);
    if ids.is_empty() || !kind.is_ai() {
        return Delivery::default();
    }
    if !supports(kind) {
        return Delivery {
            notes: vec![format!(
                "{} has no launch-time MCP configuration, so its connectors were not delivered",
                kind.label()
            )],
            ..Delivery::default()
        };
    }
    match service::open_vault(home) {
        Ok(vault) => prepare_with(home, &vault, kind, agent, ids),
        Err(problem) => Delivery { notes: vec![problem], ..Delivery::default() },
    }
}

fn server_name(id: &str) -> String {
    format!("{SERVER_PREFIX}{id}")
}

fn env_name(id: &str) -> String {
    format!("{ENV_PREFIX}{}{ENV_SUFFIX}", id.to_ascii_uppercase().replace('-', "_"))
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn collect(home: &Home, vault: &Vault, ids: &[String], notes: &mut Vec<String>) -> Vec<Credential> {
    let mut credentials: Vec<Credential> = Vec::new();
    for id in ids {
        if credentials.iter().any(|known| &known.id == id) {
            continue;
        }
        match service::credential(home, vault, id, now_ms()) {
            Ok(Some(credential)) => credentials.push(credential),
            Ok(None) => {}
            Err(problem) => notes.push(format!("{id}: {problem}")),
        }
    }
    credentials
}

fn claude(credentials: &[Credential]) -> Value {
    let mut servers = Map::new();
    for credential in credentials {
        let kind = match credential.transport {
            Transport::StreamableHttp => "http",
            Transport::Sse => "sse",
        };
        let mut entry = json!({ "type": kind, "url": credential.url });
        if let Some(header) = &credential.header {
            entry["headers"] = json!({ header.name.clone(): header.value() });
        }
        servers.insert(server_name(&credential.id), entry);
    }
    json!({ "mcpServers": servers })
}

fn codex(credentials: &[Credential], notes: &mut Vec<String>) -> (Vec<String>, Vec<(String, String)>) {
    let mut args = Vec::new();
    let mut secrets = Vec::new();
    for credential in credentials {
        if credential.transport == Transport::Sse {
            notes.push(format!("{}: codex only reaches streamable HTTP servers", credential.id));
            continue;
        }
        let name = server_name(&credential.id);
        let mut set = |setting: String| args.extend([CODEX_CONFIG_OPTION.to_string(), setting]);
        set(format!("mcp_servers.{name}.url={}", quoted(&credential.url)));
        if let Some(header) = &credential.header {
            let variable = env_name(&credential.id);
            if header.bearer && header.name.eq_ignore_ascii_case("authorization") {
                set(format!("mcp_servers.{name}.bearer_token_env_var={}", quoted(&variable)));
            } else {
                set(format!(
                    "mcp_servers.{name}.env_http_headers={{ {} = {} }}",
                    quoted(&header.name),
                    quoted(&variable)
                ));
            }
            secrets.push((variable, header.value()));
        }
    }
    (args, secrets)
}

fn opencode(credentials: &[Credential]) -> (Value, Vec<(String, String)>) {
    let mut servers = Map::new();
    let mut secrets = Vec::new();
    for credential in credentials {
        let mut entry = json!({ "type": "remote", "url": credential.url, "enabled": true });
        if let Some(header) = &credential.header {
            let variable = env_name(&credential.id);
            entry["headers"] = json!({ header.name.clone(): format!("{{env:{variable}}}") });
            secrets.push((variable, header.value()));
        }
        servers.insert(server_name(&credential.id), entry);
    }
    (Value::Object(servers), secrets)
}

pub fn prepare_with(home: &Home, vault: &Vault, kind: AgentKind, agent: AgentId, ids: &[String]) -> Delivery {
    let mut delivery = Delivery::default();
    let credentials = collect(home, vault, ids, &mut delivery.notes);
    if credentials.is_empty() {
        return delivery;
    }
    let mut secrets = Vec::new();
    match kind {
        AgentKind::Claude => {
            let file = home.mcp_file(agent);
            match fsutil::write_json_atomic(&file, &claude(&credentials)) {
                Ok(()) => delivery.args = vec![CLAUDE_CONFIG_OPTION.to_string(), file.to_string_lossy().into_owned()],
                Err(err) => delivery.notes.push(format!("could not write the MCP configuration: {err}")),
            }
        }
        AgentKind::Codex => {
            let (args, env) = codex(&credentials, &mut delivery.notes);
            delivery.args = args;
            secrets = env;
        }
        AgentKind::Opencode | AgentKind::Kilo => {
            let (servers, env) = opencode(&credentials);
            delivery.mcp = Some(servers);
            secrets = env;
        }
        _ => {}
    }
    if !secrets.is_empty()
        && let Err(err) = fsutil::write_json_atomic(&home.mcp_env_file(agent), &secrets)
    {
        delivery.args.clear();
        delivery.mcp = None;
        delivery.notes.push(format!("could not write the MCP credentials: {err}"));
    }
    delivery
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::service::{connect_without_login, resolve, set_enabled};
    use crate::connectors::{ApiKey, Auth, connections};
    use crate::vault::{Preference, Secret, connector_name};
    use std::fs;

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-deliver-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        fs::create_dir_all(home.agent_dir(7)).unwrap();
        home
    }

    fn vault(home: &Home) -> Vault {
        Vault::open_as(home, "OctoTest", Preference::File).unwrap()
    }

    fn add(home: &Home, vault: &Vault, url: &str, name: &str, key: Option<&str>, header: Option<&str>) -> String {
        let resolved = resolve(home, None, Some(url), Some(name)).unwrap();
        let auth = if key.is_some() { Auth::ApiKey } else { Auth::None };
        connect_without_login(home, vault, &resolved, auth, key.map(ApiKey::new).as_ref(), header).unwrap();
        resolved.id
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    fn read(path: std::path::PathBuf) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn claude_gets_a_config_file_with_http_servers_and_their_headers() {
        let home = temp_home("claude");
        let vault = vault(&home);
        let keyed = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        let open = add(&home, &vault, "https://b.example.com/mcp", "B", None, None);
        let delivery = prepare_with(&home, &vault, AgentKind::Claude, 7, &[keyed.clone(), open.clone()]);
        let file = home.mcp_file(7);
        assert_eq!(delivery.args, vec!["--mcp-config".to_string(), file.to_string_lossy().into_owned()]);
        assert!(delivery.notes.is_empty() && delivery.mcp.is_none());
        assert_eq!(
            read(file),
            json!({ "mcpServers": {
                "octo-custom-1": { "type": "http", "url": "https://a.example.com/mcp", "headers": { "Authorization": "Bearer key-a" } },
                "octo-custom-2": { "type": "http", "url": "https://b.example.com/mcp" }
            }})
        );
        assert!(!home.mcp_env_file(7).exists());
        assert!(!delivery.args.join(" ").contains("key-a"));
    }

    #[test]
    fn codex_gets_one_override_per_setting_and_its_token_only_through_the_environment() {
        let home = temp_home("codex");
        let vault = vault(&home);
        let bearer = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        let custom = add(&home, &vault, "https://b.example.com/mcp", "B", Some("key-b"), Some("X-Api-Key"));
        let open = add(&home, &vault, "https://c.example.com/mcp", "C", None, None);
        let delivery = prepare_with(&home, &vault, AgentKind::Codex, 7, &[bearer, custom, open]);
        assert_eq!(
            delivery.args,
            [
                "-c",
                r#"mcp_servers.octo-custom-1.url="https://a.example.com/mcp""#,
                "-c",
                r#"mcp_servers.octo-custom-1.bearer_token_env_var="OCTO_MCP_CUSTOM_1_TOKEN""#,
                "-c",
                r#"mcp_servers.octo-custom-2.url="https://b.example.com/mcp""#,
                "-c",
                r#"mcp_servers.octo-custom-2.env_http_headers={ "X-Api-Key" = "OCTO_MCP_CUSTOM_2_TOKEN" }"#,
                "-c",
                r#"mcp_servers.octo-custom-3.url="https://c.example.com/mcp""#,
            ]
        );
        assert_eq!(
            secret_env(&home, 7),
            vec![
                ("OCTO_MCP_CUSTOM_1_TOKEN".to_string(), "Bearer key-a".to_string()),
                ("OCTO_MCP_CUSTOM_2_TOKEN".to_string(), "key-b".to_string()),
            ]
        );
        assert!(!delivery.args.join(" ").contains("key-"));
    }

    #[test]
    fn opencode_and_kilo_get_a_remote_server_whose_header_reads_the_environment() {
        let home = temp_home("opencode");
        let vault = vault(&home);
        let keyed = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        for kind in [AgentKind::Opencode, AgentKind::Kilo] {
            let delivery = prepare_with(&home, &vault, kind, 7, std::slice::from_ref(&keyed));
            assert!(delivery.args.is_empty());
            assert_eq!(
                delivery.mcp.unwrap(),
                json!({ "octo-custom-1": {
                    "type": "remote",
                    "url": "https://a.example.com/mcp",
                    "enabled": true,
                    "headers": { "Authorization": "{env:OCTO_MCP_CUSTOM_1_TOKEN}" }
                }})
            );
            assert_eq!(secret_env(&home, 7), vec![("OCTO_MCP_CUSTOM_1_TOKEN".to_string(), "Bearer key-a".to_string())]);
        }
    }

    #[test]
    fn a_disabled_connector_is_left_out_and_one_that_needs_a_login_is_reported() {
        let home = temp_home("skipped");
        let vault = vault(&home);
        let on = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        let off = add(&home, &vault, "https://b.example.com/mcp", "B", Some("key-b"), None);
        let lost = add(&home, &vault, "https://c.example.com/mcp", "C", Some("key-c"), None);
        set_enabled(&home, &vault, &off, false).unwrap();
        vault.delete(&connector_name(&lost, "api_key")).unwrap();
        set_enabled(&home, &vault, &lost, false).unwrap();
        set_enabled(&home, &vault, &lost, true).unwrap();
        let delivery = prepare_with(&home, &vault, AgentKind::Claude, 7, &[on, off, lost.clone(), "ghost".to_string()]);
        let servers = read(home.mcp_file(7))["mcpServers"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(servers, vec!["octo-custom-1"]);
        assert_eq!(delivery.notes.len(), 2);
        assert!(delivery.notes[0].starts_with(&format!("{lost}: ")));
        assert_eq!(delivery.notes[1], format!("ghost: {}", connections::UNKNOWN));
    }

    #[test]
    fn nothing_is_written_when_no_connector_can_be_delivered() {
        let home = temp_home("none");
        let vault = vault(&home);
        let delivery = prepare_with(&home, &vault, AgentKind::Claude, 7, &ids(&["ghost"]));
        assert!(delivery.args.is_empty() && !home.mcp_file(7).exists() && !home.mcp_env_file(7).exists());
        assert_eq!(prepare(&home, AgentKind::Claude, 7, &[]), Delivery::default());
    }

    #[test]
    fn kinds_without_a_launch_time_configuration_say_so() {
        let home = temp_home("unsupported");
        for kind in [
            AgentKind::Antigravity,
            AgentKind::Grok,
            AgentKind::Qwen,
            AgentKind::Kimi,
            AgentKind::Pi,
            AgentKind::Cursor,
            AgentKind::Kiro,
        ] {
            assert!(!supports(kind));
            let delivery = prepare(&home, kind, 7, &ids(&["github"]));
            assert!(delivery.args.is_empty() && delivery.mcp.is_none());
            assert_eq!(delivery.notes.len(), 1);
            assert!(delivery.notes[0].starts_with(kind.label()));
        }
        assert_eq!(prepare(&home, AgentKind::Terminal, 7, &ids(&["github"])), Delivery::default());
        assert!([AgentKind::Claude, AgentKind::Codex, AgentKind::Opencode, AgentKind::Kilo].into_iter().all(supports));
    }

    #[test]
    fn the_same_connector_listed_twice_is_delivered_once() {
        let home = temp_home("dedupe");
        let vault = vault(&home);
        let id = add(&home, &vault, "https://a.example.com/mcp", "A", None, None);
        prepare_with(&home, &vault, AgentKind::Claude, 7, &[id.clone(), id]);
        assert_eq!(read(home.mcp_file(7))["mcpServers"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn the_files_are_removed_when_the_agent_ends_and_stale_ones_never_survive_a_new_launch() {
        let home = temp_home("cleanup");
        let vault = vault(&home);
        let id = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        prepare_with(&home, &vault, AgentKind::Claude, 7, std::slice::from_ref(&id));
        prepare_with(&home, &vault, AgentKind::Codex, 7, std::slice::from_ref(&id));
        assert!(home.mcp_file(7).exists() && home.mcp_env_file(7).exists());
        cleanup(&home, 7);
        assert!(!home.mcp_file(7).exists() && !home.mcp_env_file(7).exists());
        cleanup(&home, 7);
        prepare_with(&home, &vault, AgentKind::Claude, 7, &[id]);
        fsutil::write_json_atomic(&home.mcp_env_file(7), &json!([["A", "b"]])).unwrap();
        let again = prepare(&home, AgentKind::Claude, 7, &[]);
        assert_eq!(again, Delivery::default());
        assert!(!home.mcp_file(7).exists() && !home.mcp_env_file(7).exists());
    }

    #[test]
    fn the_secret_file_is_read_once_and_gone_and_an_unused_config_does_not_stay() {
        let home = temp_home("taken");
        let vault = vault(&home);
        let id = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        prepare_with(&home, &vault, AgentKind::Codex, 7, std::slice::from_ref(&id));
        let taken = take_secret_env(&home, 7);
        assert_eq!(taken, vec![("OCTO_MCP_CUSTOM_1_TOKEN".to_string(), "Bearer key-a".to_string())]);
        assert!(!home.mcp_env_file(7).exists());
        assert!(take_secret_env(&home, 7).is_empty());
        let delivery = prepare_with(&home, &vault, AgentKind::Claude, 7, &[id]);
        drop_unused(&home, 7, &delivery.args);
        assert!(home.mcp_file(7).exists(), "the file the agent was told to read stays");
        drop_unused(&home, 7, &["--model".to_string()]);
        assert!(!home.mcp_file(7).exists());
    }

    #[test]
    fn the_sweep_removes_the_files_of_agents_that_ended_or_are_gone_and_keeps_the_ones_in_use() {
        let home = temp_home("sweep");
        let leave = |agent: AgentId| {
            fs::create_dir_all(home.agent_dir(agent)).unwrap();
            fs::write(home.mcp_file(agent), "{}").unwrap();
            fs::write(home.mcp_env_file(agent), "[]").unwrap();
        };
        let exists = |agent: AgentId| home.mcp_file(agent).exists() || home.mcp_env_file(agent).exists();
        for agent in 1..=5 {
            leave(agent);
            if agent != 5 {
                fs::write(home.agent_file(agent), "{}").unwrap();
            }
        }
        fs::write(home.exit_file(1), "{}").unwrap();
        fs::write(home.runtime_file(2), "{}").unwrap();
        let now = SystemTime::now();
        sweep(&home, now);
        assert!(!exists(1), "ended");
        assert!(exists(2), "running");
        assert!(exists(3), "just prepared, the holder has not started yet");
        assert!(exists(4));
        assert!(!exists(5), "its agent is gone");
        sweep(&home, now + STALE_AFTER + Duration::from_secs(1));
        assert!(exists(2), "a running agent is never swept");
        assert!(!exists(3) && !exists(4), "a launch that never started leaves nothing behind");
        assert!(home.agent_dir(2).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_files_with_tokens_are_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let home = temp_home("private");
        let vault = vault(&home);
        let id = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        prepare_with(&home, &vault, AgentKind::Claude, 7, std::slice::from_ref(&id));
        prepare_with(&home, &vault, AgentKind::Codex, 7, &[id]);
        for file in [home.mcp_file(7), home.mcp_env_file(7)] {
            assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn secrets_stay_out_of_the_notes() {
        let home = temp_home("notes");
        let vault = vault(&home);
        let id = add(&home, &vault, "https://a.example.com/mcp", "A", Some("key-a"), None);
        vault.set(&connector_name(&id, "api_key"), &Secret::new("key-a")).unwrap();
        let delivery = prepare_with(&home, &vault, AgentKind::Claude, 7, &[id, "ghost".into()]);
        assert!(!format!("{delivery:?}").contains("key-a"));
    }
}
