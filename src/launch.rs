use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use serde::Deserialize;

use crate::bots::Autonomy;
use crate::config::Config;
use crate::connectors::deliver::{self, Delivery};
use crate::fsutil;
use crate::holder;
use crate::hooks;
use crate::model::{
    AgentId, AgentKind, AgentRecord, BotAccess, LaunchSpec, ModelChoice, NewAgent, RuntimeInfo, SavedNested, TestTarget,
};
use crate::models;
use crate::nested_resume;
use crate::paths::{HOME_ENV, Home, normalize_for_compare, user_home};
use crate::protocol::TermSize;
use crate::store::Store;
use crate::update;
use crate::util::{civil_date_from_ms, fnv1a64, is_uuid, new_uuid_v4};
use crate::worktree;

pub const HOLDER_COMMAND: &str = "__holder";
pub const HOLDER_PREFIX: &str = "octo-holder-";
const LEGACY_HOLDER_PREFIX: &str = "orkai-holder-";
pub const AGENT_ID_ENV: &str = "ORKAI_AGENT_ID";
const RUNTIME_POLL: Duration = Duration::from_millis(25);
const DAY_MS: u64 = 86_400_000;
const SESSION_CLOCK_SKEW_MS: u64 = 60_000;
const NESTED_DETECT_LAG_MS: u64 = 5_000;
const OUTPUT_POLL: Duration = Duration::from_millis(20);
const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
const OUTPUT_DRAIN: Duration = Duration::from_secs(2);
const MAX_ERROR_BYTES: usize = 16 * 1024;
const SESSION_LIST_TIMEOUT: Duration = Duration::from_secs(30);
const SESSION_LIST_LIMIT: &str = "100";
const LISTED_SESSION_PREFIX: &str = "ses_";
const OPENCODE_CONFIG_CONTENT: &str = "OPENCODE_CONFIG_CONTENT";
const KILO_CONFIG_CONTENT: &str = "KILO_CONFIG_CONTENT";
const OPENCODE_PURE: &str = "OPENCODE_PURE";
const KILO_PURE: &str = "KILO_PURE";
const PURE_ON: &str = "1";
const MCP_CONFIG_KEY: &str = "mcp";
const KILO_NO_DAEMON: &str = "KILO_NO_DAEMON";
const NO_DAEMON_ON: &str = "1";
const PROMPT_OPTION: &str = "--prompt";
const MODEL_OPTION: &str = "--model";
const ADD_DIR_OPTION: &str = "--add-dir";
const ALLOWED_TOOLS_OPTION: &str = "--allowedTools";
const MODEL_SHORT_OPTION: &str = "-m";
pub(crate) const KIRO_CHAT: &str = "chat";
const KIRO_V3_OPTION: &str = "--v3";
const KIRO_RESUME_OPTION: &str = "--resume";
const CLAUDE_EFFORT_OPTION: &str = "--effort";
const CODEX_CONFIG_OPTIONS: &[&str] = &["-c", "--config"];
const CODEX_EFFORT_KEY: &str = "model_reasoning_effort=";
const AGY_STATUS_ENV: &str = "AGY_CLI_OSC7501";
const AGY_STATUS_ON: &str = "on";
const AGY_CONVERSATIONS: [&str; 2] = ["cache", "last_conversations.json"];
const PI_STATUS_ENV: &str = "PI_PROGRAM_STATUS";
const PI_STATUS_ON: &str = "1";
const PI_HOME_ENV: &str = "PI_CODING_AGENT_DIR";
const PI_SESSION_DIR_ENV: &str = "PI_CODING_AGENT_SESSION_DIR";
const PI_HOME_DIR: &str = ".pi";
const PI_AGENT_DIR: &str = "agent";
const PI_SESSIONS: &str = "sessions";
const PI_SESSION_SUFFIX: &str = ".jsonl";
const CURSOR_HOME_ENV: &str = "CURSOR_CONFIG_DIR";
const CURSOR_HOME_DIR: &str = ".cursor";
const CURSOR_XDG_DIR: &str = "cursor";
const CURSOR_CHATS: &str = "chats";
const KIMI_SESSION_INDEX: &str = "session_index.jsonl";
const KIMI_STATE: &str = "state.json";
const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
const ENV_REMOVE: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_PID",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    crate::update::UPDATED_ENV,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    Fresh,
    Resume,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

pub fn resolve_program(name: &str) -> io::Result<PathBuf> {
    let path = Path::new(name);
    if path.components().count() > 1 || path.is_absolute() {
        return if path.exists() {
            Ok(path.to_path_buf())
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, format!("{name} not found")))
        };
    }
    which::which(name).map_err(|_| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("'{name}' was not found in PATH; install it or set its command in config.json"),
        )
    })
}

pub fn installed_kinds(config: &Config) -> Vec<AgentKind> {
    AgentKind::ALL
        .into_iter()
        .filter(|kind| config.agent(*kind).is_none_or(|(command, _)| resolve_program(command).is_ok()))
        .collect()
}

pub fn default_shell(config: &Config) -> (String, Vec<String>) {
    if let Some(shell) = config.shell.as_ref().filter(|s| !s.trim().is_empty()) {
        return (shell.clone(), config.shell_args.clone());
    }
    if cfg!(windows) {
        let shell = if which::which("pwsh").is_ok() { "pwsh" } else { "powershell" };
        (shell.to_string(), vec!["-NoLogo".to_string()])
    } else {
        let shell = std::env::var("SHELL").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
            if Path::new("/bin/bash").exists() { "/bin/bash".to_string() } else { "/bin/sh".to_string() }
        });
        (shell, Vec::new())
    }
}

const CMD_UNSAFE: &[char] = &['&', '|', '<', '>', '^', '%', '"', '(', ')', '!', '\r', '\n'];
const SHIM_DIR_MARKERS: [&str; 2] = ["%dp0%\\", "%~dp0"];
const SHIM_ARGS: &str = "%*";
const MAX_SHIM_BYTES: u64 = 4 * 1024;
const CMD_DROPPED_EXTRAS: &str = "hooks and connectors were not passed to the agent: its command is a .cmd script that cannot take their special characters";

pub fn npm_shim_target(shim: &Path) -> Option<PathBuf> {
    if fs::metadata(shim).ok()?.len() > MAX_SHIM_BYTES {
        return None;
    }
    let text = fs::read_to_string(shim).ok()?;
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    let quoted = line.strip_suffix(SHIM_ARGS)?.trim();
    let target = quoted.strip_prefix('"')?.strip_suffix('"')?;
    let relative = SHIM_DIR_MARKERS.iter().find_map(|marker| target.strip_prefix(marker))?;
    let is_exe = relative.to_ascii_lowercase().ends_with(".exe");
    if !is_exe || relative.contains(['%', '"']) {
        return None;
    }
    let exe = shim.parent()?.join(relative.replace('/', "\\"));
    exe.is_file().then_some(exe)
}

pub fn wrap_for_platform(program: PathBuf, args: Vec<String>) -> io::Result<(PathBuf, Vec<String>)> {
    let is_batch = cfg!(windows)
        && program
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .is_some_and(|e| e == "cmd" || e == "bat");
    if !is_batch {
        return Ok((program, args));
    }
    if let Some(exe) = npm_shim_target(&program) {
        return Ok((exe, args));
    }
    let program_text = program.to_string_lossy().into_owned();
    if program_text.contains(CMD_UNSAFE) || args.iter().any(|a| a.contains(CMD_UNSAFE)) {
        return Err(invalid(format!(
            "refusing to run {program_text} through cmd.exe with special characters in its arguments"
        )));
    }
    let comspec =
        std::env::var_os("ComSpec").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
    let mut wrapped = vec!["/d".to_string(), "/c".to_string(), program_text];
    wrapped.extend(args);
    Ok((comspec, wrapped))
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn home_dir(env: &str, default: &str) -> Option<PathBuf> {
    env_dir(env).or_else(|| user_home().map(|h| h.join(default)))
}

fn xdg_data_dir(app: &str) -> Option<PathBuf> {
    env_dir("XDG_DATA_HOME").or_else(|| user_home().map(|h| h.join(".local").join("share"))).map(|dir| dir.join(app))
}

pub fn claude_home() -> Option<PathBuf> {
    home_dir("CLAUDE_CONFIG_DIR", ".claude")
}

pub fn codex_home() -> Option<PathBuf> {
    home_dir("CODEX_HOME", ".codex")
}

fn xdg_config_dir(app: &str) -> Option<PathBuf> {
    env_dir("XDG_CONFIG_HOME").or_else(|| user_home().map(|h| h.join(".config"))).map(|dir| dir.join(app))
}

pub fn kilo_config_dir() -> Option<PathBuf> {
    xdg_config_dir("kilo")
}

pub fn opencode_config_dir() -> Option<PathBuf> {
    xdg_config_dir("opencode")
}

pub fn kilo_data_dir() -> Option<PathBuf> {
    xdg_data_dir("kilo")
}

pub fn opencode_data_dir() -> Option<PathBuf> {
    xdg_data_dir("opencode")
}

pub fn antigravity_home() -> Option<PathBuf> {
    user_home().map(|h| h.join(".gemini").join("antigravity-cli"))
}

pub fn grok_home() -> Option<PathBuf> {
    home_dir("GROK_HOME", ".grok")
}

pub fn qwen_home() -> Option<PathBuf> {
    home_dir("QWEN_HOME", ".qwen")
}

pub fn qwen_runtime_dir() -> Option<PathBuf> {
    env_dir("QWEN_RUNTIME_DIR").or_else(qwen_home)
}

pub fn kimi_home() -> Option<PathBuf> {
    home_dir("KIMI_CODE_HOME", ".kimi-code")
}

pub fn pi_agent_dir() -> Option<PathBuf> {
    env_dir(PI_HOME_ENV).or_else(|| user_home().map(|home| home.join(PI_HOME_DIR).join(PI_AGENT_DIR)))
}

pub fn pi_sessions_dir() -> Option<PathBuf> {
    env_dir(PI_SESSION_DIR_ENV).or_else(|| pi_agent_dir().map(|agent| agent.join(PI_SESSIONS)))
}

pub fn cursor_home() -> Option<PathBuf> {
    env_dir(CURSOR_HOME_ENV)
        .or_else(|| env_dir("XDG_CONFIG_HOME").map(|dir| dir.join(CURSOR_XDG_DIR)))
        .or_else(|| user_home().map(|home| home.join(CURSOR_HOME_DIR)))
}

#[derive(Clone, Debug, Default)]
pub struct Homes {
    pub claude: Option<PathBuf>,
    pub qwen: Option<PathBuf>,
    pub grok: Option<PathBuf>,
    pub pi: Option<PathBuf>,
}

impl Homes {
    pub fn detect() -> Self {
        Self { claude: claude_home(), qwen: qwen_runtime_dir(), grok: grok_home(), pi: pi_sessions_dir() }
    }
}

fn found_under_any(parent: &Path, child: &Path) -> bool {
    fs::read_dir(parent).map(|entries| entries.flatten().any(|e| e.path().join(child).exists())).unwrap_or(false)
}

pub fn claude_transcript_exists(claude_home: &Path, session_id: &str) -> bool {
    found_under_any(&claude_home.join("projects"), Path::new(&format!("{session_id}.jsonl")))
}

pub fn qwen_transcript_exists(qwen_runtime: &Path, session_id: &str) -> bool {
    found_under_any(&qwen_runtime.join("projects"), &Path::new("chats").join(format!("{session_id}.jsonl")))
}

pub fn grok_session_exists(grok_home: &Path, session_id: &str) -> bool {
    found_under_any(&grok_home.join("sessions"), Path::new(session_id))
}

pub fn pi_session_exists(pi_sessions: &Path, session_id: &str) -> bool {
    let suffix = format!("_{session_id}{PI_SESSION_SUFFIX}");
    let holds = |folder: &Path| {
        fs::read_dir(folder)
            .map(|files| files.flatten().any(|file| file.file_name().to_string_lossy().ends_with(&suffix)))
            .unwrap_or(false)
    };
    fs::read_dir(pi_sessions).map(|folders| folders.flatten().any(|folder| holds(&folder.path()))).unwrap_or(false)
}

#[cfg(windows)]
pub fn without_console(command: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(unix)]
pub fn without_console(command: &mut Command) -> &mut Command {
    command
}

pub fn command_output(command: &mut Command, timeout: Duration) -> Option<String> {
    capped_output(command, None, MAX_OUTPUT_BYTES, timeout, |_| {}).ok().map(|reply| reply.output)
}

pub struct Reply {
    pub output: String,
    pub errors: String,
    pub code: Option<i32>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NoReply {
    NotStarted(String),
    TimedOut,
    Unreadable,
}

pub fn command_reply(
    command: &mut Command,
    input: Vec<u8>,
    limit: u64,
    timeout: Duration,
    spawned: impl FnOnce(u32),
) -> Result<Reply, NoReply> {
    capped_output(command, Some(input), limit, timeout, spawned)
}

fn tail_of(mut source: impl io::Read, limit: usize) -> String {
    let mut kept: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4 * 1024];
    while let Ok(read) = source.read(&mut chunk) {
        if read == 0 {
            break;
        }
        kept.extend_from_slice(&chunk[..read]);
        let extra = kept.len().saturating_sub(limit);
        kept.drain(..extra);
    }
    String::from_utf8_lossy(&kept).into_owned()
}

fn capped_output(
    command: &mut Command,
    input: Option<Vec<u8>>,
    limit: u64,
    timeout: Duration,
    spawned: impl FnOnce(u32),
) -> Result<Reply, NoReply> {
    let piped = |wanted: bool| if wanted { Stdio::piped() } else { Stdio::null() };
    let fed = input.is_some();
    let command = without_console(command).stdin(piped(fed)).stdout(Stdio::piped()).stderr(piped(fed));
    if fed {
        lead_own_group(command);
    }
    let mut child = command.spawn().map_err(|err| NoReply::NotStarted(err.to_string()))?;
    spawned(child.id());
    let stdout = child.stdout.take().ok_or(NoReply::Unreadable)?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        thread::spawn(move || {
            let _ = io::Write::write_all(&mut stdin, &input);
        });
    }
    let errors = child.stderr.take().map(|stderr| {
        let (sender, received) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = sender.send(tail_of(stderr, MAX_ERROR_BYTES));
        });
        received
    });
    let (sender, received) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        let read = io::Read::read_to_string(&mut io::Read::take(stdout, limit), &mut text);
        let _ = sender.send(read.ok().map(|_| text));
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        let failure = match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(OUTPUT_POLL);
                continue;
            }
            Ok(None) => NoReply::TimedOut,
            Err(_) => NoReply::Unreadable,
        };
        if fed {
            kill_process_group(child.id())
        } else {
            kill_process_tree(child.id())
        }
        let _ = child.wait();
        return Err(failure);
    };
    let output = received.recv_timeout(OUTPUT_DRAIN).ok().flatten().ok_or(NoReply::Unreadable)?;
    let errors = errors.and_then(|received| received.recv_timeout(OUTPUT_DRAIN).ok()).unwrap_or_default();
    Ok(Reply { output, errors, code: status.code() })
}

fn sorted_dir_names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .map(|entries| entries.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn codex_meta(line: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let source = value.get("payload").filter(|p| p.get("id").is_some()).unwrap_or(&value);
    if source.get("source").and_then(|s| s.get("subagent")).is_some() {
        return None;
    }
    let id = source.get("id")?.as_str()?.to_string();
    let cwd = source.get("cwd")?.as_str()?.to_string();
    Some((id, cwd))
}

pub fn is_safe_session_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn recent_codex_rollouts(codex_home: &Path, since_ms: u64) -> Vec<PathBuf> {
    let root = codex_home.join("sessions");
    let (y, m, d) = civil_date_from_ms(since_ms.saturating_sub(DAY_MS));
    let floor = format!("{y:04}/{m:02}/{d:02}");
    let threshold = since_ms.saturating_sub(SESSION_CLOCK_SKEW_MS);
    let mut files: Vec<PathBuf> = Vec::new();
    for year in sorted_dir_names(&root) {
        for month in sorted_dir_names(&root.join(&year)) {
            for day in sorted_dir_names(&root.join(&year).join(&month)) {
                if format!("{year}/{month}/{day}") < floor {
                    continue;
                }
                let dir = root.join(&year).join(&month).join(&day);
                for name in sorted_dir_names(&dir) {
                    if !(name.starts_with("rollout-") && name.ends_with(".jsonl")) {
                        continue;
                    }
                    let path = dir.join(&name);
                    let modified = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                        .unwrap_or(0);
                    if modified >= threshold {
                        files.push(path);
                    }
                }
            }
        }
    }
    files
}

pub fn find_codex_session(codex_home: &Path, cwd: &Path, since_ms: u64, exclude: &[String]) -> Option<String> {
    let target = normalize_for_compare(cwd);
    for path in recent_codex_rollouts(codex_home, since_ms) {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Some((id, session_cwd)) = text.lines().next().and_then(codex_meta) else { continue };
        if normalize_for_compare(Path::new(&session_cwd)) == target && !exclude.contains(&id) && is_safe_session_id(&id)
        {
            return Some(id);
        }
    }
    None
}

#[derive(Deserialize)]
struct ListedSession {
    id: String,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    directory: String,
}

pub fn pick_listed_session(listing: &str, cwd: &Path, since_ms: u64, exclude: &[String]) -> Option<String> {
    let sessions: Vec<ListedSession> = serde_json::from_str(listing.trim()).ok()?;
    let target = normalize_for_compare(cwd);
    let threshold = since_ms.saturating_sub(SESSION_CLOCK_SKEW_MS);
    sessions
        .into_iter()
        .filter(|s| s.id.starts_with(LISTED_SESSION_PREFIX) && is_safe_session_id(&s.id) && !exclude.contains(&s.id))
        .filter(|s| s.created >= threshold && normalize_for_compare(Path::new(&s.directory)) == target)
        .min_by_key(|s| (s.created < since_ms, s.created))
        .map(|s| s.id)
}

fn listed_sessions(kind: AgentKind, program: &str, cwd: &Path) -> Option<String> {
    let args = ["session", "list", "--format", "json", "-n", SESSION_LIST_LIMIT].map(str::to_string).to_vec();
    let (program, args) = wrap_for_platform(resolve_program(program).ok()?, args).ok()?;
    let pure = if kind == AgentKind::Kilo { KILO_PURE } else { OPENCODE_PURE };
    command_output(Command::new(program).args(args).current_dir(cwd).env(pure, PURE_ON), SESSION_LIST_TIMEOUT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KimiIndexEntry {
    session_id: String,
    #[serde(default)]
    session_dir: Option<PathBuf>,
    #[serde(default)]
    work_dir: PathBuf,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct KimiState {
    created_at: u64,
}

pub fn find_kimi_session(kimi_home: &Path, cwd: &Path, since_ms: u64, exclude: &[String]) -> Option<String> {
    let index = kimi_home.join(KIMI_SESSION_INDEX);
    if fs::metadata(&index).ok()?.len() > MAX_INDEX_BYTES {
        return None;
    }
    let target = normalize_for_compare(cwd);
    let threshold = since_ms.saturating_sub(SESSION_CLOCK_SKEW_MS);
    fs::read_to_string(index)
        .ok()?
        .lines()
        .filter_map(|line| serde_json::from_str::<KimiIndexEntry>(line).ok())
        .filter(|e| is_safe_session_id(&e.session_id) && !exclude.contains(&e.session_id))
        .filter(|e| normalize_for_compare(&e.work_dir) == target)
        .filter_map(|e| {
            let dir = e.session_dir.map(|dir| kimi_home.join(dir))?;
            let state: KimiState = fsutil::read_json_opt(&dir.join(KIMI_STATE)).ok().flatten()?;
            (state.created_at >= threshold).then_some(((state.created_at < since_ms, state.created_at), e.session_id))
        })
        .min()
        .map(|(_, id)| id)
}

pub fn cursor_workspace_key(cwd: &Path) -> String {
    Md5::digest(cwd.to_string_lossy().as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn created_ms(path: &Path) -> Option<u64> {
    let meta = fs::metadata(path).ok()?;
    let created = meta.created().or_else(|_| meta.modified()).ok()?;
    let since_epoch = created.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX))
}

pub fn find_cursor_chat(cursor_home: &Path, cwd: &Path, since_ms: u64, exclude: &[String]) -> Option<String> {
    let chats = cursor_home.join(CURSOR_CHATS).join(cursor_workspace_key(cwd));
    let threshold = since_ms.saturating_sub(SESSION_CLOCK_SKEW_MS);
    fs::read_dir(chats)
        .ok()?
        .flatten()
        .filter_map(|chat| {
            let id = chat
                .file_name()
                .to_str()
                .filter(|id| is_uuid(id) && !exclude.iter().any(|taken| taken == id))?
                .to_string();
            let created = created_ms(&chat.path())?;
            (created >= threshold).then_some(((created < since_ms, created), id))
        })
        .min()
        .map(|(_, id)| id)
}

pub fn find_antigravity_conversation(agy_home: &Path, cwd: &Path, exclude: &[String]) -> Option<String> {
    let file = AGY_CONVERSATIONS.iter().fold(agy_home.to_path_buf(), |dir, part| dir.join(part));
    let latest: BTreeMap<String, String> = fsutil::read_json_opt(&file).ok().flatten()?;
    let target = normalize_for_compare(cwd);
    latest
        .into_iter()
        .find(|(dir, _)| normalize_for_compare(Path::new(dir)) == target)
        .map(|(_, id)| id)
        .filter(|id| is_uuid(id) && !exclude.contains(id))
}

pub struct HookSetup {
    pub exe: PathBuf,
    pub claude_settings: PathBuf,
    pub qwen_settings: PathBuf,
    pub plugin: PathBuf,
    pub codex_home: Option<PathBuf>,
    pub connectors: Delivery,
    pub dropped: Cell<bool>,
}

#[derive(Default)]
struct HookLaunch {
    args: Vec<String>,
    env: Vec<(String, String)>,
}

impl HookLaunch {
    fn args(args: Vec<String>) -> Self {
        Self { args, env: Vec::new() }
    }

    fn env(name: &str, value: String) -> Self {
        Self { args: Vec::new(), env: vec![(name.to_string(), value)] }
    }
}

fn names_option(args: &[String], option: &str) -> bool {
    args.iter().any(|arg| arg == option || arg.starts_with(&format!("{option}=")))
}

fn model_options(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Codex | AgentKind::Kilo | AgentKind::Opencode | AgentKind::Qwen => {
            &[MODEL_OPTION, MODEL_SHORT_OPTION]
        }
        AgentKind::Claude
        | AgentKind::Antigravity
        | AgentKind::Grok
        | AgentKind::Kimi
        | AgentKind::Pi
        | AgentKind::Cursor
        | AgentKind::Kiro => &[MODEL_OPTION],
        AgentKind::Terminal => &[],
    }
}

pub fn without_model(args: Vec<String>, kind: AgentKind) -> Vec<String> {
    let options = model_options(kind);
    let mut kept = Vec::with_capacity(args.len());
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        if arg.split_once('=').is_some_and(|(option, _)| options.contains(&option)) {
            continue;
        }
        if options.contains(&arg.as_str()) {
            args.next_if(|value| !value.starts_with('-'));
            continue;
        }
        kept.push(arg);
    }
    kept
}

pub fn takes_effort(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex)
}

fn first_input(record: &AgentRecord) -> Option<String> {
    let instructions = record.profile.as_ref().map_or("", |profile| profile.instructions.trim());
    let task = record.task.trim();
    match (instructions.is_empty(), task.is_empty()) {
        (true, _) => non_empty(task),
        (false, true) => Some(instructions.to_string()),
        (false, false) => Some(format!(
            "{instructions}

{task}"
        )),
    }
}

fn with_effort(args: Vec<String>, kind: AgentKind, effort: &str) -> Vec<String> {
    let mut kept = Vec::with_capacity(args.len() + 2);
    let mut args = args.into_iter().peekable();
    match kind {
        AgentKind::Claude => {
            while let Some(arg) = args.next() {
                if arg.split_once('=').is_some_and(|(option, _)| option == CLAUDE_EFFORT_OPTION) {
                    continue;
                }
                if arg == CLAUDE_EFFORT_OPTION {
                    args.next_if(|value| !value.starts_with('-'));
                    continue;
                }
                kept.push(arg);
            }
            kept.extend([CLAUDE_EFFORT_OPTION.to_string(), effort.to_string()]);
        }
        AgentKind::Codex => {
            while let Some(arg) = args.next() {
                if CODEX_CONFIG_OPTIONS.contains(&arg.as_str())
                    && args.next_if(|value| value.starts_with(CODEX_EFFORT_KEY)).is_some()
                {
                    continue;
                }
                kept.push(arg);
            }
            kept.extend([CODEX_CONFIG_OPTIONS[0].to_string(), format!("{CODEX_EFFORT_KEY}{effort}")]);
        }
        _ => kept.extend(args),
    }
    kept
}

pub fn launch_model(spec: &LaunchSpec) -> Option<String> {
    let options = model_options(spec.kind);
    let mut chosen = None;
    let mut args = spec.args.iter();
    while let Some(arg) = args.next() {
        let inline = arg.split_once('=').filter(|(option, _)| options.contains(option)).map(|(_, value)| value);
        if inline.is_some() {
            chosen = inline;
        } else if options.contains(&arg.as_str()) {
            chosen = args.next().map(String::as_str).filter(|value| !value.starts_with('-')).or(chosen);
        }
    }
    chosen.and_then(non_empty)
}

fn env_is_set(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

fn hook_launch(config: &Config, record: &AgentRecord, program: &Path, setup: &HookSetup) -> HookLaunch {
    match record.kind {
        AgentKind::Claude => {
            if names_option(&config.claude_args, "--settings")
                || !hooks::git_bash_available()
                || !hooks::claude_supports_hooks(program)
            {
                return HookLaunch::default();
            }
            let settings = hooks::claude_settings(&hooks::claude_hook_command(&setup.exe, record.id));
            match fsutil::write_json_atomic(&setup.claude_settings, &settings) {
                Ok(()) => HookLaunch::args(vec![
                    "--settings".to_string(),
                    setup.claude_settings.to_string_lossy().into_owned(),
                ]),
                Err(_) => HookLaunch::default(),
            }
        }
        AgentKind::Codex => {
            let configured = config.codex_args.iter().any(|arg| arg.trim_start().starts_with("notify"))
                || setup.codex_home.as_deref().is_some_and(hooks::codex_has_own_notify);
            if configured {
                return HookLaunch::default();
            }
            HookLaunch::args(vec!["-c".to_string(), hooks::codex_notify_override(&setup.exe, record.id)])
        }
        AgentKind::Kilo | AgentKind::Opencode => {
            let variable = if record.kind == AgentKind::Kilo { KILO_CONFIG_CONTENT } else { OPENCODE_CONFIG_CONTENT };
            if env_is_set(variable) {
                return HookLaunch::default();
            }
            match fsutil::write_atomic(&setup.plugin, hooks::opencode_plugin(&setup.exe, record.id).as_bytes()) {
                Ok(()) => HookLaunch::env(variable, hooks::plugin_config(&setup.plugin)),
                Err(_) => HookLaunch::default(),
            }
        }
        AgentKind::Antigravity if !env_is_set(AGY_STATUS_ENV) => HookLaunch::env(AGY_STATUS_ENV, AGY_STATUS_ON.into()),
        AgentKind::Pi if !env_is_set(PI_STATUS_ENV) => HookLaunch::env(PI_STATUS_ENV, PI_STATUS_ON.into()),
        AgentKind::Qwen => {
            if env_is_set(hooks::QWEN_SYSTEM_DEFAULTS_ENV) || hooks::qwen_system_defaults().exists() {
                return HookLaunch::default();
            }
            let Some(command) = hooks::qwen_hook_command(&setup.exe, record.id) else {
                return HookLaunch::default();
            };
            match fsutil::write_json_atomic(&setup.qwen_settings, &hooks::claude_settings(&command)) {
                Ok(()) => {
                    HookLaunch::env(hooks::QWEN_SYSTEM_DEFAULTS_ENV, setup.qwen_settings.to_string_lossy().into_owned())
                }
                Err(_) => HookLaunch::default(),
            }
        }
        AgentKind::Antigravity
        | AgentKind::Grok
        | AgentKind::Kimi
        | AgentKind::Pi
        | AgentKind::Cursor
        | AgentKind::Kiro
        | AgentKind::Terminal => HookLaunch::default(),
    }
}

fn with_mcp_servers(
    kind: AgentKind,
    mut env: Vec<(String, String)>,
    servers: Option<&serde_json::Value>,
) -> Vec<(String, String)> {
    let Some(servers) = servers else { return env };
    let variable = match kind {
        AgentKind::Kilo => KILO_CONFIG_CONTENT,
        AgentKind::Opencode => OPENCODE_CONFIG_CONTENT,
        _ => return env,
    };
    match env.iter_mut().find(|(name, _)| name == variable) {
        Some((_, value)) => {
            if let Ok(mut config) = serde_json::from_str::<serde_json::Value>(value)
                && let Some(object) = config.as_object_mut()
            {
                object.insert(MCP_CONFIG_KEY.to_string(), servers.clone());
                *value = config.to_string();
            }
        }
        None if !env_is_set(variable) => {
            env.push((variable.to_string(), serde_json::json!({ MCP_CONFIG_KEY: servers }).to_string()));
        }
        None => {}
    }
    env
}

fn chosen_session_id(record: &mut AgentRecord) -> io::Result<String> {
    match record.conversation_id.as_deref() {
        Some(id) if is_uuid(id) => Ok(id.to_string()),
        _ => {
            let id = new_uuid_v4()?;
            record.conversation_id = Some(id.clone());
            Ok(id)
        }
    }
}

fn chosen_session_exists(kind: AgentKind, homes: &Homes, session_id: &str) -> bool {
    match kind {
        AgentKind::Claude => homes.claude.as_deref().is_some_and(|dir| claude_transcript_exists(dir, session_id)),
        AgentKind::Qwen => homes.qwen.as_deref().is_some_and(|dir| qwen_transcript_exists(dir, session_id)),
        AgentKind::Grok => homes.grok.as_deref().is_some_and(|dir| grok_session_exists(dir, session_id)),
        AgentKind::Pi => homes.pi.as_deref().is_some_and(|dir| pi_session_exists(dir, session_id)),
        _ => false,
    }
}

pub(crate) fn chosen_session_args(kind: AgentKind, session_id: &str, resume: bool) -> Vec<String> {
    match (kind, resume) {
        (AgentKind::Grok, true) => vec![format!("--resume={session_id}")],
        (AgentKind::Qwen, true) => vec!["--resume".to_string(), session_id.to_string()],
        _ => vec!["--session-id".to_string(), session_id.to_string()],
    }
}

pub(crate) fn resume_args(kind: AgentKind, session_id: &str) -> Vec<String> {
    match kind {
        AgentKind::Antigravity => vec![format!("--conversation={session_id}")],
        AgentKind::Cursor => vec!["--resume".to_string(), session_id.to_string()],
        _ => vec!["--session".to_string(), session_id.to_string()],
    }
}

pub(crate) fn bypass_flag(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::Claude | AgentKind::Antigravity => Some("--dangerously-skip-permissions"),
        AgentKind::Codex => Some("--dangerously-bypass-approvals-and-sandbox"),
        AgentKind::Kilo | AgentKind::Opencode | AgentKind::Kimi => Some("--auto"),
        AgentKind::Grok => Some("--always-approve"),
        AgentKind::Qwen => Some("--yolo"),
        AgentKind::Pi => Some("--approve"),
        AgentKind::Cursor => Some("--force"),
        AgentKind::Kiro => Some("--trust-all-tools"),
        AgentKind::Terminal => None,
    }
}

pub(crate) fn can_confine(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity)
}

pub(crate) fn access_args(kind: AgentKind, access: &BotAccess) -> Vec<String> {
    let mode: &[&str] = match (kind, access.level) {
        (AgentKind::Claude, Autonomy::FolderOnly) => &["--permission-mode", "acceptEdits"],
        (AgentKind::Codex, Autonomy::FolderOnly) => &["--sandbox", "workspace-write", "--ask-for-approval", "never"],
        (AgentKind::Codex, Autonomy::AskBefore) => {
            &["--sandbox", "workspace-write", "--ask-for-approval", "on-request"]
        }
        (AgentKind::Antigravity, Autonomy::FolderOnly) => &["--mode", "accept-edits"],
        (AgentKind::Claude | AgentKind::Antigravity, Autonomy::AskBefore) => &[],
        _ => return Vec::new(),
    };
    let mut args: Vec<String> = mode.iter().map(|arg| arg.to_string()).collect();
    if let Some(memory) = &access.memory {
        args.extend([ADD_DIR_OPTION.to_string(), memory.to_string_lossy().into_owned()]);
        if kind == AgentKind::Claude && access.level == Autonomy::AskBefore {
            args.extend([ALLOWED_TOOLS_OPTION.to_string(), format!("Edit({}/**)", claude_rule_path(memory))]);
        }
    }
    args
}

fn claude_rule_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    match text.split_once(":/") {
        Some((drive, rest)) if drive.len() == 1 => format!("//{}/{rest}", drive.to_lowercase()),
        _ => format!("/{text}"),
    }
}

fn permission_options(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude | AgentKind::Antigravity => &["--dangerously-skip-permissions"],
        AgentKind::Codex => {
            &["--dangerously-bypass-approvals-and-sandbox", "--yolo", "--ask-for-approval", "-a", "--approve-for-me"]
        }
        AgentKind::Kilo | AgentKind::Opencode => &["--auto", "--yolo", "--dangerously-skip-permissions"],
        AgentKind::Grok => &["--always-approve", "--yolo", "--dangerously-skip-permissions"],
        AgentKind::Qwen => &["--yolo", "-y", "--approval-mode"],
        AgentKind::Kimi => &["--auto", "--yolo", "-y", "--yes", "--auto-approve"],
        AgentKind::Pi => &["--approve", "-a", "--no-approve", "-na"],
        AgentKind::Cursor => &["--force", "-f", "--yolo", "--auto-review"],
        AgentKind::Kiro => &["--trust-all-tools", "--trust-tools"],
        AgentKind::Terminal => &[],
    }
}

fn agent_command(config: &Config, kind: AgentKind) -> (String, Vec<String>) {
    config.agent(kind).map(|(command, args)| (command.to_string(), args.to_vec())).unwrap_or_default()
}

fn non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub fn build_spec(
    config: &Config,
    record: &mut AgentRecord,
    mode: LaunchMode,
    size: TermSize,
    homes: &Homes,
    hooks: Option<&HookSetup>,
) -> io::Result<LaunchSpec> {
    let (program_name, mut args, initial_input) = match record.kind {
        AgentKind::Claude => {
            let session_id = chosen_session_id(record)?;
            let resume = mode == LaunchMode::Resume && chosen_session_exists(record.kind, homes, &session_id);
            let mut args = config.claude_args.clone();
            if record.remote_control {
                args.push("--remote-control".to_string());
            }
            if resume {
                args.extend(["--resume".to_string(), session_id]);
            } else {
                args.extend(["--session-id".to_string(), session_id]);
            }
            let input = if resume { None } else { first_input(record) };
            (config.claude_command.clone(), args, input)
        }
        AgentKind::Codex => {
            let resume_id =
                record.conversation_id.clone().filter(|id| mode == LaunchMode::Resume && is_safe_session_id(id));
            match resume_id {
                Some(id) => {
                    let mut args = vec!["resume".to_string(), id];
                    args.extend(config.codex_args.clone());
                    (config.codex_command.clone(), args, None)
                }
                None => (config.codex_command.clone(), config.codex_args.clone(), first_input(record)),
            }
        }
        AgentKind::Grok | AgentKind::Qwen | AgentKind::Pi => {
            let session_id = chosen_session_id(record)?;
            let resume = mode == LaunchMode::Resume && chosen_session_exists(record.kind, homes, &session_id);
            let (command, mut args) = agent_command(config, record.kind);
            args.extend(chosen_session_args(record.kind, &session_id, resume));
            let input = if resume { None } else { first_input(record) };
            (command, args, input)
        }
        AgentKind::Kilo | AgentKind::Opencode | AgentKind::Antigravity | AgentKind::Kimi | AgentKind::Cursor => {
            let resume_id =
                record.conversation_id.clone().filter(|id| mode == LaunchMode::Resume && is_safe_session_id(id));
            let (command, mut args) = agent_command(config, record.kind);
            let input = match resume_id {
                Some(id) => {
                    args.extend(resume_args(record.kind, &id));
                    None
                }
                None => first_input(record),
            };
            (command, args, input)
        }
        AgentKind::Kiro => {
            let (command, user_args) = agent_command(config, record.kind);
            let mut args = vec![KIRO_CHAT.to_string(), KIRO_V3_OPTION.to_string()];
            args.extend(user_args);
            let input = if mode == LaunchMode::Resume {
                args.push(KIRO_RESUME_OPTION.to_string());
                None
            } else {
                first_input(record)
            };
            (command, args, input)
        }
        AgentKind::Terminal => {
            let (shell, args) = default_shell(config);
            (shell, args, first_input(record))
        }
    };
    if record.bypass
        && let Some(flag) = bypass_flag(record.kind)
        && !permission_options(record.kind).iter().any(|option| names_option(&args, option))
    {
        args.push(flag.to_string());
    }
    if let Some(access) = &record.access
        && !permission_options(record.kind).iter().any(|option| names_option(&args, option))
    {
        args.extend(access_args(record.kind, access));
    }
    if let Some(model) = record.model.as_deref().filter(|model| models::is_valid_id(model))
        && !model_options(record.kind).is_empty()
    {
        args = without_model(args, record.kind);
        args.extend([MODEL_OPTION.to_string(), model.to_string()]);
    }
    if let Some(effort) = record.effort.as_deref().filter(|effort| models::is_valid_effort(effort)) {
        args = with_effort(args, record.kind, effort);
    }
    if !record.cwd.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("directory {} does not exist", record.cwd.display()),
        ));
    }
    let resolved = resolve_program(&program_name)?;
    let HookLaunch { args: hook_args, env: hook_env } =
        hooks.map(|setup| hook_launch(config, record, &resolved, setup)).unwrap_or_default();
    let delivered = hooks.map(|setup| setup.connectors.clone()).unwrap_or_default();
    let extra: Vec<String> = delivered.args.iter().chain(&hook_args).cloned().collect();
    let hook_env = with_mcp_servers(record.kind, hook_env, delivered.mcp.as_ref());
    let with_hooks: Vec<String> = match record.kind {
        AgentKind::Codex => extra.iter().chain(&args).cloned().collect(),
        _ => args.iter().chain(&extra).cloned().collect(),
    };
    let prompt = match (record.kind, initial_input.as_deref()) {
        (AgentKind::Kilo | AgentKind::Opencode, Some(task)) => vec![PROMPT_OPTION.to_string(), task.to_string()],
        _ => Vec::new(),
    };
    let with_prompt = with_hooks.iter().chain(&prompt).cloned().collect();
    let ((program, args), initial_input) = match wrap_for_platform(resolved.clone(), with_prompt) {
        Ok(wrapped) if !prompt.is_empty() => (wrapped, None),
        Ok(wrapped) => (wrapped, initial_input),
        Err(_) if !prompt.is_empty() => (wrap_for_platform(resolved, with_hooks)?, initial_input),
        Err(_) if !extra.is_empty() => {
            if let Some(setup) = hooks {
                setup.dropped.set(true);
            }
            (wrap_for_platform(resolved, args)?, initial_input)
        }
        Err(err) => return Err(err),
    };
    let mut env = vec![
        (AGENT_ID_ENV.to_string(), record.id.to_string()),
        ("ORKAI_SESSION".to_string(), record.session.clone()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
    ];
    if cfg!(unix) {
        env.push(("TERM".to_string(), "xterm-256color".to_string()));
    }
    env.extend(hook_env);
    if record.bypass && record.kind == AgentKind::Kilo && !env_is_set(KILO_NO_DAEMON) {
        env.push((KILO_NO_DAEMON.to_string(), NO_DAEMON_ON.to_string()));
    }
    Ok(LaunchSpec {
        kind: record.kind,
        program,
        args,
        cwd: record.cwd.clone(),
        env,
        env_remove: ENV_REMOVE.iter().map(|s| s.to_string()).collect(),
        initial_input,
        rows: size.rows,
        cols: size.cols,
        test: record
            .worktree
            .as_ref()
            .filter(|_| record.kind.is_ai())
            .map(|worktree| TestTarget { repo: worktree.repo.clone(), dir: worktree.path.clone() }),
    })
}

pub fn nested_session(saved: &SavedNested, homes: &Homes, discover: impl FnOnce() -> Option<String>) -> Option<String> {
    let kind = saved.agent.kind;
    let known = saved.agent.conversation_id.clone().filter(|id| is_safe_session_id(id));
    match kind {
        AgentKind::Claude | AgentKind::Qwen | AgentKind::Grok | AgentKind::Pi => {
            known.filter(|id| chosen_session_exists(kind, homes, id))
        }
        AgentKind::Codex
        | AgentKind::Kilo
        | AgentKind::Opencode
        | AgentKind::Antigravity
        | AgentKind::Kimi
        | AgentKind::Cursor => known.or_else(discover).filter(|id| is_safe_session_id(id)),
        AgentKind::Kiro | AgentKind::Terminal => None,
    }
}

pub fn has_task_in_args(spec: &LaunchSpec) -> bool {
    spec.initial_input.is_none()
        && matches!(spec.kind, AgentKind::Kilo | AgentKind::Opencode)
        && spec.args.iter().any(|arg| arg == PROMPT_OPTION)
}

static STAGED: OnceLock<Mutex<Option<(PathBuf, PathBuf)>>> = OnceLock::new();

pub fn holder_executable(home: &Home, source: &Path) -> io::Result<PathBuf> {
    let cache = STAGED.get_or_init(|| Mutex::new(None));
    let mut guard = crate::util::lock(cache);
    if let Some((cached_source, target)) = guard.as_ref()
        && cached_source == source
        && staged_entry(target).parent() == Some(home.bin_dir().as_path())
        && target.exists()
    {
        return Ok(target.clone());
    }
    let data = fs::read(source)?;
    let name = format!("{HOLDER_PREFIX}{}-{:016x}", env!("CARGO_PKG_VERSION"), fnv1a64(&data));
    let target = match update::app_bundle(source) {
        Some(bundle) => {
            let staged = home.bin_dir().join(format!("{name}.{}", update::BUNDLE_EXTENSION));
            stage(&staged, |tmp| copy_bundle(bundle, tmp))?;
            staged.join(source.strip_prefix(bundle).map_err(io::Error::other)?)
        }
        None => {
            let staged = home.bin_dir().join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            stage(&staged, |tmp| write_executable(tmp, &data))?;
            staged
        }
    };
    *guard = Some((source.to_path_buf(), target.clone()));
    Ok(target)
}

fn staged_entry(exe: &Path) -> &Path {
    update::app_bundle(exe).unwrap_or(exe)
}

fn stage(target: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    if target.exists() {
        return Ok(());
    }
    let tmp = target.with_file_name(format!(".staging-{}-{}", std::process::id(), crate::util::now_ms()));
    if let Err(err) = write(&tmp).and_then(|()| fs::rename(&tmp, target)) {
        remove_staged(&tmp);
        if !target.exists() {
            return Err(err);
        }
    }
    Ok(())
}

fn write_executable(path: &Path, data: &[u8]) -> io::Result<()> {
    fs::write(path, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn copy_bundle(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_bundle(&source, &target)?;
        } else if kind.is_symlink() {
            copy_symlink(&source, &target)?;
        } else {
            fs::write(&target, fs::read(&source)?)?;
            fs::set_permissions(&target, entry.metadata()?.permissions())?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, format!("{} is a link inside an app bundle", from.display())))
}

fn remove_staged(path: &Path) {
    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}

fn holder_binaries_in_use(home: &Home) -> HashSet<String> {
    let bridge = crate::pwa::bridge::read_info(home).and_then(|info| info.exe);
    let Ok(entries) = fs::read_dir(home.agents_dir()) else { return HashSet::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().and_then(|name| name.parse::<AgentId>().ok()))
        .filter_map(|id| fsutil::read_json_opt::<RuntimeInfo>(&home.runtime_file(id)).ok().flatten())
        .filter_map(|runtime| runtime.exe)
        .chain(bridge)
        .filter_map(|exe| staged_entry(&exe).file_name().map(|name| normalize_for_compare(Path::new(name))))
        .collect()
}

pub fn prune_holder_binaries(home: &Home, keep: &Path) {
    let Ok(entries) = fs::read_dir(home.bin_dir()) else { return };
    let keep = staged_entry(keep);
    let in_use = holder_binaries_in_use(home);
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let staged = name.starts_with(HOLDER_PREFIX) || name.starts_with(LEGACY_HOLDER_PREFIX);
        if (staged || name.starts_with(".staging-"))
            && path != keep
            && !in_use.contains(&normalize_for_compare(Path::new(&name)))
        {
            remove_staged(&path);
        }
    }
}

pub fn spawn_holder(home: &Home, id: AgentId, exe: &Path) -> io::Result<()> {
    #[cfg(windows)]
    match crate::holder::host::spawn_holder(home, exe, id) {
        Ok(_) => return Ok(()),
        Err(err) => {
            crate::holder::diag(home, id, &format!("starting under the agents host failed, starting alone: {err}"))
        }
    }
    let mut cmd = Command::new(exe);
    cmd.arg(HOLDER_COMMAND)
        .arg(id.to_string())
        .env(HOME_ENV, home.root())
        .current_dir(home.root())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = spawn_detached(&mut cmd)?;
    std::thread::Builder::new().name("orkai-holder-reaper".into()).spawn(move || {
        let _ = child.wait();
    })?;
    Ok(())
}

#[cfg(windows)]
fn disable_std_handle_inheritance() {
    use std::ffi::c_void;
    const STD_HANDLES: [u32; 3] = [-10i32 as u32, -11i32 as u32, -12i32 as u32];
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(std_handle: u32) -> *mut c_void;
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for id in STD_HANDLES {
            unsafe {
                let handle = GetStdHandle(id);
                if !handle.is_null() && handle as isize != -1 {
                    SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    });
}

#[cfg(windows)]
pub fn spawn_detached(cmd: &mut Command) -> io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    disable_std_handle_inheritance();
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    match cmd.spawn() {
        Ok(child) => Ok(child),
        Err(_) => {
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            cmd.spawn()
        }
    }
}

#[cfg(unix)]
pub fn spawn_detached(cmd: &mut Command) -> io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

pub fn wait_for_runtime(store: &Store, id: AgentId, timeout: Duration) -> io::Result<RuntimeInfo> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(runtime) = store.read_runtime(id).ok().flatten() {
            return Ok(runtime);
        }
        if let Some(exit) = store.read_exit(id).ok().flatten() {
            return Err(io::Error::other(exit.describe()));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "agent did not start in time"));
        }
        std::thread::sleep(RUNTIME_POLL);
    }
}

pub fn process_is_holder(pid: u32) -> bool {
    let output = if cfg!(windows) {
        without_console(&mut Command::new("tasklist"))
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    } else {
        without_console(&mut Command::new("ps"))
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    };
    output
        .map(|o| {
            let text = String::from_utf8_lossy(&o.stdout).to_ascii_lowercase();
            text.contains(HOLDER_PREFIX) || text.contains(LEGACY_HOLDER_PREFIX)
        })
        .unwrap_or(false)
}

pub fn kill_process_tree(pid: u32) {
    if cfg!(windows) {
        let _ = without_console(&mut Command::new("taskkill"))
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    } else {
        #[cfg(unix)]
        if let Ok(pid) = libc::pid_t::try_from(pid) {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(unix)]
fn lead_own_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn lead_own_group(_command: &mut Command) {}

#[cfg(unix)]
pub fn kill_process_group(pid: u32) {
    if let Ok(pid) = libc::pid_t::try_from(pid)
        && pid > 0
    {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

#[cfg(windows)]
pub fn kill_process_group(pid: u32) {
    kill_process_tree(pid);
}

#[derive(Clone)]
pub struct Launcher {
    store: Store,
    config: Config,
    source: PathBuf,
    exe: PathBuf,
}

impl Launcher {
    pub fn new(store: Store, config: Config, source_exe: &Path) -> io::Result<Self> {
        let exe = holder_executable(store.home(), source_exe)?;
        Ok(Self { store, config, source: source_exe.to_path_buf(), exe })
    }

    pub fn reconfigured(&self, config: Config) -> io::Result<Self> {
        Self::new(self.store.clone(), config, &self.source)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn holder_exe(&self) -> &Path {
        &self.exe
    }

    pub fn create(
        &self,
        draft: NewAgent,
        size: TermSize,
        isolate: bool,
        bypass: bool,
        remote_control: bool,
        choice: ModelChoice,
    ) -> io::Result<AgentRecord> {
        let mut record = self.store.create_agent(draft)?;
        record.bypass = bypass;
        record.remote_control = remote_control;
        record.model = choice.model;
        record.effort = choice.effort;
        record.profile = choice.profile;
        record.access = choice.access;
        self.launch_new(record, size, isolate)
    }

    pub fn create_with_parent(
        &self,
        draft: NewAgent,
        size: TermSize,
        isolate: bool,
        bypass: bool,
        remote_control: bool,
        parent: Option<AgentId>,
    ) -> io::Result<AgentRecord> {
        let mut record = self.store.create_agent(draft)?;
        record.bypass = bypass;
        record.remote_control = remote_control;
        record.parent = parent;
        self.launch_new(record, size, isolate)
    }

    pub fn create_continuing(
        &self,
        draft: NewAgent,
        size: TermSize,
        bypass: bool,
        remote_control: bool,
        from: &AgentRecord,
    ) -> io::Result<AgentRecord> {
        let mut record = self.store.create_agent(draft)?;
        record.bypass = bypass;
        record.remote_control = remote_control;
        record.continued_from = Some(from.id);
        record.worktree = from.worktree.clone();
        record.race = from.race;
        self.launch_new(record, size, false)
    }

    pub fn create_in_race(
        &self,
        draft: NewAgent,
        size: TermSize,
        bypass: bool,
        remote_control: bool,
        race: u64,
        choice: ModelChoice,
    ) -> io::Result<AgentRecord> {
        let mut record = self.store.create_agent(draft)?;
        record.bypass = bypass;
        record.remote_control = remote_control;
        record.race = Some(race);
        record.model = choice.model;
        record.effort = choice.effort;
        record.profile = choice.profile;
        self.launch_new(record, size, true)
    }

    fn launch_new(&self, mut record: AgentRecord, size: TermSize, isolate: bool) -> io::Result<AgentRecord> {
        if !isolate {
            record.project =
                self.store.list_agents().ok().and_then(|records| worktree::project_of(&record.cwd, &records));
        }
        let started =
            self.isolate(&mut record, isolate).and_then(|()| self.start(&mut record, LaunchMode::Fresh, size));
        if let Err(err) = started {
            if let Some(worktree) = record.worktree.as_ref().filter(|_| isolate) {
                let _ = worktree::discard(self.store.home(), worktree);
            }
            let _ = self.store.remove_agent(record.id);
            return Err(err);
        }
        Ok(record)
    }

    fn isolate(&self, record: &mut AgentRecord, isolate: bool) -> io::Result<()> {
        if !isolate {
            return Ok(());
        }
        let (worktree, cwd) = worktree::create(self.store.home(), record.id, &record.name, &record.cwd)?;
        record.cwd = cwd;
        record.worktree = Some(worktree);
        self.store.save_agent(record)
    }

    pub fn start(&self, record: &mut AgentRecord, mode: LaunchMode, size: TermSize) -> io::Result<()> {
        if mode == LaunchMode::Resume {
            self.stop_stale_holder(record.id);
            if record.conversation_id.is_none() {
                record.conversation_id =
                    self.discover_session(record.kind, &record.cwd, record.created_at_ms, record.id)?;
            }
        }
        let homes = Homes::detect();
        let nested = match (mode, record.kind) {
            (LaunchMode::Resume, AgentKind::Terminal) => self.nested_resume(record, &homes),
            _ => None,
        };
        let exe = holder_executable(self.store.home(), &self.source).unwrap_or_else(|_| self.exe.clone());
        let home = self.store.home();
        let wanted = record.access.as_ref().map(|access| access.connectors.as_slice()).unwrap_or_default();
        let connectors = deliver::prepare(home, record.kind, record.id, wanted);
        let mut notes: Vec<String> = connectors.notes.iter().map(|note| format!("connectors: {note}")).collect();
        let setup = HookSetup {
            exe: exe.clone(),
            claude_settings: home.claude_settings_file(record.id),
            qwen_settings: home.qwen_settings_file(record.id),
            plugin: home.plugin_file(record.id),
            codex_home: codex_home(),
            connectors,
            dropped: Cell::new(false),
        };
        let mut spec = build_spec(&self.config, record, mode, size, &homes, Some(&setup))?;
        if setup.dropped.get() {
            notes.push(CMD_DROPPED_EXTRAS.to_string());
        }
        for note in &notes {
            holder::diag(home, record.id, note);
        }
        if let Some(access) = record.access.as_mut() {
            access.notes = notes;
        }
        if let Some((input, cwd)) = nested {
            spec.initial_input = Some(input);
            spec.cwd = cwd;
        }
        record.launches = record.launches.saturating_add(1);
        self.store.save_agent(record)?;
        self.store.clear_runtime_markers(record.id)?;
        self.store.write_launch(record.id, &spec)?;
        spawn_holder(self.store.home(), record.id, &exe)
    }

    fn nested_resume(&self, record: &AgentRecord, homes: &Homes) -> Option<(String, PathBuf)> {
        let mut saved = self.store.read_nested(record.id).ok().flatten()?;
        let kind = saved.agent.kind;
        let cwd = saved.agent.cwd.clone().filter(|dir| dir.is_dir()).unwrap_or_else(|| record.cwd.clone());
        let since = saved.agent.since_ms.saturating_sub(NESTED_DETECT_LAG_MS);
        let session = nested_session(&saved, homes, || self.discover_session(kind, &cwd, since, record.id).ok()?);
        if session.is_some() && session != saved.agent.conversation_id {
            saved.agent.conversation_id = session.clone();
            let _ = self.store.write_nested(record.id, &saved);
        }
        let (shell, _) = default_shell(&self.config);
        nested_resume::command(&saved, session.as_deref(), &shell).map(|input| (input, cwd))
    }

    fn claimed_sessions(&self, kind: AgentKind, own: AgentId) -> io::Result<Vec<String>> {
        let others: Vec<AgentRecord> = self.store.list_agents()?.into_iter().filter(|r| r.id != own).collect();
        let nested = others
            .iter()
            .filter(|r| r.kind == AgentKind::Terminal)
            .filter_map(|r| self.store.read_nested(r.id).ok().flatten())
            .filter(|saved| saved.agent.kind == kind)
            .filter_map(|saved| saved.agent.conversation_id)
            .collect::<Vec<String>>();
        Ok(others.into_iter().filter(|r| r.kind == kind).filter_map(|r| r.conversation_id).chain(nested).collect())
    }

    fn discover_session(&self, kind: AgentKind, cwd: &Path, since: u64, own: AgentId) -> io::Result<Option<String>> {
        let discovers = matches!(
            kind,
            AgentKind::Codex
                | AgentKind::Kilo
                | AgentKind::Opencode
                | AgentKind::Antigravity
                | AgentKind::Kimi
                | AgentKind::Cursor
        );
        if !discovers {
            return Ok(None);
        }
        let claimed = self.claimed_sessions(kind, own)?;
        Ok(match kind {
            AgentKind::Codex => codex_home().and_then(|home| find_codex_session(&home, cwd, since, &claimed)),
            AgentKind::Kimi => kimi_home().and_then(|home| find_kimi_session(&home, cwd, since, &claimed)),
            AgentKind::Cursor => cursor_home().and_then(|home| find_cursor_chat(&home, cwd, since, &claimed)),
            AgentKind::Antigravity => {
                antigravity_home().and_then(|home| find_antigravity_conversation(&home, cwd, &claimed))
            }
            AgentKind::Kilo | AgentKind::Opencode => {
                let (program, _) = agent_command(&self.config, kind);
                listed_sessions(kind, &program, cwd)
                    .and_then(|listing| pick_listed_session(&listing, cwd, since, &claimed))
            }
            _ => None,
        })
    }

    fn stop_stale_holder(&self, id: AgentId) {
        if let Ok(Some(runtime)) = self.store.read_runtime(id)
            && runtime.holder_pid != std::process::id()
            && process_is_holder(runtime.holder_pid)
        {
            kill_process_tree(runtime.holder_pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::now_ms;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orkai-launch-{tag}-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn record(kind: AgentKind, cwd: PathBuf, task: &str) -> AgentRecord {
        AgentRecord {
            id: 5,
            session: "default".into(),
            name: "agent".into(),
            kind,
            cwd,
            task: task.into(),
            created_at_ms: now_ms(),
            conversation_id: None,
            launches: 0,
            worktree: None,
            bypass: false,
            remote_control: false,
            project: None,
            parent: None,
            race: None,
            model: None,
            effort: None,
            continued_from: None,
            continued_in: None,
            pr: None,
            tokens: Default::default(),
            profile: None,
            access: None,
        }
    }

    fn config_with(program: &Path) -> Config {
        Config {
            shell: Some(program.to_string_lossy().into_owned()),
            claude_command: program.to_string_lossy().into_owned(),
            codex_command: program.to_string_lossy().into_owned(),
            ..Config::default()
        }
    }

    fn fake_program(dir: &Path) -> PathBuf {
        let path = dir.join(if cfg!(windows) { "fake.exe" } else { "fake" });
        fs::write(&path, b"").unwrap();
        path
    }

    #[test]
    fn fresh_claude_gets_new_session_id_and_task_as_input() {
        let dir = temp_dir("claude-fresh");
        let program = fake_program(&dir);
        let mut r = record(AgentKind::Claude, dir.clone(), "  fix the build ");
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(30, 100),
            &Homes::default(),
            None,
        )
        .unwrap();
        let id = r.conversation_id.clone().unwrap();
        assert!(is_uuid(&id));
        assert_eq!(spec.args, vec!["--session-id".to_string(), id]);
        assert_eq!(spec.initial_input.as_deref(), Some("fix the build"));
        assert_eq!((spec.rows, spec.cols), (30, 100));
        assert!(spec.env.iter().any(|(k, v)| k == "ORKAI_AGENT_ID" && v == "5"));
        assert!(spec.env_remove.contains(&"CLAUDECODE".to_string()));
        assert!(spec.env_remove.contains(&"CLAUDE_CODE_CHILD_SESSION".to_string()));
        assert!(spec.env_remove.contains(&"CLAUDE_CODE_SESSION_ID".to_string()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn claude_resume_uses_existing_transcript() {
        let dir = temp_dir("claude-resume");
        let program = fake_program(&dir);
        let claude_dir = dir.join("claude-home");
        let id = "123e4567-e89b-42d3-a456-426614174000";
        fs::create_dir_all(claude_dir.join("projects").join("C--work")).unwrap();
        fs::write(claude_dir.join("projects").join("C--work").join(format!("{id}.jsonl")), b"{}").unwrap();
        let mut r = record(AgentKind::Claude, dir.clone(), "task");
        r.conversation_id = Some(id.into());
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Resume,
            TermSize::new(24, 80),
            &Homes { claude: Some(claude_dir.clone()), ..Homes::default() },
            None,
        )
        .unwrap();
        assert_eq!(spec.args, vec!["--resume".to_string(), id.to_string()]);
        assert_eq!(spec.initial_input, None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn claude_resume_without_transcript_restarts_with_same_id() {
        let dir = temp_dir("claude-no-transcript");
        let program = fake_program(&dir);
        let id = "123e4567-e89b-42d3-a456-426614174000";
        let mut r = record(AgentKind::Claude, dir.clone(), "task");
        r.conversation_id = Some(id.into());
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Resume,
            TermSize::new(24, 80),
            &Homes { claude: Some(dir.clone()), ..Homes::default() },
            None,
        )
        .unwrap();
        assert_eq!(spec.args, vec!["--session-id".to_string(), id.to_string()]);
        assert_eq!(spec.initial_input.as_deref(), Some("task"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn claude_keeps_configured_args_and_enables_remote_control_only_when_chosen() {
        let dir = temp_dir("claude-remote-control");
        let program = fake_program(&dir);
        let config = Config { claude_args: vec!["--model".into(), "opus".into()], ..config_with(&program) };
        let id = "123e4567-e89b-42d3-a456-426614174000";
        let mut r = record(AgentKind::Claude, dir.clone(), "task");
        r.conversation_id = Some(id.into());
        let plain =
            build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), None).unwrap();
        assert_eq!(plain.args, vec!["--model", "opus", "--session-id", id]);
        r.remote_control = true;
        let chosen =
            build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), None).unwrap();
        assert_eq!(chosen.args, vec!["--model", "opus", "--remote-control", "--session-id", id]);
        let claude_dir = dir.join("claude-home");
        fs::create_dir_all(claude_dir.join("projects").join("C--work")).unwrap();
        fs::write(claude_dir.join("projects").join("C--work").join(format!("{id}.jsonl")), b"{}").unwrap();
        let homes = Homes { claude: Some(claude_dir), ..Homes::default() };
        let resumed = build_spec(&config, &mut r, LaunchMode::Resume, TermSize::new(24, 80), &homes, None).unwrap();
        assert_eq!(resumed.args, vec!["--model", "opus", "--remote-control", "--resume", id], "kept when resumed");
        let mut codex = record(AgentKind::Codex, dir.clone(), "task");
        codex.remote_control = true;
        let codex = build_spec(
            &config_with(&program),
            &mut codex,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            None,
        )
        .unwrap();
        assert!(!codex.args.contains(&"--remote-control".to_string()), "only Claude Code has remote control");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn codex_resume_uses_known_conversation() {
        let dir = temp_dir("codex");
        let program = fake_program(&dir);
        let mut r = record(AgentKind::Codex, dir.clone(), "task");
        r.conversation_id = Some("abc-123".into());
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Resume,
            TermSize::new(24, 80),
            &Homes::default(),
            None,
        )
        .unwrap();
        assert_eq!(spec.args, vec!["resume".to_string(), "abc-123".to_string()]);
        assert_eq!(spec.initial_input, None);
        let fresh = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            None,
        )
        .unwrap();
        assert!(fresh.args.is_empty());
        assert_eq!(fresh.initial_input.as_deref(), Some("task"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn terminal_reruns_its_command() {
        let dir = temp_dir("terminal");
        let program = fake_program(&dir);
        let mut r = record(AgentKind::Terminal, dir.clone(), "npm run dev");
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Resume,
            TermSize::new(24, 80),
            &Homes::default(),
            None,
        )
        .unwrap();
        assert_eq!(spec.program, program);
        assert_eq!(spec.initial_input.as_deref(), Some("npm run dev"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_directory_is_rejected() {
        let dir = temp_dir("missing");
        let program = fake_program(&dir);
        let mut r = record(AgentKind::Terminal, dir.join("does-not-exist"), "");
        let err = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            None,
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_program_reports_not_found() {
        let err = resolve_program("orkai-definitely-missing-program").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(windows)]
    #[test]
    fn batch_files_are_wrapped_and_validated() {
        let (program, args) =
            wrap_for_platform(PathBuf::from(r"C:\npm\claude.cmd"), vec!["--session-id".into(), "x".into()]).unwrap();
        assert!(program.to_string_lossy().to_ascii_lowercase().ends_with("cmd.exe"));
        assert_eq!(args, vec!["/d", "/c", r"C:\npm\claude.cmd", "--session-id", "x"]);
        assert!(wrap_for_platform(PathBuf::from(r"C:\npm\claude.cmd"), vec!["a&calc".into()]).is_err());
        let (exe, exe_args) = wrap_for_platform(PathBuf::from(r"C:\bin\claude.exe"), vec!["a&b".into()]).unwrap();
        assert_eq!(exe, PathBuf::from(r"C:\bin\claude.exe"));
        assert_eq!(exe_args, vec!["a&b"]);
    }

    #[test]
    fn finds_codex_session_by_cwd_and_time() {
        let dir = temp_dir("codex-home");
        let since = now_ms();
        let (y, m, d) = civil_date_from_ms(since);
        let day = dir.join("sessions").join(format!("{y:04}")).join(format!("{m:02}")).join(format!("{d:02}"));
        fs::create_dir_all(&day).unwrap();
        let project = dir.join("project");
        let other = dir.join("other");
        let meta = |id: &str, cwd: &Path| {
            format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":{}}}}}\n",
                serde_json::to_string(&cwd.to_string_lossy()).unwrap()
            )
        };
        fs::write(day.join("rollout-a-1.jsonl"), meta("other-session", &other)).unwrap();
        fs::write(day.join("rollout-b-2.jsonl"), meta("claimed-session", &project)).unwrap();
        fs::write(day.join("rollout-c-3.jsonl"), meta("wanted-session", &project)).unwrap();
        let found = find_codex_session(&dir, &project, since, &["claimed-session".to_string()]);
        assert_eq!(found.as_deref(), Some("wanted-session"));
        assert_eq!(find_codex_session(&dir, &dir.join("nowhere"), since, &[]), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn codex_meta_supports_flat_format() {
        assert_eq!(
            codex_meta(r#"{"id":"abc","cwd":"/x","timestamp":"t"}"#),
            Some(("abc".to_string(), "/x".to_string()))
        );
        assert_eq!(codex_meta("not json"), None);
    }

    #[test]
    fn codex_subagent_threads_are_never_taken_for_the_main_session() {
        let main = r#"{"type":"session_meta","payload":{"id":"main-1","cwd":"/x","source":"cli"}}"#;
        assert_eq!(codex_meta(main), Some(("main-1".to_string(), "/x".to_string())));
        let spawned = r#"{"type":"session_meta","payload":{"id":"child-1","cwd":"/x","source":{"subagent":{"thread_spawn":{"parent_thread_id":"main-1"}}}}}"#;
        assert_eq!(codex_meta(spawned), None);
    }

    #[test]
    fn session_ids_must_be_safe() {
        assert!(is_safe_session_id("0199a-abc_DEF"));
        assert!(!is_safe_session_id("a&b"));
        assert!(!is_safe_session_id(""));
    }

    #[test]
    fn every_home_runs_its_holders_from_its_own_bin_folder() {
        let dir = temp_dir("stage-homes");
        let source = dir.join("source-bin");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&source, b"shared-binary").unwrap();
        let first = Home::at(dir.join("first"));
        let second = Home::at(dir.join("second"));
        first.ensure().unwrap();
        second.ensure().unwrap();
        let staged_first = holder_executable(&first, &source).unwrap();
        let staged_second = holder_executable(&second, &source).unwrap();
        assert!(staged_first.starts_with(first.bin_dir()), "{}", staged_first.display());
        assert!(staged_second.starts_with(second.bin_dir()), "{}", staged_second.display());
        fs::remove_dir_all(first.root()).unwrap();
        assert!(holder_executable(&second, &source).unwrap().exists(), "a removed home takes no other home's holder");
    }

    #[test]
    fn holder_binary_is_staged_once_and_pruned() {
        let dir = temp_dir("stage");
        let home = Home::at(dir.join("home"));
        home.ensure().unwrap();
        let source = dir.join("source-bin");
        fs::write(&source, b"binary-content").unwrap();
        let staged = holder_executable(&home, &source).unwrap();
        assert!(staged.exists());
        assert!(staged.file_name().unwrap().to_string_lossy().starts_with(HOLDER_PREFIX));
        assert_eq!(holder_executable(&home, &source).unwrap(), staged);
        let stale = home.bin_dir().join(format!("{HOLDER_PREFIX}old"));
        fs::write(&stale, b"old").unwrap();
        let running = home.bin_dir().join(format!("{HOLDER_PREFIX}running"));
        fs::write(&running, b"running").unwrap();
        fs::create_dir_all(home.agent_dir(4)).unwrap();
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port: 1,
            token: String::new(),
            started_at_ms: 1,
            protocol: 1,
            version: String::new(),
            exe: Some(PathBuf::from(running.to_string_lossy().replace('\\', "/"))),
        };
        fsutil::write_json_atomic(&home.runtime_file(4), &runtime).unwrap();
        prune_holder_binaries(&home, &staged);
        assert!(!stale.exists());
        assert!(staged.exists());
        assert!(running.exists(), "agents call their holder binary from hooks, so it must stay while they run");
        fs::remove_dir_all(dir).unwrap();
    }

    fn fake_bundle(bundle: &Path, executable: &[u8]) -> PathBuf {
        let exe = bundle.join("Contents/MacOS/octo");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(bundle.join("Contents/_CodeSignature")).unwrap();
        fs::write(&exe, executable).unwrap();
        fs::write(bundle.join("Contents/Info.plist"), b"<plist/>").unwrap();
        fs::write(bundle.join("Contents/_CodeSignature/CodeResources"), b"seal").unwrap();
        exe
    }

    #[test]
    fn a_holder_inside_an_app_bundle_is_staged_with_its_whole_bundle_and_pruned_like_a_binary() {
        let dir = temp_dir("stage-bundle");
        let home = Home::at(dir.join("home"));
        home.ensure().unwrap();
        let source = fake_bundle(&dir.join("Octo.app"), b"signed-binary");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let staged = holder_executable(&home, &source).unwrap();
        let bundle = update::app_bundle(&staged).expect("the holder runs inside a copy of the bundle");
        assert_eq!(bundle.parent(), Some(home.bin_dir().as_path()));
        assert!(
            bundle.file_name().unwrap().to_string_lossy().starts_with(HOLDER_PREFIX),
            "ps finds the holder by its path"
        );
        assert_eq!(fs::read(&staged).unwrap(), b"signed-binary");
        assert_eq!(
            fs::read(bundle.join("Contents/Info.plist")).unwrap(),
            b"<plist/>",
            "macOS kills a signed executable copied away from the Info.plist its signature seals"
        );
        assert_eq!(fs::read(bundle.join("Contents/_CodeSignature/CodeResources")).unwrap(), b"seal");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&staged).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(holder_executable(&home, &source).unwrap(), staged);
        let stale = home.bin_dir().join(format!("{HOLDER_PREFIX}old.app"));
        fake_bundle(&stale, b"old");
        let running = fake_bundle(&home.bin_dir().join(format!("{HOLDER_PREFIX}running.app")), b"running");
        fs::create_dir_all(home.agent_dir(7)).unwrap();
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port: 1,
            token: String::new(),
            started_at_ms: 1,
            protocol: 1,
            version: String::new(),
            exe: Some(running.clone()),
        };
        fsutil::write_json_atomic(&home.runtime_file(7), &runtime).unwrap();
        prune_holder_binaries(&home, &staged);
        assert!(!stale.exists());
        assert!(staged.exists());
        assert!(running.exists(), "a running agent keeps the bundle its hooks call");
        fs::remove_dir_all(dir).unwrap();
    }

    fn versioned_claude(dir: &Path, version: &str) -> PathBuf {
        let stem: String = version.chars().filter(char::is_ascii_alphanumeric).collect();
        if cfg!(windows) {
            let script = dir.join(format!("claude{stem}.cmd"));
            fs::write(&script, format!("@echo {version}\r\n")).unwrap();
            script
        } else {
            let script = dir.join(format!("claude{stem}"));
            fs::write(&script, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            }
            script
        }
    }

    fn setup(dir: &Path) -> HookSetup {
        HookSetup {
            exe: dir.join("bin").join("orkai-holder"),
            claude_settings: dir.join("claude-settings.json"),
            qwen_settings: dir.join("qwen-settings.json"),
            plugin: dir.join("orkai-plugin.js"),
            codex_home: Some(dir.join("codex-home")),
            connectors: Delivery::default(),
            dropped: Cell::new(false),
        }
    }

    fn claude_config(program: &Path, args: &[&str]) -> Config {
        Config {
            claude_command: program.to_string_lossy().into_owned(),
            claude_args: args.iter().map(|a| a.to_string()).collect(),
            ..Config::default()
        }
    }

    #[test]
    fn claude_gets_async_hooks_through_a_settings_file_when_its_version_supports_them() {
        let dir = temp_dir("claude-hooks");
        let program = versioned_claude(&dir, "2.1.302 (Claude Code)");
        let hooks = setup(&dir);
        let mut r = record(AgentKind::Claude, dir.clone(), "task");
        let spec = build_spec(
            &claude_config(&program, &[]),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        let settings_arg = hooks.claude_settings.to_string_lossy().into_owned();
        let tail: Vec<&str> = spec.args.iter().rev().take(2).rev().map(String::as_str).collect();
        assert_eq!(tail, vec!["--settings", settings_arg.as_str()]);
        assert!(!spec.args.contains(&"--remote-control".to_string()), "remote control is the user's choice");
        let written: serde_json::Value = fsutil::read_json(&hooks.claude_settings).unwrap();
        let command = written["hooks"]["Stop"][0]["hooks"][0]["command"].as_str().unwrap().to_string();
        assert_eq!(command, hooks::claude_hook_command(&hooks.exe, r.id));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_claude_versions_and_user_settings_keep_launching_without_hooks() {
        let dir = temp_dir("claude-no-hooks");
        let hooks = setup(&dir);
        let old = versioned_claude(&dir, "2.1.77 (Claude Code)");
        let mut r = record(AgentKind::Claude, dir.clone(), "task");
        let spec = build_spec(
            &claude_config(&old, &[]),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        assert!(!spec.args.contains(&"--settings".to_string()));
        assert!(!hooks.claude_settings.exists());

        let current = versioned_claude(&dir, "2.1.302 (Claude Code)");
        let own = claude_config(&current, &["--settings", "mine.json"]);
        let spec = build_spec(&own, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(&hooks))
            .unwrap();
        assert_eq!(spec.args.iter().filter(|a| *a == "--settings").count(), 1);
        assert!(spec.args.contains(&"mine.json".to_string()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn codex_reports_finished_turns_through_notify_unless_one_is_configured() {
        let dir = temp_dir("codex-notify");
        let program = fake_program(&dir);
        let hooks = setup(&dir);
        let notify = hooks::codex_notify_override(&hooks.exe, 5);
        let mut r = record(AgentKind::Codex, dir.clone(), "task");
        let fresh = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        assert_eq!(fresh.args, vec!["-c".to_string(), notify.clone()]);
        r.conversation_id = Some("abc-123".into());
        let resumed = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Resume,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        assert_eq!(resumed.args, vec!["-c".to_string(), notify, "resume".into(), "abc-123".into()]);

        let own_args = Config { codex_args: vec!["-c".into(), "notify=[\"say\"]".into()], ..config_with(&program) };
        let spec =
            build_spec(&own_args, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(&hooks))
                .unwrap();
        assert_eq!(spec.args, vec!["-c", "notify=[\"say\"]"]);

        fs::create_dir_all(dir.join("codex-home")).unwrap();
        fs::write(dir.join("codex-home").join("config.toml"), "notify = [\"notify-send\", \"Codex\"]\n").unwrap();
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        assert!(spec.args.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn terminals_never_get_hooks() {
        let dir = temp_dir("terminal-hooks");
        let program = fake_program(&dir);
        let hooks = setup(&dir);
        let mut r = record(AgentKind::Terminal, dir.clone(), "npm run dev");
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        assert!(spec.args.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn batch_programs_launch_without_hooks_when_the_hook_arguments_are_unsafe_for_cmd() {
        let dir = temp_dir("batch-hooks");
        let program = dir.join("codex.cmd");
        fs::write(&program, b"@echo off\r\n").unwrap();
        let hooks = HookSetup { exe: PathBuf::from(r"C:\Users\me (work)\orkai-holder.exe"), ..setup(&dir) };
        let mut r = record(AgentKind::Codex, dir.clone(), "task");
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&hooks),
        )
        .unwrap();
        assert!(spec.program.to_string_lossy().to_ascii_lowercase().ends_with("cmd.exe"));
        assert!(!spec.args.iter().any(|a| a.starts_with("notify=")));
        assert!(hooks.dropped.get(), "what was left out is reported, not silent");
        let safe = setup(&dir);
        let spec = build_spec(
            &config_with(&program),
            &mut r,
            LaunchMode::Fresh,
            TermSize::new(24, 80),
            &Homes::default(),
            Some(&safe),
        )
        .unwrap();
        assert!(spec.args.iter().any(|a| a.starts_with("notify=")));
        assert!(!safe.dropped.get());
        fs::remove_dir_all(dir).unwrap();
    }

    fn launched(kind: AgentKind, args: &[&str]) -> Option<String> {
        let spec = LaunchSpec {
            kind,
            program: PathBuf::from("agent"),
            args: args.iter().map(ToString::to_string).collect(),
            cwd: PathBuf::from("."),
            env: Vec::new(),
            env_remove: Vec::new(),
            initial_input: None,
            rows: 24,
            cols: 80,
            test: None,
        };
        launch_model(&spec)
    }

    #[test]
    fn the_launch_model_is_only_what_the_arguments_state() {
        assert_eq!(launched(AgentKind::Claude, &["--model", "opus", "--session-id", "x"]).as_deref(), Some("opus"));
        assert_eq!(launched(AgentKind::Claude, &["--model=sonnet[1m]"]).as_deref(), Some("sonnet[1m]"));
        assert_eq!(launched(AgentKind::Claude, &["--model", "opus", "--model", "haiku"]).as_deref(), Some("haiku"));
        assert_eq!(launched(AgentKind::Codex, &["-m", "gpt-5"]).as_deref(), Some("gpt-5"));
        assert_eq!(
            launched(AgentKind::Opencode, &["-m", "opencode/big-pickle"]).as_deref(),
            Some("opencode/big-pickle")
        );
        assert_eq!(launched(AgentKind::Kilo, &["--model", "x/y"]).as_deref(), Some("x/y"));
        assert_eq!(launched(AgentKind::Qwen, &["-m", "qwen3-coder"]).as_deref(), Some("qwen3-coder"));

        assert_eq!(launched(AgentKind::Claude, &[]), None);
        assert_eq!(launched(AgentKind::Claude, &["--session-id", "x"]), None);
        assert_eq!(
            launched(AgentKind::Claude, &["-m", "not-claude-syntax"]),
            None,
            "-m is only read where it means model"
        );
        assert_eq!(launched(AgentKind::Claude, &["--model"]), None);
        assert_eq!(launched(AgentKind::Claude, &["--model", "--session-id", "x"]), None);
        assert_eq!(launched(AgentKind::Claude, &["--model="]), None);
        assert_eq!(launched(AgentKind::Codex, &["-c", "model=gpt-5"]), None);
        assert_eq!(launched(AgentKind::Terminal, &["--model", "opus"]), None);
        assert_eq!(launched(AgentKind::Opencode, &["--prompt", "use --model opus"]), None);
    }

    fn every_agent(program: &Path) -> Config {
        let command = program.to_string_lossy().into_owned();
        Config {
            kilo_command: command.clone(),
            opencode_command: command.clone(),
            agy_command: command.clone(),
            grok_command: command.clone(),
            qwen_command: command.clone(),
            kimi_command: command.clone(),
            pi_command: command.clone(),
            cursor_command: command.clone(),
            kiro_command: command,
            ..config_with(program)
        }
    }

    fn spec_for(config: &Config, r: &mut AgentRecord, mode: LaunchMode, homes: &Homes) -> LaunchSpec {
        build_spec(config, r, mode, TermSize::new(24, 80), homes, None).unwrap()
    }

    #[test]
    fn grok_and_qwen_start_on_a_chosen_session_and_resume_it_once_it_exists() {
        let dir = temp_dir("chosen-sessions");
        let config = every_agent(&fake_program(&dir));
        let grok_home = dir.join("grok-home");
        let qwen_runtime = dir.join("qwen-runtime");
        let homes = Homes { grok: Some(grok_home.clone()), qwen: Some(qwen_runtime.clone()), ..Homes::default() };

        let mut grok = record(AgentKind::Grok, dir.clone(), " fix the login ");
        let fresh = spec_for(&config, &mut grok, LaunchMode::Fresh, &homes);
        let id = grok.conversation_id.clone().unwrap();
        assert!(is_uuid(&id));
        assert_eq!(fresh.args, vec!["--session-id".to_string(), id.clone()]);
        assert_eq!(fresh.initial_input.as_deref(), Some("fix the login"));
        let not_saved = spec_for(&config, &mut grok, LaunchMode::Resume, &homes);
        assert_eq!(not_saved.args, vec!["--session-id".to_string(), id.clone()], "a session never saved starts again");
        fs::create_dir_all(grok_home.join("sessions").join("C%3A%5Cwork").join(&id)).unwrap();
        let resumed = spec_for(&config, &mut grok, LaunchMode::Resume, &homes);
        assert_eq!(resumed.args, vec![format!("--resume={id}")]);
        assert_eq!(resumed.initial_input, None);

        let mut qwen = record(AgentKind::Qwen, dir.clone(), "write docs");
        let fresh = spec_for(&config, &mut qwen, LaunchMode::Fresh, &homes);
        let id = qwen.conversation_id.clone().unwrap();
        assert_eq!(fresh.args, vec!["--session-id".to_string(), id.clone()]);
        let chats = qwen_runtime.join("projects").join("c--work").join("chats");
        fs::create_dir_all(&chats).unwrap();
        fs::write(chats.join(format!("{id}.jsonl")), b"{}\n").unwrap();
        let resumed = spec_for(&config, &mut qwen, LaunchMode::Resume, &homes);
        assert_eq!(resumed.args, vec!["--resume".to_string(), id]);
        assert_eq!(resumed.initial_input, None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pi_starts_on_a_chosen_session_reopens_it_without_the_task_and_reports_its_status() {
        let dir = temp_dir("pi-session");
        let config = Config { pi_args: vec!["--model".into(), "sonnet".into()], ..every_agent(&fake_program(&dir)) };
        let sessions = dir.join("pi-sessions");
        let homes = Homes { pi: Some(sessions.clone()), ..Homes::default() };

        let mut pi = record(AgentKind::Pi, dir.clone(), " explain the parser ");
        let fresh = spec_for(&config, &mut pi, LaunchMode::Fresh, &homes);
        let id = pi.conversation_id.clone().unwrap();
        assert!(is_uuid(&id));
        assert_eq!(fresh.args, ["--model", "sonnet", "--session-id", &id]);
        assert_eq!(fresh.initial_input.as_deref(), Some("explain the parser"));
        let not_saved = spec_for(&config, &mut pi, LaunchMode::Resume, &homes);
        assert_eq!(
            not_saved.initial_input.as_deref(),
            Some("explain the parser"),
            "a session never saved starts again"
        );

        let folder = sessions.join("--C--work-app--");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("2026-11-01T19-17-14-856Z_{id}.jsonl")), b"{}\n").unwrap();
        assert!(pi_session_exists(&sessions, &id));
        assert!(!pi_session_exists(&sessions, "123e4567-e89b-42d3-a456-426614174000"));
        assert!(!pi_session_exists(&dir.join("nowhere"), &id));
        let resumed = spec_for(&config, &mut pi, LaunchMode::Resume, &homes);
        assert_eq!(resumed.args, ["--model", "sonnet", "--session-id", &id], "the same id reopens the session");
        assert_eq!(resumed.initial_input, None, "the task is not typed again");

        let hooks = setup(&dir);
        let reported =
            build_spec(&config, &mut pi, LaunchMode::Fresh, TermSize::new(24, 80), &homes, Some(&hooks)).unwrap();
        let expected = if env_is_set(PI_STATUS_ENV) { None } else { Some(PI_STATUS_ON) };
        assert_eq!(env_of(&reported, PI_STATUS_ENV), expected, "Pi reports over OSC 7501 unless the user chose");
        assert_eq!(env_of(&resumed, PI_STATUS_ENV), None, "only a real launch sets it up");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cursor_reopens_the_chat_it_made_in_its_folder_and_bypass_forces_its_commands() {
        const MINE: &str = "055a398f-db14-4c5f-abbb-1bf03f8120a7";
        const OTHER: &str = "123e4567-e89b-42d3-a456-426614174000";
        let dir = temp_dir("cursor-chats");
        let (home, cwd, elsewhere) = (dir.join(".cursor"), dir.join("work"), dir.join("other"));
        let chat = |folder: &Path, id: &str| {
            fs::create_dir_all(home.join("chats").join(cursor_workspace_key(folder)).join(id)).unwrap();
        };
        assert_eq!(cursor_workspace_key(Path::new("/work/app")), "7d3bc8c3c79adb12ac244d58560d89da");
        let since = now_ms();
        assert_eq!(find_cursor_chat(&home, &cwd, since, &[]), None, "no chat yet");
        chat(&elsewhere, OTHER);
        assert_eq!(find_cursor_chat(&home, &cwd, since, &[]), None, "the chat of another folder is not it");
        chat(&cwd, MINE);
        chat(&cwd, "not-a-chat");
        assert_eq!(find_cursor_chat(&home, &cwd, since, &[]).as_deref(), Some(MINE));
        assert_eq!(find_cursor_chat(&home, &cwd, since, &[MINE.to_string()]), None, "another agent has it");
        let later = since + 10 * SESSION_CLOCK_SKEW_MS;
        assert_eq!(find_cursor_chat(&home, &cwd, later, &[]), None, "a chat older than the agent is not it");

        let config = Config { cursor_args: vec!["--model".into(), "gpt-5".into()], ..every_agent(&fake_program(&dir)) };
        let mut cursor = record(AgentKind::Cursor, dir.clone(), "task");
        cursor.bypass = true;
        cursor.model = Some("sonnet-4".into());
        let fresh = spec_for(&config, &mut cursor, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args, ["--force", "--model", "sonnet-4"]);
        assert_eq!(fresh.initial_input.as_deref(), Some("task"));
        cursor.conversation_id = Some(MINE.into());
        let resumed = spec_for(&config, &mut cursor, LaunchMode::Resume, &Homes::default());
        assert_eq!(resumed.args, ["--resume", MINE, "--force", "--model", "sonnet-4"]);
        assert_eq!(resumed.initial_input, None, "the task is not typed again");

        let chosen = Config { cursor_args: vec!["--auto-review".into()], ..every_agent(&fake_program(&dir)) };
        cursor.model = None;
        let reviewed = spec_for(&chosen, &mut cursor, LaunchMode::Fresh, &Homes::default());
        assert_eq!(reviewed.args, ["--auto-review"], "the mode the user chose is left alone");
        fs::remove_dir_all(dir).unwrap();
    }

    fn nested(kind: AgentKind, conversation: Option<&str>) -> SavedNested {
        SavedNested {
            agent: crate::model::NestedAgent {
                kind,
                pid: 9,
                conversation_id: conversation.map(str::to_string),
                cwd: None,
                since_ms: 1,
            },
            command: Vec::new(),
        }
    }

    #[test]
    fn an_agent_started_inside_a_terminal_resumes_the_conversation_it_was_on() {
        const SESSION: &str = "2f6d8a51-9c1e-4b55-8c3e-0d6a1f2b3c4d";
        let dir = temp_dir("nested-session");
        let claude_home = dir.join("claude-home");
        let homes = Homes { claude: Some(claude_home.clone()), ..Homes::default() };
        let never = || -> Option<String> { panic!("claude names its own conversation") };

        let claude = nested(AgentKind::Claude, Some(SESSION));
        assert_eq!(nested_session(&claude, &homes, never), None, "nothing was said in it yet");
        let project = claude_home.join("projects").join("C--work");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join(format!("{SESSION}.jsonl")), "{}\n").unwrap();
        assert_eq!(nested_session(&claude, &homes, never).as_deref(), Some(SESSION));
        assert_eq!(nested_session(&nested(AgentKind::Claude, None), &homes, never), None);
        assert_eq!(nested_session(&nested(AgentKind::Claude, Some("a b; rm")), &homes, never), None);

        let found = || Some("thread-new".to_string());
        assert_eq!(nested_session(&nested(AgentKind::Codex, None), &homes, found).as_deref(), Some("thread-new"));
        assert_eq!(
            nested_session(&nested(AgentKind::Codex, Some("thread-kept")), &homes, found).as_deref(),
            Some("thread-kept"),
            "the conversation it was brought back on wins over a search by folder"
        );
        assert_eq!(nested_session(&nested(AgentKind::Kimi, None), &homes, || None), None);
        assert_eq!(nested_session(&nested(AgentKind::Codex, None), &homes, || Some("$(calc)".into())), None);
        assert_eq!(
            nested_session(&nested(AgentKind::Kiro, Some(SESSION)), &homes, found),
            None,
            "Kiro keeps no id Octo can read"
        );
        assert_eq!(nested_session(&nested(AgentKind::Terminal, Some(SESSION)), &homes, found), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn kiro_opens_its_chat_in_v3_and_reopens_the_latest_chat_of_its_folder_when_resumed() {
        let dir = temp_dir("kiro-spec");
        let config =
            Config { kiro_args: vec!["--agent".into(), "reviewer".into()], ..every_agent(&fake_program(&dir)) };
        let mut kiro = record(AgentKind::Kiro, dir.clone(), "task");
        let fresh = spec_for(&config, &mut kiro, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args, ["chat", "--v3", "--agent", "reviewer"]);
        assert_eq!(fresh.initial_input.as_deref(), Some("task"), "the task is typed once Kiro is ready");
        kiro.bypass = true;
        kiro.model = Some("claude-sonnet-4.5".into());
        let bypassed = spec_for(&config, &mut kiro, LaunchMode::Fresh, &Homes::default());
        assert_eq!(
            bypassed.args,
            ["chat", "--v3", "--agent", "reviewer", "--trust-all-tools", "--model", "claude-sonnet-4.5"]
        );
        assert_eq!(launch_model(&bypassed).as_deref(), Some("claude-sonnet-4.5"));
        let resumed = spec_for(&config, &mut kiro, LaunchMode::Resume, &Homes::default());
        assert_eq!(
            resumed.args,
            ["chat", "--v3", "--agent", "reviewer", "--resume", "--trust-all-tools", "--model", "claude-sonnet-4.5"]
        );
        assert_eq!(resumed.initial_input, None, "the task is not typed again");

        let chosen = Config { kiro_args: vec!["--trust-tools=fs_read".into()], ..every_agent(&fake_program(&dir)) };
        let trusted = spec_for(&chosen, &mut kiro, LaunchMode::Fresh, &Homes::default());
        assert_eq!(trusted.args[..3], ["chat", "--v3", "--trust-tools=fs_read"]);
        assert!(!trusted.args.contains(&"--trust-all-tools".to_string()), "the trust the user chose is left alone");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn discovered_sessions_are_resumed_with_each_agent_flag_after_its_own_args() {
        let dir = temp_dir("discovered-sessions");
        let program = fake_program(&dir);
        let config = Config { opencode_args: vec!["--model".into(), "x/y".into()], ..every_agent(&program) };
        let cases = [
            (
                AgentKind::Opencode,
                "ses_f5ded97fdffeDWMNJBgPBTSqRU",
                vec!["--model", "x/y", "--session", "ses_f5ded97fdffeDWMNJBgPBTSqRU"],
            ),
            (AgentKind::Kilo, "ses_f5ded97fdffeDWMNJBgPBTSqRU", vec!["--session", "ses_f5ded97fdffeDWMNJBgPBTSqRU"]),
            (
                AgentKind::Kimi,
                "session_123e4567-e89b-42d3-a456-426614174000",
                vec!["--session", "session_123e4567-e89b-42d3-a456-426614174000"],
            ),
            (
                AgentKind::Antigravity,
                "055a398f-db14-4c5f-abbb-1bf03f8120a7",
                vec!["--conversation=055a398f-db14-4c5f-abbb-1bf03f8120a7"],
            ),
            (
                AgentKind::Cursor,
                "055a398f-db14-4c5f-abbb-1bf03f8120a7",
                vec!["--resume", "055a398f-db14-4c5f-abbb-1bf03f8120a7"],
            ),
        ];
        for (kind, id, expected) in cases {
            let mut r = record(kind, dir.clone(), "task");
            let fresh = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            let prompted = matches!(kind, AgentKind::Opencode | AgentKind::Kilo);
            let typed = if prompted { None } else { Some("task") };
            assert_eq!(fresh.initial_input.as_deref(), typed, "{kind:?}");
            assert_eq!(fresh.args.ends_with(&["--prompt".to_string(), "task".to_string()]), prompted, "{kind:?}");
            assert_eq!(has_task_in_args(&fresh), prompted, "{kind:?}");
            assert_eq!(r.conversation_id, None, "{kind:?} never invents a session id");
            r.conversation_id = Some(id.into());
            let resumed = spec_for(&config, &mut r, LaunchMode::Resume, &Homes::default());
            assert_eq!(resumed.args, expected, "{kind:?}");
            assert_eq!(resumed.initial_input, None, "{kind:?}");
            assert!(!has_task_in_args(&resumed), "{kind:?} resumes a conversation without a new task");
            let restarted = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            assert!(!restarted.args.iter().any(|arg| arg.contains(id)), "{kind:?}");
            r.conversation_id = Some("a&b".into());
            let unsafe_id = spec_for(&config, &mut r, LaunchMode::Resume, &Homes::default());
            assert_eq!(unsafe_id.initial_input.as_deref(), typed, "{kind:?}");
            assert!(!unsafe_id.args.iter().any(|arg| arg.contains("a&b")), "{kind:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    fn env_of<'a>(spec: &'a LaunchSpec, name: &str) -> Option<&'a str> {
        spec.env.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    #[test]
    fn opencode_and_kilo_load_the_orkai_plugin_from_their_config_env() {
        let dir = temp_dir("plugin");
        let config = every_agent(&fake_program(&dir));
        let hooks = setup(&dir);
        for (kind, variable, other) in [
            (AgentKind::Opencode, OPENCODE_CONFIG_CONTENT, KILO_CONFIG_CONTENT),
            (AgentKind::Kilo, KILO_CONFIG_CONTENT, OPENCODE_CONFIG_CONTENT),
        ] {
            let _ = fs::remove_file(&hooks.plugin);
            let mut r = record(kind, dir.clone(), "task");
            let spec =
                build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(&hooks))
                    .unwrap();
            assert_eq!(spec.args, vec!["--prompt", "task"], "{kind:?}");
            assert_eq!(env_of(&spec, other), None);
            if env_is_set(variable) {
                assert_eq!(env_of(&spec, variable), None, "a config the user already passes is left alone");
                continue;
            }
            assert_eq!(env_of(&spec, variable), Some(hooks::plugin_config(&hooks.plugin).as_str()), "{kind:?}");
            let plugin = fs::read_to_string(&hooks.plugin).unwrap();
            assert_eq!(plugin, hooks::opencode_plugin(&hooks.exe, r.id));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connectors_reach_each_agent_in_its_own_format() {
        let dir = temp_dir("connectors");
        let config = every_agent(&fake_program(&dir));
        let file = dir.join("mcp.json").to_string_lossy().into_owned();
        let args: Vec<String> = vec!["--mcp-config".into(), file];
        let servers = serde_json::json!({ "octo-github": { "type": "remote", "url": "https://x.example.com/mcp" } });
        let with_args =
            HookSetup { connectors: Delivery { args: args.clone(), mcp: None, notes: Vec::new() }, ..setup(&dir) };
        let with_servers = HookSetup {
            connectors: Delivery { args: Vec::new(), mcp: Some(servers.clone()), notes: Vec::new() },
            ..setup(&dir)
        };
        let build = |kind: AgentKind, hooks: &HookSetup| {
            let mut r = record(kind, dir.clone(), "task");
            build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(hooks))
                .unwrap()
        };
        let claude = build(AgentKind::Claude, &with_args);
        assert_eq!(&claude.args[claude.args.len() - 2..], args.as_slice());
        let codex = build(AgentKind::Codex, &with_args);
        assert_eq!(&codex.args[..2], args.as_slice());
        for (kind, variable) in [(AgentKind::Opencode, OPENCODE_CONFIG_CONTENT), (AgentKind::Kilo, KILO_CONFIG_CONTENT)]
        {
            if env_is_set(variable) {
                continue;
            }
            let spec = build(kind, &with_servers);
            let content: serde_json::Value = serde_json::from_str(env_of(&spec, variable).unwrap()).unwrap();
            assert_eq!(content["mcp"], servers, "{kind:?}");
            assert_eq!(content["plugin"], serde_json::json!([hooks::file_url(&with_servers.plugin)]), "{kind:?}");
        }
        let pi = build(AgentKind::Pi, &with_servers);
        assert!(pi.env.iter().all(|(name, _)| name != OPENCODE_CONFIG_CONTENT && name != KILO_CONFIG_CONTENT));
        let mut plain = record(AgentKind::Claude, dir.clone(), "task");
        let bare =
            build_spec(&config, &mut plain, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), None).unwrap();
        assert!(!bare.args.contains(&"--mcp-config".to_string()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn antigravity_is_asked_to_report_its_status_over_osc_7501() {
        let dir = temp_dir("agy-status");
        let config = every_agent(&fake_program(&dir));
        let hooks = setup(&dir);
        let mut r = record(AgentKind::Antigravity, dir.clone(), "task");
        let spec =
            build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(&hooks))
                .unwrap();
        let expected = if env_is_set(AGY_STATUS_ENV) { None } else { Some(AGY_STATUS_ON) };
        assert_eq!(env_of(&spec, AGY_STATUS_ENV), expected);
        assert!(spec.args.is_empty());
        let plain = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
        assert_eq!(env_of(&plain, AGY_STATUS_ENV), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn qwen_gets_claude_style_hooks_through_its_system_defaults_file() {
        let dir = temp_dir("qwen-hooks");
        let config = every_agent(&fake_program(&dir));
        let hooks = setup(&dir);
        let mut r = record(AgentKind::Qwen, dir.clone(), "task");
        let spec =
            build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(&hooks))
                .unwrap();
        let taken = env_is_set(hooks::QWEN_SYSTEM_DEFAULTS_ENV) || hooks::qwen_system_defaults().exists();
        match hooks::qwen_hook_command(&hooks.exe, r.id).filter(|_| !taken) {
            Some(command) => {
                let path = hooks.qwen_settings.to_string_lossy().into_owned();
                assert_eq!(env_of(&spec, hooks::QWEN_SYSTEM_DEFAULTS_ENV), Some(path.as_str()));
                let written: serde_json::Value = fsutil::read_json(&hooks.qwen_settings).unwrap();
                assert_eq!(written, hooks::claude_settings(&command));
            }
            None => assert_eq!(env_of(&spec, hooks::QWEN_SYSTEM_DEFAULTS_ENV), None),
        }
        assert!(spec.args.starts_with(&["--session-id".to_string()]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grok_and_kimi_have_no_hooks_to_inject() {
        let dir = temp_dir("no-hooks");
        let config = every_agent(&fake_program(&dir));
        let hooks = setup(&dir);
        for kind in [AgentKind::Grok, AgentKind::Kimi] {
            let mut r = record(kind, dir.clone(), "task");
            let with =
                build_spec(&config, &mut r, LaunchMode::Fresh, TermSize::new(24, 80), &Homes::default(), Some(&hooks))
                    .unwrap();
            let without = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            assert_eq!(with.args, without.args, "{kind:?}");
            assert_eq!(with.env, without.env, "{kind:?}");
        }
        assert!(!hooks.plugin.exists() && !hooks.qwen_settings.exists() && !hooks.claude_settings.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bypass_starts_each_agent_with_its_own_flag_and_keeps_it_when_resumed() {
        let dir = temp_dir("bypass");
        let config = every_agent(&fake_program(&dir));
        let cases = [
            (AgentKind::Claude, Some("--dangerously-skip-permissions")),
            (AgentKind::Codex, Some("--dangerously-bypass-approvals-and-sandbox")),
            (AgentKind::Kilo, Some("--auto")),
            (AgentKind::Opencode, Some("--auto")),
            (AgentKind::Antigravity, Some("--dangerously-skip-permissions")),
            (AgentKind::Grok, Some("--always-approve")),
            (AgentKind::Qwen, Some("--yolo")),
            (AgentKind::Kimi, Some("--auto")),
            (AgentKind::Pi, Some("--approve")),
            (AgentKind::Cursor, Some("--force")),
            (AgentKind::Kiro, Some("--trust-all-tools")),
            (AgentKind::Terminal, None),
        ];
        assert_eq!(cases.len(), AgentKind::ALL.len(), "every agent kind is covered");
        let id = "123e4567-e89b-42d3-a456-426614174000";
        for (kind, flag) in cases {
            let count = |spec: &LaunchSpec| spec.args.iter().filter(|arg| Some(arg.as_str()) == flag).count();
            let mut r = record(kind, dir.clone(), "task");
            let asking = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            assert_eq!(count(&asking), 0, "{kind:?} asks for permissions unless bypass is on");
            r.bypass = true;
            let fresh = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            assert_eq!(count(&fresh), usize::from(flag.is_some()), "{kind:?}: {:?}", fresh.args);
            r.conversation_id = Some(id.into());
            let resumed = spec_for(&config, &mut r, LaunchMode::Resume, &Homes::default());
            assert_eq!(count(&resumed), usize::from(flag.is_some()), "{kind:?}: {:?}", resumed.args);
        }
        let mut codex = record(AgentKind::Codex, dir.clone(), "task");
        codex.bypass = true;
        codex.conversation_id = Some("abc-123".into());
        let resumed = spec_for(&config, &mut codex, LaunchMode::Resume, &Homes::default());
        assert_eq!(resumed.args, vec!["resume", "abc-123", "--dangerously-bypass-approvals-and-sandbox"]);
        let mut kilo = record(AgentKind::Kilo, dir.clone(), "task");
        kilo.bypass = true;
        let fresh = spec_for(&config, &mut kilo, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args, vec!["--auto", "--prompt", "task"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_autonomy_level_gives_each_agent_its_own_arguments_and_the_memory_folder_stays_writable() {
        let memory = PathBuf::from("/data/bots/7/memory");
        let access = |level: Autonomy, memory: Option<&PathBuf>| BotAccess {
            level,
            memory: memory.cloned(),
            connectors: Vec::new(),
            notes: Vec::new(),
        };
        let words =
            |kind: AgentKind, level: Autonomy, memory: Option<&PathBuf>| access_args(kind, &access(level, memory));
        let dir = "/data/bots/7/memory".to_string();
        assert_eq!(
            words(AgentKind::Claude, Autonomy::FolderOnly, Some(&memory)),
            ["--permission-mode", "acceptEdits", "--add-dir", &dir]
        );
        assert_eq!(
            words(AgentKind::Claude, Autonomy::AskBefore, Some(&memory)),
            ["--add-dir", &dir, "--allowedTools", "Edit(//data/bots/7/memory/**)"]
        );
        assert_eq!(
            words(AgentKind::Codex, Autonomy::FolderOnly, Some(&memory)),
            ["--sandbox", "workspace-write", "--ask-for-approval", "never", "--add-dir", &dir]
        );
        assert_eq!(
            words(AgentKind::Codex, Autonomy::AskBefore, Some(&memory)),
            ["--sandbox", "workspace-write", "--ask-for-approval", "on-request", "--add-dir", &dir]
        );
        assert_eq!(
            words(AgentKind::Antigravity, Autonomy::FolderOnly, Some(&memory)),
            ["--mode", "accept-edits", "--add-dir", &dir]
        );
        assert_eq!(words(AgentKind::Antigravity, Autonomy::AskBefore, Some(&memory)), ["--add-dir", &dir]);
        assert_eq!(words(AgentKind::Claude, Autonomy::FolderOnly, None), ["--permission-mode", "acceptEdits"]);
        assert!(words(AgentKind::Claude, Autonomy::AskBefore, None).is_empty());
        for kind in AgentKind::ALL {
            assert!(
                words(kind, Autonomy::FullAccess, Some(&memory)).is_empty(),
                "{kind:?} full access is the bypass flag"
            );
            if !can_confine(kind) {
                for level in [Autonomy::FolderOnly, Autonomy::AskBefore] {
                    assert!(words(kind, level, Some(&memory)).is_empty(), "{kind:?} {level:?} has no flags to give");
                }
            }
        }
        assert_eq!(claude_rule_path(Path::new("C:\\Users\\me\\bots\\7")), "//c/Users/me/bots/7");
    }

    #[test]
    fn a_bot_agent_starts_with_the_flags_of_its_level_and_keeps_them_when_resumed() {
        let dir = temp_dir("bot-access");
        let config = every_agent(&fake_program(&dir));
        let memory = dir.join("memory");
        let cases = [
            (AgentKind::Claude, Autonomy::FolderOnly, "--permission-mode"),
            (AgentKind::Codex, Autonomy::FolderOnly, "--sandbox"),
            (AgentKind::Antigravity, Autonomy::FolderOnly, "--mode"),
            (AgentKind::Codex, Autonomy::AskBefore, "--ask-for-approval"),
        ];
        for (kind, level, flag) in cases {
            let mut r = record(kind, dir.clone(), "task");
            r.access =
                Some(BotAccess { level, memory: Some(memory.clone()), connectors: Vec::new(), notes: Vec::new() });
            r.conversation_id = Some("abc-123".into());
            let fresh = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            let resumed = spec_for(&config, &mut r, LaunchMode::Resume, &Homes::default());
            for spec in [fresh, resumed] {
                assert!(spec.args.contains(&flag.to_string()), "{kind:?} {level:?}: {:?}", spec.args);
                assert!(spec.args.contains(&memory.to_string_lossy().into_owned()), "{:?}", spec.args);
            }
        }
        let mut full = record(AgentKind::Claude, dir.clone(), "task");
        full.bypass = true;
        full.access = Some(BotAccess {
            level: Autonomy::FullAccess,
            memory: Some(memory.clone()),
            connectors: Vec::new(),
            notes: Vec::new(),
        });
        let spec = spec_for(&config, &mut full, LaunchMode::Fresh, &Homes::default());
        assert!(spec.args.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(!spec.args.contains(&"--permission-mode".to_string()), "{:?}", spec.args);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_model_chosen_at_launch_replaces_the_configured_one_and_stays_when_resumed() {
        let dir = temp_dir("chosen-model");
        let program = fake_program(&dir);
        let config = Config {
            claude_args: vec!["--model".into(), "haiku".into(), "--verbose".into()],
            codex_args: vec!["-m".into(), "gpt-old".into(), "--model=gpt-older".into(), "--search".into()],
            ..every_agent(&program)
        };
        let id = "123e4567-e89b-42d3-a456-426614174000";
        let mut claude = record(AgentKind::Claude, dir.clone(), "task");
        let configured = spec_for(&config, &mut claude, LaunchMode::Fresh, &Homes::default());
        assert_eq!(launch_model(&configured).as_deref(), Some("haiku"), "without a choice the config decides");
        claude.model = Some("claude-fable-5-1[1m]".into());
        let fresh = spec_for(&config, &mut claude, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args.iter().filter(|arg| *arg == MODEL_OPTION).count(), 1, "{:?}", fresh.args);
        assert!(fresh.args.contains(&"--verbose".to_string()));
        assert_eq!(launch_model(&fresh).as_deref(), Some("claude-fable-5-1[1m]"));
        let resumed = spec_for(&config, &mut claude, LaunchMode::Resume, &Homes::default());
        assert_eq!(launch_model(&resumed).as_deref(), Some("claude-fable-5-1[1m]"));

        let mut codex = record(AgentKind::Codex, dir.clone(), "task");
        codex.model = Some("gpt-6-luna".into());
        let fresh = spec_for(&config, &mut codex, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args, vec!["--search", "--model", "gpt-6-luna"]);
        codex.conversation_id = Some(id.into());
        let resumed = spec_for(&config, &mut codex, LaunchMode::Resume, &Homes::default());
        assert_eq!(resumed.args, vec!["resume", id, "--search", "--model", "gpt-6-luna"]);

        let mut opencode = record(AgentKind::Opencode, dir.clone(), "task");
        opencode.model = Some("opencode/big-pickle".into());
        let fresh = spec_for(&config, &mut opencode, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args, vec!["--model", "opencode/big-pickle", "--prompt", "task"]);

        let mut terminal = record(AgentKind::Terminal, dir.clone(), "");
        terminal.model = Some("opus".into());
        let shell = spec_for(&config, &mut terminal, LaunchMode::Fresh, &Homes::default());
        assert!(!shell.args.contains(&MODEL_OPTION.to_string()), "a terminal has no model: {:?}", shell.args);

        let mut forged = record(AgentKind::Claude, dir.clone(), "task");
        forged.model = Some("--dangerously-skip-permissions".into());
        let spec = spec_for(&config, &mut forged, LaunchMode::Fresh, &Homes::default());
        assert!(!spec.args.contains(&"--dangerously-skip-permissions".to_string()), "{:?}", spec.args);
        assert_eq!(launch_model(&spec).as_deref(), Some("haiku"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_instructions_of_a_profile_come_before_the_task_in_what_every_agent_is_given_first() {
        let dir = temp_dir("profile-input");
        let program = fake_program(&dir);
        let config = every_agent(&program);
        let profile = |instructions: &str| crate::model::ProfileUse {
            id: 1,
            name: "Reviewer".into(),
            instructions: instructions.into(),
        };
        let both = "Only review.

fix the login";
        for kind in
            [AgentKind::Claude, AgentKind::Codex, AgentKind::Grok, AgentKind::Cursor, AgentKind::Pi, AgentKind::Kiro]
        {
            let mut r = record(kind, dir.clone(), "  fix the login ");
            r.profile = Some(profile("  Only review.  "));
            let fresh = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            assert_eq!(fresh.initial_input.as_deref(), Some(both), "{kind:?}");
        }
        for kind in [AgentKind::Codex, AgentKind::Cursor] {
            let mut r = record(kind, dir.clone(), "fix the login");
            r.profile = Some(profile("Only review."));
            r.conversation_id = Some("123e4567-e89b-42d3-a456-426614174000".into());
            let resumed = spec_for(&config, &mut r, LaunchMode::Resume, &Homes::default());
            assert_eq!(resumed.initial_input, None, "{kind:?}: a resumed agent is not briefed again");
        }
        let mut prompted = record(AgentKind::Opencode, dir.clone(), "fix the login");
        prompted.profile = Some(profile("Only review."));
        let fresh = spec_for(&config, &mut prompted, LaunchMode::Fresh, &Homes::default());
        assert!(fresh.args.ends_with(&["--prompt".to_string(), both.to_string()]), "{:?}", fresh.args);
        let mut quiet = record(AgentKind::Claude, dir.clone(), "");
        quiet.profile = Some(profile("Only review."));
        let fresh = spec_for(&config, &mut quiet, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.initial_input.as_deref(), Some("Only review."), "instructions alone open the agent");
        quiet.profile = Some(profile(""));
        quiet.task = "task".into();
        let fresh = spec_for(&config, &mut quiet, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.initial_input.as_deref(), Some("task"), "a profile without instructions adds nothing");
        quiet.profile = None;
        quiet.task = String::new();
        let fresh = spec_for(&config, &mut quiet, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.initial_input, None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_agents_that_launch_with_an_effort_take_one() {
        let takers: Vec<AgentKind> = AgentKind::ALL.into_iter().filter(|kind| takes_effort(*kind)).collect();
        assert_eq!(takers, [AgentKind::Claude, AgentKind::Codex]);
    }

    #[test]
    fn an_effort_chosen_at_launch_replaces_the_configured_one_and_stays_when_resumed() {
        let dir = temp_dir("chosen-effort");
        let program = fake_program(&dir);
        let config = Config {
            claude_args: vec!["--effort".into(), "low".into(), "--verbose".into(), "--effort=medium".into()],
            codex_args: vec!["-c".into(), "model_reasoning_effort=low".into(), "-c".into(), "model=x".into()],
            ..every_agent(&program)
        };
        let id = "123e4567-e89b-42d3-a456-426614174000";
        let mut claude = record(AgentKind::Claude, dir.clone(), "task");
        let configured = spec_for(&config, &mut claude, LaunchMode::Fresh, &Homes::default());
        assert!(configured.args.contains(&"low".to_string()), "without a choice the config decides");
        claude.model = Some("claude-opus-5-5".into());
        claude.effort = Some("xhigh".into());
        let fresh = spec_for(&config, &mut claude, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args.iter().filter(|arg| arg.starts_with("--effort")).count(), 1, "{:?}", fresh.args);
        assert!(fresh.args.ends_with(&["--effort".to_string(), "xhigh".to_string()]), "{:?}", fresh.args);
        assert!(fresh.args.contains(&"--verbose".to_string()));
        claude.conversation_id = Some(id.into());
        let resumed = spec_for(&config, &mut claude, LaunchMode::Resume, &Homes::default());
        assert!(resumed.args.ends_with(&["--effort".to_string(), "xhigh".to_string()]), "{:?}", resumed.args);

        let mut codex = record(AgentKind::Codex, dir.clone(), "task");
        codex.effort = Some("ultra".into());
        let fresh = spec_for(&config, &mut codex, LaunchMode::Fresh, &Homes::default());
        assert_eq!(fresh.args, vec!["-c", "model=x", "-c", "model_reasoning_effort=ultra"]);
        codex.conversation_id = Some(id.into());
        let resumed = spec_for(&config, &mut codex, LaunchMode::Resume, &Homes::default());
        assert_eq!(resumed.args, vec!["resume", id, "-c", "model=x", "-c", "model_reasoning_effort=ultra"]);

        let mut opencode = record(AgentKind::Opencode, dir.clone(), "task");
        opencode.effort = Some("high".into());
        let fresh = spec_for(&config, &mut opencode, LaunchMode::Fresh, &Homes::default());
        assert!(!fresh.args.iter().any(|arg| arg.contains("high")), "an agent without effort levels: {:?}", fresh.args);

        let mut forged = record(AgentKind::Claude, dir.clone(), "task");
        forged.effort = Some("--dangerously-skip-permissions".into());
        let spec = spec_for(&config, &mut forged, LaunchMode::Fresh, &Homes::default());
        assert!(!spec.args.contains(&"--dangerously-skip-permissions".to_string()), "{:?}", spec.args);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bypass_leaves_a_permission_mode_chosen_in_the_config_alone() {
        let dir = temp_dir("bypass-configured");
        let program = fake_program(&dir);
        let cases: [(AgentKind, &[&str], &str); 6] = [
            (AgentKind::Codex, &["-a", "on-request"], "--dangerously-bypass-approvals-and-sandbox"),
            (AgentKind::Codex, &["--yolo"], "--dangerously-bypass-approvals-and-sandbox"),
            (AgentKind::Qwen, &["--approval-mode", "auto-edit"], "--yolo"),
            (AgentKind::Kimi, &["--yolo"], "--auto"),
            (AgentKind::Grok, &["--yolo"], "--always-approve"),
            (AgentKind::Claude, &["--dangerously-skip-permissions"], "--dangerously-skip-permissions"),
        ];
        for (kind, configured, flag) in cases {
            let mut config = every_agent(&program);
            let own: Vec<String> = configured.iter().map(|arg| arg.to_string()).collect();
            match kind {
                AgentKind::Codex => config.codex_args = own.clone(),
                AgentKind::Qwen => config.qwen_args = own.clone(),
                AgentKind::Kimi => config.kimi_args = own.clone(),
                AgentKind::Grok => config.grok_args = own.clone(),
                _ => config.claude_args = own.clone(),
            }
            let mut r = record(kind, dir.clone(), "task");
            r.bypass = true;
            let spec = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
            let expected = usize::from(configured.contains(&flag));
            assert_eq!(spec.args.iter().filter(|arg| *arg == flag).count(), expected, "{kind:?}: {:?}", spec.args);
            assert!(spec.args.starts_with(&own), "{kind:?}: {:?}", spec.args);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn kilo_bypass_runs_without_the_daemon_that_would_drop_auto() {
        let dir = temp_dir("kilo-bypass");
        let config = every_agent(&fake_program(&dir));
        let mut kilo = record(AgentKind::Kilo, dir.clone(), "task");
        let asking = spec_for(&config, &mut kilo, LaunchMode::Fresh, &Homes::default());
        assert_eq!(env_of(&asking, KILO_NO_DAEMON), None);
        kilo.bypass = true;
        let bypassed = spec_for(&config, &mut kilo, LaunchMode::Fresh, &Homes::default());
        let expected = if env_is_set(KILO_NO_DAEMON) { None } else { Some(NO_DAEMON_ON) };
        assert_eq!(env_of(&bypassed, KILO_NO_DAEMON), expected, "a value the user already sets is left alone");
        let mut opencode = record(AgentKind::Opencode, dir.clone(), "task");
        opencode.bypass = true;
        let spec = spec_for(&config, &mut opencode, LaunchMode::Fresh, &Homes::default());
        assert_eq!(env_of(&spec, KILO_NO_DAEMON), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn npm_shims_of_native_programs_run_the_program_itself() {
        let dir = temp_dir("npm-shims");
        let exe = dir.join("node_modules").join("opencode-ai").join("bin").join("opencode.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"").unwrap();
        let classic = dir.join("opencode.cmd");
        let shim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\opencode-ai\\bin\\opencode.exe\"   %*\r\n";
        fs::write(&classic, shim).unwrap();
        let short = dir.join("short.cmd");
        fs::write(&short, "@ECHO off\r\n\"%~dp0node_modules\\opencode-ai\\bin\\opencode.exe\" %*\r\n").unwrap();
        for shim in [&classic, &short] {
            assert_eq!(npm_shim_target(shim).as_deref(), Some(exe.as_path()));
            let (program, args) =
                wrap_for_platform(shim.clone(), vec!["--prompt".into(), "fix (it) & ship".into()]).unwrap();
            assert_eq!(program, exe);
            assert_eq!(args, vec!["--prompt", "fix (it) & ship"]);
        }
        let node = dir.join("codex.cmd");
        fs::write(&node, "@ECHO off\r\n\"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n")
            .unwrap();
        assert_eq!(npm_shim_target(&node), None);
        let missing = dir.join("missing.cmd");
        fs::write(&missing, "\"%~dp0nowhere\\gone.exe\" %*\r\n").unwrap();
        assert_eq!(npm_shim_target(&missing), None);
        let escape = dir.join("escape.cmd");
        fs::write(&escape, "\"%~dp0%OTHER%\\x.exe\" %*\r\n").unwrap();
        assert_eq!(npm_shim_target(&escape), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_task_that_cmd_cannot_carry_is_typed_into_opencode_instead() {
        let dir = temp_dir("prompt-fallback");
        let shim = dir.join("kilo.cmd");
        fs::write(&shim, "@ECHO off\r\nnode \"%~dp0kilo.js\" %*\r\n").unwrap();
        let config = Config { kilo_command: shim.to_string_lossy().into_owned(), ..Config::default() };
        let mut r = record(AgentKind::Kilo, dir.clone(), "fix the login");
        let safe = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
        assert!(safe.args.ends_with(&["--prompt".to_string(), "fix the login".to_string()]), "{:?}", safe.args);
        assert_eq!(safe.initial_input, None);
        r.task = "fix the login (urgent) & deploy".into();
        let typed = spec_for(&config, &mut r, LaunchMode::Fresh, &Homes::default());
        assert!(!typed.args.iter().any(|arg| arg == "--prompt"), "{:?}", typed.args);
        assert_eq!(typed.initial_input.as_deref(), Some("fix the login (urgent) & deploy"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn listed_opencode_sessions_are_matched_by_folder_and_start_time() {
        let cwd = if cfg!(windows) { PathBuf::from(r"C:\Users\me\work") } else { PathBuf::from("/home/me/work") };
        let directory = if cfg!(windows) { "C:/Users/me/work" } else { "/home/me/work" };
        let since = 1_800_000_000_000u64;
        let listing = serde_json::json!([
            { "id": "ses_newest", "created": since + 9_000, "updated": since + 9_500, "directory": directory },
            { "id": "ses_claimed", "created": since + 1_000, "directory": directory },
            { "id": "ses_wanted", "created": since + 2_000, "directory": directory },
            { "id": "ses_other_folder", "created": since + 1_500, "directory": "/elsewhere" },
            { "id": "ses_before", "created": since - SESSION_CLOCK_SKEW_MS - 1, "directory": directory },
            { "id": "not-a-session", "created": since + 1_200, "directory": directory },
            { "id": "ses_bad&id", "created": since + 1_100, "directory": directory },
        ])
        .to_string();
        let claimed = vec!["ses_claimed".to_string()];
        assert_eq!(pick_listed_session(&listing, &cwd, since, &claimed).as_deref(), Some("ses_wanted"));
        let neighbours = serde_json::json!([
            { "id": "ses_started_just_before", "created": since - 5_000, "directory": directory },
            { "id": "ses_mine", "created": since + 3_000, "directory": directory },
        ])
        .to_string();
        assert_eq!(
            pick_listed_session(&neighbours, &cwd, since, &[]).as_deref(),
            Some("ses_mine"),
            "an agent started a moment earlier in the same folder keeps its own session"
        );
        let skewed =
            serde_json::json!([{ "id": "ses_skewed", "created": since - 5_000, "directory": directory }]).to_string();
        assert_eq!(pick_listed_session(&skewed, &cwd, since, &[]).as_deref(), Some("ses_skewed"));
        assert_eq!(pick_listed_session("", &cwd, since, &[]), None, "no sessions print nothing");
        assert_eq!(pick_listed_session("Error: boom", &cwd, since, &[]), None);
        assert_eq!(pick_listed_session("[]", &cwd, since, &[]), None);
    }

    #[test]
    fn kimi_sessions_are_found_in_the_session_index() {
        let dir = temp_dir("kimi-index");
        let home = dir.join("kimi-home");
        let cwd = dir.join("project");
        let since = now_ms();
        let session = |id: &str, work: &Path, created: u64| {
            let session_dir = home.join("sessions").join("wd_project_0123").join(id);
            fs::create_dir_all(&session_dir).unwrap();
            fs::write(session_dir.join(KIMI_STATE), serde_json::json!({ "id": id, "createdAt": created }).to_string())
                .unwrap();
            serde_json::json!({ "sessionId": id, "sessionDir": session_dir, "workDir": work }).to_string()
        };
        let lines = [
            session("session_old", &cwd, since - SESSION_CLOCK_SKEW_MS - 10),
            session("session_neighbour", &cwd, since - 5_000),
            session("session_claimed", &cwd, since + 10),
            session("session_wanted", &cwd, since + 20),
            session("session_later", &cwd, since + 30),
            session("session_elsewhere", &dir.join("other"), since + 5),
            "not json".to_string(),
        ];
        fs::write(home.join(KIMI_SESSION_INDEX), lines.join("\n")).unwrap();
        let claimed = vec!["session_claimed".to_string()];
        assert_eq!(find_kimi_session(&home, &cwd, since, &claimed).as_deref(), Some("session_wanted"));
        assert_eq!(find_kimi_session(&home, &dir.join("nowhere"), since, &[]), None);
        assert_eq!(find_kimi_session(&dir.join("missing"), &cwd, since, &[]), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn antigravity_resumes_the_last_conversation_of_the_folder() {
        let dir = temp_dir("agy-conversations");
        let home = dir.join("agy-home");
        let cwd = dir.join("project");
        let id = "055a398f-db14-4c5f-abbb-1bf03f8120a7";
        let file = home.join("cache").join("last_conversations.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let map = serde_json::json!({ cwd.to_string_lossy(): id, "/other": "123e4567-e89b-42d3-a456-426614174000" });
        fs::write(&file, map.to_string()).unwrap();
        assert_eq!(find_antigravity_conversation(&home, &cwd, &[]).as_deref(), Some(id));
        assert_eq!(find_antigravity_conversation(&home, &cwd, &[id.to_string()]), None, "another agent owns it");
        assert_eq!(find_antigravity_conversation(&home, &dir.join("x"), &[]), None);
        fs::write(&file, serde_json::json!({ cwd.to_string_lossy(): "../escape" }).to_string()).unwrap();
        assert_eq!(find_antigravity_conversation(&home, &cwd, &[]), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn command_output_returns_stdout_and_gives_up_on_hung_programs() {
        let (program, quick, slow): (&str, Vec<&str>, Vec<&str>) = if cfg!(windows) {
            ("cmd.exe", vec!["/d", "/c", "echo orkai-output"], vec!["/d", "/c", "ping -n 30 127.0.0.1 >nul"])
        } else {
            ("/bin/sh", vec!["-c", "echo orkai-output"], vec!["-c", "sleep 30"])
        };
        let output = command_output(Command::new(program).args(&quick), Duration::from_secs(20)).unwrap();
        assert_eq!(output.trim(), "orkai-output");
        let started = Instant::now();
        assert_eq!(command_output(Command::new(program).args(&slow), Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(command_output(&mut Command::new("orkai-definitely-missing-program"), Duration::from_secs(1)), None);
        let orphan: Vec<&str> = if cfg!(windows) {
            vec!["/d", "/c", "start /b ping -n 20 127.0.0.1 & echo orkai-output"]
        } else {
            vec!["-c", "sleep 20 & echo orkai-output"]
        };
        let started = Instant::now();
        let _ = command_output(Command::new(program).args(&orphan), Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_secs(10), "a child left holding the output never blocks the caller");
    }

    #[test]
    fn command_reply_feeds_the_input_closes_it_and_caps_what_comes_back() {
        let echo = || {
            let (program, args): (&str, &[&str]) = if cfg!(windows) { ("findstr", &["/r", "^"]) } else { ("cat", &[]) };
            let mut command = Command::new(program);
            command.args(args);
            command
        };
        let mut pid = 0;
        let echoed =
            command_reply(&mut echo(), b"b\na\n".to_vec(), 1024, Duration::from_secs(20), |spawned| pid = spawned)
                .unwrap();
        assert_eq!(
            echoed.output.lines().collect::<Vec<_>>(),
            ["b", "a"],
            "the program saw its input and the end of it"
        );
        assert_eq!(echoed.errors, "");
        assert_ne!(pid, 0, "the caller learns which process to stop");
        let capped = command_reply(&mut echo(), b"b\na\n".to_vec(), 1, Duration::from_secs(20), |_| {}).unwrap();
        assert_eq!(capped.output, "b");
        let big = b"x\n".repeat(1024 * 1024);
        let cut = command_reply(&mut echo(), big, 16, Duration::from_secs(60), |_| {}).unwrap().output;
        assert!(cut.len() == 16 && cut.starts_with('x'), "an input larger than a pipe never blocks the caller");
        let (program, ignores): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd.exe", vec!["/d", "/c", "ping -n 30 127.0.0.1 >nul"])
        } else {
            ("/bin/sh", vec!["-c", "sleep 30"])
        };
        let started = Instant::now();
        let hung = command_reply(
            Command::new(program).args(&ignores),
            b"hi".to_vec(),
            1024,
            Duration::from_millis(300),
            |_| {},
        );
        assert_eq!(hung.err(), Some(NoReply::TimedOut), "a program that hangs is told apart");
        assert!(started.elapsed() < Duration::from_secs(20));
        let missing = &mut Command::new("orkai-definitely-missing-program");
        let not_started = command_reply(missing, Vec::new(), 1024, Duration::from_secs(1), |_| {}).err();
        assert!(matches!(not_started, Some(NoReply::NotStarted(reason)) if !reason.is_empty()), "with its reason");
    }

    #[test]
    fn a_fed_program_stopped_with_its_group_takes_what_it_started_along_and_returns_at_once() {
        let (program, wraps): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd.exe", vec!["/d", "/c", "ping -n 60 127.0.0.1 && echo done"])
        } else {
            ("/bin/sh", vec!["-c", "sleep 60 && echo done"])
        };
        let (started, pid) = std::sync::mpsc::channel();
        let waiting = thread::spawn(move || {
            let mut command = Command::new(program);
            command.args(&wraps);
            command_reply(&mut command, Vec::new(), 1024, Duration::from_secs(50), |spawned| {
                let _ = started.send(spawned);
            })
            .ok()
            .map(|reply| reply.output)
        });
        let pid = pid.recv_timeout(Duration::from_secs(20)).unwrap();
        thread::sleep(Duration::from_millis(500));
        let stopped = Instant::now();
        kill_process_group(pid);
        let said = waiting.join().unwrap();
        assert!(said.is_none_or(|output| !output.contains("done")), "the wrapper did not get to finish");
        assert!(
            stopped.elapsed() < Duration::from_secs(15),
            "a program left behind by the wrapper never keeps the caller waiting"
        );
    }

    #[test]
    fn command_reply_keeps_the_end_of_what_the_program_complained_about() {
        let (program, complains): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd.exe", vec!["/d", "/c", "echo first 1>&2 & echo not logged in 1>&2 & echo said"])
        } else {
            ("/bin/sh", vec!["-c", "echo first 1>&2; echo not logged in 1>&2; echo said"])
        };
        let reply =
            command_reply(Command::new(program).args(&complains), Vec::new(), 1024, Duration::from_secs(20), |_| {})
                .unwrap();
        assert_eq!(reply.output.trim(), "said");
        assert_eq!(reply.errors.lines().map(str::trim).collect::<Vec<_>>(), ["first", "not logged in"]);
        assert_eq!(tail_of(&b"0123456789"[..], 4), "6789", "only the end of a long complaint is kept");
        assert_eq!(tail_of(&b""[..], 4), "");
    }

    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }

    #[test]
    fn no_program_the_core_runs_opens_a_console_window_on_windows() {
        const SAFE: [&str; 4] = ["without_console(", "command_output(", "command_reply(", "spawn_detached("];
        const ALLOWED: [(&str, &str, &str); 10] = [
            ("browser.rs", "Command::new(program).args(args).arg(url)", "the openers are windowed programs"),
            (
                "clipboard.rs",
                "Command::new(program).args(args).stdin(Stdio::piped())",
                "only the TUI copies, from its own console",
            ),
            ("sound.rs", "Command::new(program)", "the players run on unix only"),
            ("usage.rs", "Command::new(\"/usr/bin/security\")", "macOS only"),
            ("update.rs", "Command::new(exe);", "the updated CLI takes over its own terminal on purpose"),
            ("update.rs", "Command::new(DITTO)", "macOS only"),
            ("update.rs", "Command::new(XATTR)", "macOS only"),
            ("gate.rs", "Command::new(", "shell_command is wrapped by its only caller"),
            ("defender.rs", "Command::new(crate::install::interpreter()?)", "created with CREATE_NO_WINDOW"),
            ("login_path.rs", "Command::new(shell)", "reads the login shell on unix only"),
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        let mut offenders = Vec::new();
        for file in files {
            let text = fs::read_to_string(&file).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap_or_default();
            let lines: Vec<&str> = code.lines().collect();
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            for (at, line) in lines.iter().enumerate() {
                if !line.contains("Command::new(") {
                    continue;
                }
                let statement = lines[at.saturating_sub(2)..lines.len().min(at + 16)].join("\n");
                let safe = SAFE.iter().any(|marker| statement.contains(marker));
                let allowed = ALLOWED.iter().any(|(file, needle, _)| name == *file && line.contains(needle));
                if !safe && !allowed {
                    offenders.push(format!("{name}:{}: {}", at + 1, line.trim()));
                }
            }
        }
        assert!(offenders.is_empty(), "these flash a console window when Octo runs them: {offenders:#?}");
    }
}
