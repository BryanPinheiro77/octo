use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat::claude_transcript;
use crate::launch::{
    antigravity_home, is_safe_session_id, kilo_data_dir, opencode_data_dir, pi_sessions_dir, qwen_runtime_dir,
    recent_codex_rollouts,
};
use crate::model::{AgentId, AgentKind};
use crate::util::{day_of, rfc3339_to_ms};

mod database;

pub const BUCKET_MS: u64 = 30 * 60 * 1_000;
pub const SESSION_WINDOW_MS: u64 = 5 * 60 * 60 * 1_000;
pub const MAX_LINES: usize = 50;
const DAY_MS: u64 = 86_400_000;
const WEEK_DAYS: u64 = 7;
const RETAIN_BUCKETS: u64 = (WEEK_DAYS + 1) * DAY_MS / BUCKET_MS;
const MAX_MODELS: usize = 8;
const RECENT_MESSAGES: usize = 256;
const ANCHOR_BYTES: usize = 4096;
const CHUNK_BYTES: usize = 1024 * 1024;
const MAX_TICK_BYTES: usize = 8 * CHUNK_BYTES;
const CLAUDE_USAGE_KEY: &str = "\"usage\"";
const CODEX_TOKEN_EVENT: &str = "token_count";
const CODEX_TURN_CONTEXT: &str = "turn_context";
const CODEX_SESSION_SUFFIX: &str = ".jsonl";
const QWEN_USAGE_KEY: &str = "usageMetadata";
const QWEN_SESSION_SUFFIX: &str = ".jsonl";
const QWEN_PROJECTS: &str = "projects";
const QWEN_CHATS: &str = "chats";
const PI_SESSION_SUFFIX: &str = ".jsonl";
const OPENCODE_DATABASE: &str = "opencode.db";
const KILO_DATABASE: &str = "kilo.db";
const ANTIGRAVITY_CONVERSATIONS: &str = "conversations";
const ANTIGRAVITY_DATABASE_SUFFIX: &str = ".db";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Counts {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Counts {
    pub fn fresh(&self) -> u64 {
        self.input.saturating_add(self.output).saturating_add(self.cache_write)
    }

    pub fn add(&mut self, other: &Counts) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
    }

    fn since(&self, earlier: &Counts) -> Counts {
        Counts {
            input: self.input.saturating_sub(earlier.input),
            output: self.output.saturating_sub(earlier.output),
            cache_read: self.cache_read.saturating_sub(earlier.cache_read),
            cache_write: self.cache_write.saturating_sub(earlier.cache_write),
        }
    }

    fn reaches(&self, earlier: &Counts) -> bool {
        self.input >= earlier.input
            && self.output >= earlier.output
            && self.cache_read >= earlier.cache_read
            && self.cache_write >= earlier.cache_write
    }

    fn is_zero(&self) -> bool {
        *self == Counts::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spent {
    pub at: u64,
    pub model: String,
    pub counts: Counts,
    pub key: String,
}

fn counts_key(counts: &Counts) -> String {
    format!("{}.{}.{}.{}", counts.input, counts.output, counts.cache_read, counts.cache_write)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Message {
    id: String,
    seen: Counts,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Carry {
    model: String,
    seen: Counts,
    recent: Vec<Message>,
    session: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Anchor {
    len: u64,
    hash: u64,
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3))
}

fn head_of(file: &mut File, len: u64) -> Option<Anchor> {
    let want = usize::try_from(len).map_or(ANCHOR_BYTES, |len| len.min(ANCHOR_BYTES));
    let mut bytes = vec![0u8; want];
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(Anchor { len: want as u64, hash: fnv(&bytes) })
}

fn same_head(file: &mut File, len: u64, anchor: Anchor) -> bool {
    anchor.len == 0
        || (len >= anchor.len && {
            let mut bytes = vec![0u8; anchor.len as usize];
            file.seek(SeekFrom::Start(0)).is_ok() && file.read_exact(&mut bytes).is_ok() && fnv(&bytes) == anchor.hash
        })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct State {
    carry: Carry,
    anchor: Anchor,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Tokens {
    pub file: Option<String>,
    pub offset: u64,
    pub total: Counts,
    pub models: BTreeMap<String, Counts>,
    pub buckets: BTreeMap<u64, u64>,
    #[serde(skip_serializing)]
    carry: Carry,
    #[serde(skip_serializing)]
    anchor: Anchor,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelUse {
    pub model: String,
    pub counts: Counts,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenView {
    pub total: Counts,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub plan_share: Option<u8>,
}

pub fn supports(kind: AgentKind) -> bool {
    has_text_log(kind) || reads_database(kind)
}

pub fn has_text_log(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex | AgentKind::Qwen | AgentKind::Pi)
}

fn reads_database(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Opencode | AgentKind::Kilo | AgentKind::Antigravity)
}

pub fn reports_tokens(kind: AgentKind) -> bool {
    supports(kind)
}

fn child_dirs(parent: &Path) -> Vec<PathBuf> {
    fs::read_dir(parent).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default()
}

pub fn qwen_transcript(qwen_runtime: &Path, session: &str) -> Option<PathBuf> {
    if !is_safe_session_id(session) {
        return None;
    }
    let name = format!("{session}{QWEN_SESSION_SUFFIX}");
    child_dirs(&qwen_runtime.join(QWEN_PROJECTS))
        .into_iter()
        .map(|project| project.join(QWEN_CHATS).join(&name))
        .find(|path| path.is_file())
}

pub fn pi_transcript(pi_sessions: &Path, session: &str) -> Option<PathBuf> {
    if !is_safe_session_id(session) {
        return None;
    }
    let suffix = format!("_{session}{PI_SESSION_SUFFIX}");
    child_dirs(pi_sessions).into_iter().find_map(|folder| {
        child_dirs(&folder)
            .into_iter()
            .find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(&suffix)))
    })
}

pub fn sessions_database(data_dir: &Path, file: &str) -> Option<PathBuf> {
    Some(data_dir.join(file)).filter(|path| path.is_file())
}

pub fn antigravity_database(agy_home: &Path, session: &str) -> Option<PathBuf> {
    if !is_safe_session_id(session) {
        return None;
    }
    let path = agy_home.join(ANTIGRAVITY_CONVERSATIONS).join(format!("{session}{ANTIGRAVITY_DATABASE_SUFFIX}"));
    path.is_file().then_some(path)
}

pub fn locate(
    kind: AgentKind,
    cwd: &Path,
    session: &str,
    created_at_ms: u64,
    claude_home: Option<&Path>,
    codex_home: Option<&Path>,
) -> Option<PathBuf> {
    match kind {
        AgentKind::Claude => claude_transcript(claude_home?, cwd, session),
        AgentKind::Codex => {
            let suffix = format!("-{session}{CODEX_SESSION_SUFFIX}");
            recent_codex_rollouts(codex_home?, created_at_ms)
                .into_iter()
                .find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(&suffix)))
        }
        AgentKind::Qwen => qwen_transcript(&qwen_runtime_dir()?, session),
        AgentKind::Pi => pi_transcript(&pi_sessions_dir()?, session),
        AgentKind::Opencode => sessions_database(&opencode_data_dir()?, OPENCODE_DATABASE),
        AgentKind::Kilo => sessions_database(&kilo_data_dir()?, KILO_DATABASE),
        AgentKind::Antigravity => antigravity_database(&antigravity_home()?, session),
        _ => None,
    }
}

pub fn known_file(tokens: &Tokens, session: &str) -> Option<PathBuf> {
    let path = PathBuf::from(tokens.file.as_deref()?);
    let of_session = path.file_name().is_some_and(|name| name.to_string_lossy().contains(session));
    (of_session && path.is_file()).then_some(path)
}

fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

impl Tokens {
    pub fn is_empty(&self) -> bool {
        self.total.is_zero()
    }

    pub fn state(&self) -> State {
        State { carry: self.carry.clone(), anchor: self.anchor }
    }

    pub fn restore(&mut self, state: State) {
        self.carry = state.carry;
        self.anchor = state.anchor;
    }

    pub fn has_state(&self) -> bool {
        self.anchor.len > 0
    }

    pub fn fresh_since(&self, from_ms: u64) -> u64 {
        self.buckets.range(from_ms / BUCKET_MS..).fold(0u64, |sum, (_, tokens)| sum.saturating_add(*tokens))
    }

    pub fn model_uses(&self) -> Vec<ModelUse> {
        self.models.iter().map(|(model, counts)| ModelUse { model: model.clone(), counts: *counts }).collect()
    }

    pub fn view(&self) -> TokenView {
        let model = self
            .models
            .iter()
            .max_by(|(first_name, first), (second_name, second)| {
                first.fresh().cmp(&second.fresh()).then_with(|| second_name.cmp(first_name))
            })
            .map(|(model, _)| model.clone());
        TokenView { total: self.total, model, plan_share: None }
    }

    pub fn advance(&mut self, kind: AgentKind, path: &Path, now: u64) -> bool {
        self.advance_session(kind, path, "", now, &mut Vec::new())
    }

    pub fn advance_recording(&mut self, kind: AgentKind, path: &Path, now: u64, out: &mut Vec<Spent>) -> bool {
        self.advance_session(kind, path, "", now, out)
    }

    pub fn advance_session(
        &mut self,
        kind: AgentKind,
        path: &Path,
        session: &str,
        now: u64,
        out: &mut Vec<Spent>,
    ) -> bool {
        if reads_database(kind) {
            return self.advance_database(kind, path, session, now, out);
        }
        let before = (self.offset, self.file.clone());
        let name = path.to_string_lossy().into_owned();
        if self.file.as_deref() != Some(name.as_str()) {
            self.file = Some(name);
            self.offset = 0;
            self.carry = Carry::default();
            self.anchor = Anchor::default();
        }
        let Ok(mut file) = File::open(path) else { return false };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else { return false };
        if len < self.offset || !same_head(&mut file, len, self.anchor) {
            self.offset = 0;
            self.carry = Carry::default();
        }
        if let Some(anchor) = head_of(&mut file, len) {
            self.anchor = anchor;
        }
        let mut read = 0;
        while self.offset < len && read < MAX_TICK_BYTES {
            if file.seek(SeekFrom::Start(self.offset)).is_err() {
                break;
            }
            let want = usize::try_from(len - self.offset).map_or(CHUNK_BYTES, |left| left.min(CHUNK_BYTES));
            let mut bytes = vec![0u8; want];
            let Ok(got) = file.read(&mut bytes) else { break };
            bytes.truncate(got);
            if bytes.is_empty() {
                break;
            }
            read += bytes.len();
            let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') else {
                if bytes.len() == CHUNK_BYTES {
                    self.offset += bytes.len() as u64;
                    continue;
                }
                break;
            };
            for line in bytes[..end].split(|byte| *byte == b'\n') {
                let text = String::from_utf8_lossy(line);
                match kind {
                    AgentKind::Claude => self.claude_line(&text, now, out),
                    AgentKind::Codex => self.codex_line(&text, now, out),
                    AgentKind::Qwen => self.qwen_line(&text, now, out),
                    AgentKind::Pi => self.pi_line(&text, now, out),
                    _ => {}
                }
            }
            self.offset += (end + 1) as u64;
        }
        self.drop_old_buckets(now);
        before != (self.offset, self.file.clone())
    }

    fn drop_old_buckets(&mut self, now: u64) {
        let floor = (now / BUCKET_MS).saturating_sub(RETAIN_BUCKETS);
        self.buckets = self.buckets.split_off(&floor);
    }

    fn claude_line(&mut self, line: &str, now: u64, out: &mut Vec<Spent>) {
        if !line.contains(CLAUDE_USAGE_KEY) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { return };
        if entry.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(message) = entry.get("message") else { return };
        let Some(usage) = message.get("usage") else { return };
        let model = message.get("model").and_then(Value::as_str).unwrap_or("");
        if model.starts_with('<') {
            return;
        }
        let id = message.get("id").and_then(Value::as_str).unwrap_or("");
        let seen = Counts {
            input: number(usage, "input_tokens"),
            output: number(usage, "output_tokens"),
            cache_read: number(usage, "cache_read_input_tokens"),
            cache_write: number(usage, "cache_creation_input_tokens"),
        };
        self.message_usage("", id, model, seen, stamp(&entry, now), out);
    }

    fn message_usage(&mut self, scope: &str, id: &str, model: &str, seen: Counts, at: u64, out: &mut Vec<Spent>) {
        let known = (!id.is_empty()).then(|| self.carry.recent.iter().position(|message| message.id == id)).flatten();
        let delta = match known {
            Some(at) => {
                let delta = seen.since(&self.carry.recent[at].seen);
                self.carry.recent[at].seen = seen;
                delta
            }
            None => {
                if !id.is_empty() {
                    self.carry.recent.push(Message { id: id.to_string(), seen });
                    if self.carry.recent.len() > RECENT_MESSAGES {
                        self.carry.recent.remove(0);
                    }
                }
                seen
            }
        };
        let source = if id.is_empty() { at.to_string() } else { id.to_string() };
        let key = format!("{scope}{source}:{}", counts_key(&seen));
        self.record(model, &delta, at, key, out);
    }

    fn qwen_line(&mut self, line: &str, now: u64, out: &mut Vec<Spent>) {
        if !line.contains(QWEN_USAGE_KEY) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { return };
        if entry.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(usage) = entry.get(QWEN_USAGE_KEY) else { return };
        let prompt = number(usage, "promptTokenCount");
        let cached = number(usage, "cachedContentTokenCount").min(prompt);
        let total = number(usage, "totalTokenCount");
        let output = if total > prompt {
            total - prompt
        } else {
            number(usage, "candidatesTokenCount").saturating_add(number(usage, "thoughtsTokenCount"))
        };
        let seen = Counts { input: prompt - cached, output, cache_read: cached, cache_write: 0 };
        let model = entry.get("model").and_then(Value::as_str).unwrap_or("");
        let id = entry.get("uuid").and_then(Value::as_str).unwrap_or("");
        self.message_usage("", id, model, seen, stamp(&entry, now), out);
    }

    fn pi_line(&mut self, line: &str, now: u64, out: &mut Vec<Spent>) {
        if !line.contains(CLAUDE_USAGE_KEY) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { return };
        if entry.get("type").and_then(Value::as_str) != Some("message") {
            return;
        }
        let Some(message) = entry.get("message") else { return };
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(usage) = message.get("usage") else { return };
        let seen = Counts {
            input: number(usage, "input"),
            output: number(usage, "output"),
            cache_read: number(usage, "cacheRead"),
            cache_write: number(usage, "cacheWrite"),
        };
        let model = message.get("model").and_then(Value::as_str).unwrap_or("");
        let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
        let file = self.file.as_deref().and_then(|name| Path::new(name).file_name()).unwrap_or_default();
        let scope = format!("{}:", file.to_string_lossy());
        self.message_usage(&scope, id, model, seen, stamp(&entry, now), out);
    }

    fn codex_line(&mut self, line: &str, now: u64, out: &mut Vec<Spent>) {
        let context = line.contains(CODEX_TURN_CONTEXT);
        if !context && !line.contains(CODEX_TOKEN_EVENT) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { return };
        let Some(payload) = entry.get("payload") else { return };
        let kind = entry.get("type").and_then(Value::as_str);
        if kind == Some(CODEX_TURN_CONTEXT) {
            if let Some(model) = payload.get("model").and_then(Value::as_str) {
                self.carry.model = model.to_string();
            }
            return;
        }
        if kind != Some("event_msg") || payload.get("type").and_then(Value::as_str) != Some(CODEX_TOKEN_EVENT) {
            return;
        }
        let Some(total) = payload.get("info").and_then(|info| info.get("total_token_usage")) else { return };
        let cached = number(total, "cached_input_tokens");
        let seen = Counts {
            input: number(total, "input_tokens").saturating_sub(cached),
            output: number(total, "output_tokens"),
            cache_read: cached,
            cache_write: 0,
        };
        let delta = if seen.reaches(&self.carry.seen) { seen.since(&self.carry.seen) } else { seen };
        self.carry.seen = seen;
        let model = self.carry.model.clone();
        let file = self.file.as_deref().and_then(|name| Path::new(name).file_name()).unwrap_or_default();
        let key = format!("{}:{}", file.to_string_lossy(), counts_key(&seen));
        self.record(&model, &delta, stamp(&entry, now), key, out);
    }

    fn record(&mut self, model: &str, delta: &Counts, at: u64, key: String, out: &mut Vec<Spent>) {
        if delta.is_zero() {
            return;
        }
        out.push(Spent { at, model: model.to_string(), counts: *delta, key });
        self.total.add(delta);
        if !model.is_empty() && (self.models.contains_key(model) || self.models.len() < MAX_MODELS) {
            self.models.entry(model.to_string()).or_default().add(delta);
        }
        let bucket = self.buckets.entry(at / BUCKET_MS).or_insert(0);
        *bucket = bucket.saturating_add(delta.fresh());
    }
}

fn stamp(entry: &Value, now: u64) -> u64 {
    entry.get("timestamp").and_then(Value::as_str).and_then(rfc3339_to_ms).unwrap_or(now)
}

pub fn plan_share(used_percent: f64, own: u64, observed: u64) -> Option<u8> {
    if own == 0 || observed == 0 || used_percent <= 0.0 {
        return None;
    }
    let share = used_percent * (own.min(observed) as f64) / (observed as f64);
    Some(share.round().clamp(0.0, 100.0) as u8)
}

pub struct Source<'a> {
    pub id: AgentId,
    pub name: &'a str,
    pub kind: AgentKind,
    pub project: &'a str,
    pub tokens: &'a Tokens,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentUse {
    pub id: AgentId,
    pub name: String,
    pub kind: AgentKind,
    pub project: String,
    pub today: u64,
    pub week: u64,
    #[serde(default)]
    pub models: Vec<ModelUse>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUse {
    pub project: String,
    pub today: u64,
    pub week: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Breakdown {
    pub today: u64,
    pub week: u64,
    pub agents: Vec<AgentUse>,
    pub projects: Vec<ProjectUse>,
}

fn busiest<T>(mut lines: Vec<T>, key: impl Fn(&T) -> (u64, u64)) -> Vec<T> {
    lines.sort_by_key(|line| std::cmp::Reverse(key(line)));
    lines.truncate(MAX_LINES);
    lines
}

pub fn breakdown(sources: &[Source], now: u64, offset_ms: i64) -> Breakdown {
    let day = day_of(now, offset_ms);
    let start = |days_back: i64| u64::try_from((day - days_back) * DAY_MS as i64 - offset_ms).unwrap_or(0);
    let (today_from, week_from) = (start(0), start(WEEK_DAYS as i64 - 1));
    let mut agents = Vec::new();
    let mut projects: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    let (mut today, mut week) = (0u64, 0u64);
    for source in sources.iter().filter(|source| supports(source.kind)) {
        let (spent_today, spent_week) = (source.tokens.fresh_since(today_from), source.tokens.fresh_since(week_from));
        if spent_week == 0 {
            continue;
        }
        today = today.saturating_add(spent_today);
        week = week.saturating_add(spent_week);
        let project = projects.entry(source.project).or_default();
        project.0 = project.0.saturating_add(spent_today);
        project.1 = project.1.saturating_add(spent_week);
        agents.push(AgentUse {
            id: source.id,
            name: source.name.to_string(),
            kind: source.kind,
            project: source.project.to_string(),
            today: spent_today,
            week: spent_week,
            models: source.tokens.model_uses(),
        });
    }
    let projects = projects
        .into_iter()
        .map(|(project, (today, week))| ProjectUse { project: project.to_string(), today, week })
        .collect();
    Breakdown {
        today,
        week,
        agents: busiest(agents, |line| (line.week, line.today)),
        projects: busiest(projects, |line| (line.week, line.today)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    const NOON: u64 = 1_760_000_000_000;

    fn claude(id: &str, model: &str, stamp: &str, input: u64, output: u64, read: u64, write: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{stamp}","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":{read},"cache_creation_input_tokens":{write}}}}}}}"#
        )
    }

    fn codex_context(model: &str) -> String {
        format!(r#"{{"type":"turn_context","payload":{{"model":"{model}"}}}}"#)
    }

    fn codex_total(stamp: &str, input: u64, cached: u64, output: u64) -> String {
        format!(
            r#"{{"timestamp":"{stamp}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output}}}}}}}}}"#
        )
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orkai-tokens-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn append(path: &Path, text: &str) {
        let mut file = fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn claude_usage_is_summed_per_model_and_dedupes_a_message_written_twice() {
        let dir = scratch("claude");
        let path = dir.join("s.jsonl");
        let lines = [
            claude("m1", "claude-opus", "2025-10-09T08:53:20Z", 10, 5, 100, 20),
            claude("m1", "claude-opus", "2025-10-09T08:53:21Z", 10, 9, 100, 20),
            claude("m2", "claude-sonnet", "2025-10-09T08:54:00Z", 1, 2, 3, 4),
            r#"{"type":"user","message":{"content":"hi"}}"#.to_string(),
            claude("s", "<synthetic>", "2025-10-09T08:55:00Z", 99, 99, 99, 99),
        ];
        fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        let mut tokens = Tokens::default();
        assert!(tokens.advance(AgentKind::Claude, &path, NOON));
        assert_eq!(tokens.total, Counts { input: 11, output: 11, cache_read: 103, cache_write: 24 });
        assert_eq!(tokens.models["claude-opus"], Counts { input: 10, output: 9, cache_read: 100, cache_write: 20 });
        assert_eq!(tokens.models["claude-sonnet"], Counts { input: 1, output: 2, cache_read: 3, cache_write: 4 });
        assert_eq!(tokens.total.fresh(), 46);
        assert!(!tokens.advance(AgentKind::Claude, &path, NOON), "nothing new, nothing changed");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn it_reads_only_what_was_appended_and_waits_for_the_end_of_a_partial_line() {
        let dir = scratch("incremental");
        let path = dir.join("s.jsonl");
        let first = claude("a", "m", "2025-10-09T08:53:20Z", 1, 1, 0, 0);
        let second = claude("b", "m", "2025-10-09T08:54:20Z", 2, 2, 0, 0);
        fs::write(&path, format!("{first}\n{}", &second[..40])).unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 1);
        assert_eq!(tokens.offset, first.len() as u64 + 1, "the offset stops at the last complete line");
        append(&path, &format!("{}\n", &second[40..]));
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total, Counts { input: 3, output: 3, cache_read: 0, cache_write: 0 });
        assert_eq!(tokens.offset, fs::metadata(&path).unwrap().len());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_truncated_or_replaced_file_is_read_again_from_the_start_and_adds_to_the_totals() {
        let dir = scratch("rotated");
        let path = dir.join("s.jsonl");
        fs::write(
            &path,
            format!(
                "{}\n{}\n",
                claude("a", "m", "2025-10-09T08:53:20Z", 5, 5, 0, 0),
                claude("b", "m", "2025-10-09T08:54:20Z", 5, 5, 0, 0)
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 10);
        fs::write(&path, format!("{}\n", claude("c", "m", "2025-10-09T08:55:20Z", 1, 1, 0, 0))).unwrap();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 11);
        let other = dir.join("other.jsonl");
        fs::write(&other, format!("{}\n", claude("d", "m", "2025-10-09T08:56:20Z", 2, 2, 0, 0))).unwrap();
        tokens.advance(AgentKind::Claude, &other, NOON);
        assert_eq!(tokens.total.input, 13, "a new file starts at its own beginning");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_longer_than_a_chunk_is_skipped_without_stalling_the_reader() {
        let dir = scratch("huge");
        let path = dir.join("s.jsonl");
        let mut text = "x".repeat(CHUNK_BYTES + 10);
        text.push('\n');
        text.push_str(&claude("a", "m", "2025-10-09T08:53:20Z", 4, 1, 0, 0));
        text.push('\n');
        fs::write(&path, text).unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 4);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn codex_totals_become_deltas_with_the_model_of_the_turn_and_survive_a_reset() {
        let dir = scratch("codex");
        let path = dir.join("rollout.jsonl");
        let lines = [
            codex_context("gpt-5"),
            r#"{"type":"event_msg","payload":{"type":"token_count","info":null}}"#.to_string(),
            codex_total("2025-10-09T08:53:20Z", 100, 60, 10),
            codex_total("2025-10-09T08:54:20Z", 250, 160, 30),
            codex_total("2025-10-09T08:55:20Z", 20, 0, 5),
        ];
        fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Codex, &path, NOON);
        assert_eq!(tokens.total, Counts { input: 90 + 20, output: 30 + 5, cache_read: 160, cache_write: 0 });
        assert_eq!(tokens.models["gpt-5"], tokens.total);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn usage_lands_in_the_bucket_of_its_own_timestamp_and_old_buckets_are_dropped() {
        let dir = scratch("buckets");
        let path = dir.join("s.jsonl");
        let at = rfc3339_to_ms("2025-10-09T08:53:20Z").unwrap();
        let old = rfc3339_to_ms("2025-09-01T08:53:20Z").unwrap();
        fs::write(
            &path,
            format!(
                "{}\n{}\n",
                claude("a", "m", "2025-10-09T08:53:20Z", 7, 3, 0, 0),
                claude("b", "m", "2025-09-01T08:53:20Z", 9, 0, 0, 0)
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, at + 60_000);
        assert_eq!(tokens.buckets.len(), 1);
        assert_eq!(tokens.fresh_since(at), 10);
        assert_eq!(tokens.fresh_since(at + BUCKET_MS), 0);
        assert_eq!(tokens.fresh_since(old), 10);
        assert_eq!(tokens.total.input, 16, "the totals keep what the buckets forget");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_state_survives_a_save_and_a_reload() {
        let dir = scratch("saved");
        let path = dir.join("s.jsonl");
        fs::write(&path, format!("{}\n", claude("a", "m", "2025-10-09T08:53:20Z", 7, 3, 1, 2))).unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        let mut back: Tokens = serde_json::from_str(&serde_json::to_string(&tokens).unwrap()).unwrap();
        assert_eq!((back.total, back.offset, &back.buckets), (tokens.total, tokens.offset, &tokens.buckets));
        assert!(!back.has_state(), "the record alone does not carry the dedupe memory");
        let sidecar = dir.join("tokens.state");
        crate::fsutil::write_json_atomic(&sidecar, &tokens.state()).unwrap();
        back.restore(crate::fsutil::read_json(&sidecar).unwrap());
        assert_eq!(back, tokens);
        append(&path, &format!("{}\n", claude("a", "m", "2025-10-09T08:53:21Z", 7, 4, 1, 2)));
        back.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(back.total.output, 4, "the dedupe memory came back with it");
        assert_eq!(serde_json::from_str::<Tokens>("{}").unwrap(), Tokens::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_old_record_with_the_ids_inside_loads_and_writes_them_no_more() {
        let dir = scratch("migrate");
        let path = dir.join("s.jsonl");
        fs::write(&path, format!("{}\n", claude("a", "m", "2025-10-09T08:53:20Z", 7, 3, 1, 2))).unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        let mut old = serde_json::to_value(&tokens).unwrap();
        old["carry"] = serde_json::to_value(&tokens.carry).unwrap();
        old["anchor"] = serde_json::to_value(tokens.anchor).unwrap();
        let mut loaded: Tokens = serde_json::from_value(old).unwrap();
        assert_eq!(loaded, tokens, "the ids of an old record are still read");
        append(&path, &format!("{}\n", claude("a", "m", "2025-10-09T08:53:21Z", 7, 4, 1, 2)));
        loaded.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(loaded.total.output, 4);
        let written = serde_json::to_value(&loaded).unwrap();
        assert!(written.get("carry").is_none() && written.get("anchor").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_record_stays_small_after_hundreds_of_messages() {
        let dir = scratch("small");
        let path = dir.join("s.jsonl");
        let lines: Vec<String> =
            (0..300).map(|n| claude(&format!("msg_{n:024}"), "m", "2025-10-09T08:53:20Z", 1, 1, 0, 0)).collect();
        fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.carry.recent.len(), RECENT_MESSAGES);
        let record = serde_json::to_string(&tokens).unwrap();
        assert!(record.len() < 1_000, "{} bytes", record.len());
        assert!(serde_json::to_string(&tokens.state()).unwrap().len() > record.len());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn locating_the_log_follows_the_agent_kind() {
        let dir = scratch("locate");
        let claude_home = dir.join("claude");
        let project = claude_home.join("projects").join("any");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("abc-1.jsonl"), "").unwrap();
        let found = locate(AgentKind::Claude, Path::new("/w"), "abc-1", 0, Some(&claude_home), None);
        assert_eq!(found, Some(project.join("abc-1.jsonl")));
        assert_eq!(locate(AgentKind::Claude, Path::new("/w"), "nope", 0, Some(&claude_home), None), None);
        for kind in [AgentKind::Grok, AgentKind::Kimi, AgentKind::Cursor, AgentKind::Kiro, AgentKind::Terminal] {
            assert!(!supports(kind) && !reports_tokens(kind));
            assert_eq!(locate(kind, Path::new("/w"), "abc-1", 0, Some(&claude_home), Some(&claude_home)), None);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    fn qwen_record(
        uuid: &str,
        model: &str,
        stamp: &str,
        prompt: u64,
        cached: u64,
        candidates: u64,
        total: u64,
    ) -> String {
        format!(
            r#"{{"uuid":"{uuid}","sessionId":"s","timestamp":"{stamp}","type":"assistant","model":"{model}","usageMetadata":{{"promptTokenCount":{prompt},"cachedContentTokenCount":{cached},"candidatesTokenCount":{candidates},"totalTokenCount":{total}}}}}"#
        )
    }

    fn pi_record(id: &str, role: &str, model: &str, stamp: &str, counts: Counts) -> String {
        let Counts { input, output, cache_read: read, cache_write: write } = counts;
        format!(
            r#"{{"type":"message","id":"{id}","timestamp":"{stamp}","message":{{"role":"{role}","model":"{model}","usage":{{"input":{input},"output":{output},"cacheRead":{read},"cacheWrite":{write},"totalTokens":0}}}}}}"#
        )
    }

    #[test]
    fn qwen_usage_takes_the_cache_out_of_the_prompt_and_counts_only_the_new_lines_after_a_restart() {
        let dir = scratch("qwen");
        let path = dir.join("s.jsonl");
        let lines = [
            r#"{"uuid":"u","type":"user","message":{"parts":[]}}"#.to_string(),
            qwen_record("a", "qwen3-coder", "2025-10-09T08:53:20Z", 100, 60, 10, 130),
            qwen_record("b", "qwen3-coder", "2025-10-09T08:54:20Z", 50, 0, 5, 55),
        ];
        fs::write(
            &path,
            format!(
                "{}
",
                lines.join(
                    "
"
                )
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        let mut spent = Vec::new();
        assert!(tokens.advance_recording(AgentKind::Qwen, &path, NOON, &mut spent));
        assert_eq!(tokens.total, Counts { input: 40 + 50, output: 30 + 5, cache_read: 60, cache_write: 0 });
        assert_eq!(tokens.models["qwen3-coder"], tokens.total);
        assert_eq!(spent.len(), 2);
        let mut back = Tokens::default();
        back.restore(tokens.state());
        back.file = tokens.file.clone();
        back.offset = tokens.offset;
        append(
            &path,
            &format!(
                "{}
",
                qwen_record("c", "qwen3-coder", "2025-10-09T08:55:20Z", 10, 0, 2, 12)
            ),
        );
        let mut more = Vec::new();
        assert!(back.advance_recording(AgentKind::Qwen, &path, NOON, &mut more));
        assert_eq!(
            more.iter().map(|spent| spent.counts).collect::<Vec<_>>(),
            [Counts { input: 10, output: 2, cache_read: 0, cache_write: 0 }]
        );
        let mut again = Tokens::default();
        let mut replay = Vec::new();
        again.advance_recording(AgentKind::Qwen, &path, NOON, &mut replay);
        let keys: Vec<&String> = spent.iter().chain(&more).map(|spent| &spent.key).collect();
        assert!(replay.iter().all(|spent| keys.contains(&&spent.key)), "the same lines give the same keys");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pi_usage_counts_assistant_messages_with_their_own_cache_fields_and_nothing_else() {
        let dir = scratch("pi");
        let path = dir.join("2025-10-09T08-53-20-000Z_abc-1.jsonl");
        let lines = [
            r#"{"type":"session","id":"abc-1","timestamp":"2025-10-09T08:53:20Z","cwd":"/w"}"#.to_string(),
            pi_record(
                "m1",
                "user",
                "",
                "2025-10-09T08:53:21Z",
                Counts { input: 99, output: 99, cache_read: 99, cache_write: 99 },
            ),
            pi_record(
                "m2",
                "assistant",
                "gpt-x",
                "2025-10-09T08:53:30Z",
                Counts { input: 10, output: 5, cache_read: 100, cache_write: 20 },
            ),
            pi_record(
                "m3",
                "assistant",
                "gpt-x",
                "2025-10-09T08:54:30Z",
                Counts { input: 1, output: 2, cache_read: 3, cache_write: 4 },
            ),
        ];
        fs::write(
            &path,
            format!(
                "{}
",
                lines.join(
                    "
"
                )
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        let mut spent = Vec::new();
        assert!(tokens.advance_recording(AgentKind::Pi, &path, NOON, &mut spent));
        assert_eq!(tokens.total, Counts { input: 11, output: 7, cache_read: 103, cache_write: 24 });
        assert_eq!(tokens.models["gpt-x"], tokens.total);
        append(
            &path,
            &format!(
                "{}
",
                pi_record(
                    "m4",
                    "assistant",
                    "gpt-x",
                    "2025-10-09T08:55:30Z",
                    Counts { input: 2, output: 2, cache_read: 0, cache_write: 0 }
                )
            ),
        );
        let mut more = Vec::new();
        assert!(tokens.advance_recording(AgentKind::Pi, &path, NOON, &mut more));
        assert_eq!(more.len(), 1);
        assert_eq!(tokens.total.input, 13);
        let mut restored = Tokens::default();
        restored.restore(tokens.state());
        restored.file = tokens.file.clone();
        restored.offset = tokens.offset;
        assert!(
            !restored.advance_recording(AgentKind::Pi, &path, NOON, &mut Vec::new()),
            "nothing new after a restart"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_session_files_of_qwen_and_pi_are_found_by_their_session_id() {
        let dir = scratch("sessions");
        let chats = dir.join("qwen").join("projects").join("any").join("chats");
        let pi = dir.join("pi").join("--w--");
        fs::create_dir_all(&chats).unwrap();
        fs::create_dir_all(&pi).unwrap();
        fs::write(chats.join("abc-1.jsonl"), "").unwrap();
        fs::write(pi.join("2025-10-09T08-53-20-000Z_abc-2.jsonl"), "").unwrap();
        assert_eq!(qwen_transcript(&dir.join("qwen"), "abc-1"), Some(chats.join("abc-1.jsonl")));
        assert_eq!(qwen_transcript(&dir.join("qwen"), "abc-2"), None);
        assert_eq!(qwen_transcript(&dir.join("qwen"), "../abc-1"), None);
        assert_eq!(pi_transcript(&dir.join("pi"), "abc-2"), Some(pi.join("2025-10-09T08-53-20-000Z_abc-2.jsonl")));
        assert_eq!(pi_transcript(&dir.join("pi"), "abc-1"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn codex_input_does_not_count_the_cached_tokens_twice() {
        let dir = scratch("codex-cache");
        let path = dir.join("rollout.jsonl");
        let lines = [codex_context("gpt-5"), codex_total("2025-10-09T08:53:20Z", 100, 60, 10)];
        fs::write(
            &path,
            format!(
                "{}
",
                lines.join(
                    "
"
                )
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Codex, &path, NOON);
        assert_eq!(tokens.total, Counts { input: 40, output: 10, cache_read: 60, cache_write: 0 });
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_plan_share_splits_the_used_percent_by_what_was_observed() {
        assert_eq!(plan_share(40.0, 30, 100), Some(12));
        assert_eq!(plan_share(40.0, 100, 100), Some(40));
        assert_eq!(plan_share(40.0, 0, 100), None);
        assert_eq!(plan_share(40.0, 10, 0), None);
        assert_eq!(plan_share(0.0, 10, 10), None);
        assert_eq!(plan_share(250.0, 10, 10), Some(100));
    }

    fn with_buckets(entries: &[(u64, u64)]) -> Tokens {
        let mut tokens = Tokens::default();
        tokens.total.input = 1;
        tokens.buckets = entries.iter().copied().collect();
        tokens
    }

    #[test]
    fn the_breakdown_groups_by_agent_and_project_for_today_and_the_week() {
        let now = 1_760_000_000_000 + 12 * 3_600_000;
        let day_start = now - now % DAY_MS;
        let bucket = |ms: u64| ms / BUCKET_MS;
        let busy = with_buckets(&[(bucket(day_start + 1_000), 100), (bucket(day_start - 2 * DAY_MS), 40)]);
        let calm = with_buckets(&[(bucket(day_start + 2_000), 5)]);
        let old = with_buckets(&[(bucket(day_start - 9 * DAY_MS), 70)]);
        let shell = with_buckets(&[(bucket(day_start + 3_000), 500)]);
        let sources = [
            Source { id: 1, name: "a", kind: AgentKind::Claude, project: "octo", tokens: &busy },
            Source { id: 2, name: "b", kind: AgentKind::Codex, project: "octo", tokens: &calm },
            Source { id: 3, name: "c", kind: AgentKind::Claude, project: "site", tokens: &old },
            Source { id: 4, name: "d", kind: AgentKind::Terminal, project: "site", tokens: &shell },
        ];
        let found = breakdown(&sources, now, 0);
        assert_eq!((found.today, found.week), (105, 145));
        assert_eq!(
            found.agents.iter().map(|line| (line.id, line.today, line.week)).collect::<Vec<_>>(),
            [(1, 100, 140), (2, 5, 5)]
        );
        assert_eq!(found.projects, [ProjectUse { project: "octo".into(), today: 105, week: 145 }]);
    }

    #[test]
    fn the_breakdown_is_bounded() {
        let busy = with_buckets(&[(NOON / BUCKET_MS, 1)]);
        let names: Vec<String> = (0..MAX_LINES + 20).map(|n| format!("p{n}")).collect();
        let sources: Vec<Source> = names
            .iter()
            .enumerate()
            .map(|(n, name)| Source { id: n as u32, name, kind: AgentKind::Claude, project: name, tokens: &busy })
            .collect();
        let found = breakdown(&sources, NOON, 0);
        assert_eq!((found.agents.len(), found.projects.len()), (MAX_LINES, MAX_LINES));
    }

    #[test]
    fn a_message_written_again_after_others_is_still_counted_once() {
        let dir = scratch("interleaved");
        let path = dir.join("s.jsonl");
        let lines = [
            claude("m1", "m", "2025-10-09T08:53:20Z", 10, 5, 0, 0),
            claude("side", "m", "2025-10-09T08:53:21Z", 3, 3, 0, 0),
            claude("m1", "m", "2025-10-09T08:53:22Z", 10, 9, 0, 0),
        ];
        fs::write(
            &path,
            format!(
                "{}
",
                lines.join(
                    "
"
                )
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total, Counts { input: 13, output: 12, cache_read: 0, cache_write: 0 });
        let many: Vec<String> = (0..RECENT_MESSAGES + 40)
            .map(|n| claude(&format!("x{n}"), "m", "2025-10-09T08:54:00Z", 1, 0, 0, 0))
            .collect();
        append(
            &path,
            &format!(
                "{}
",
                many.join(
                    "
"
                )
            ),
        );
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.carry.recent.len(), RECENT_MESSAGES, "the memory of message ids is bounded");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_replaced_file_that_is_larger_is_noticed_by_its_beginning() {
        let dir = scratch("replaced");
        let path = dir.join("s.jsonl");
        let first = claude("a", "m", "2025-10-09T08:53:20Z", 5, 5, 0, 0);
        fs::write(
            &path,
            format!(
                "{first}
"
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 5);
        let again = [
            claude("z", "m", "2025-10-09T08:55:00Z", 7, 0, 0, 0),
            claude("y", "m", "2025-10-09T08:56:00Z", 8, 0, 0, 0),
            claude("x", "m", "2025-10-09T08:57:00Z", 9, 0, 0, 0),
        ];
        let text = format!(
            "{}
",
            again.join(
                "
"
            )
        );
        assert!(text.len() > first.len() + 1);
        fs::write(&path, &text).unwrap();
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 5 + 24, "the new content is read whole, not from the old offset");
        append(
            &path,
            &format!(
                "{}
",
                claude("w", "m", "2025-10-09T08:58:00Z", 1, 0, 0, 0)
            ),
        );
        tokens.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(tokens.total.input, 5 + 25, "a file that only grew is not read again");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_state_saved_before_the_head_was_kept_loads_and_keeps_counting() {
        let dir = scratch("legacy");
        let path = dir.join("s.jsonl");
        fs::write(
            &path,
            format!(
                "{}
",
                claude("a", "m", "2025-10-09T08:53:20Z", 7, 3, 0, 0)
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        let mut value = serde_json::to_value(&tokens).unwrap();
        value.as_object_mut().unwrap().remove("anchor");
        let mut old: Tokens = serde_json::from_value(value).unwrap();
        append(
            &path,
            &format!(
                "{}
",
                claude("b", "m", "2025-10-09T08:54:20Z", 1, 1, 0, 0)
            ),
        );
        old.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(old.total.input, 8, "no anchor yet means no reason to start over");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_log_of_the_current_conversation_is_followed_when_the_conversation_changes() {
        let dir = scratch("follow");
        let old = dir.join("session-one.jsonl");
        let new = dir.join("session-two.jsonl");
        fs::write(&old, "").unwrap();
        fs::write(&new, "").unwrap();
        let tokens = Tokens { file: Some(old.to_string_lossy().into_owned()), ..Tokens::default() };
        assert_eq!(known_file(&tokens, "session-one"), Some(old));
        assert_eq!(known_file(&tokens, "session-two"), None, "the file of another conversation is not the one");
        assert_eq!(known_file(&Tokens::default(), "session-one"), None);
        let mut moved = tokens.clone();
        moved.advance(AgentKind::Claude, &new, NOON);
        assert_eq!(moved.file.as_deref(), Some(new.to_string_lossy().as_ref()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_overview_carries_the_totals_and_the_top_model_and_the_breakdown_the_models() {
        let dir = scratch("view");
        let path = dir.join("s.jsonl");
        let lines = [
            claude("a", "claude-opus", "2025-10-09T08:53:20Z", 10, 100, 0, 0),
            claude("b", "claude-sonnet", "2025-10-09T08:54:20Z", 1, 1, 0, 0),
        ];
        fs::write(
            &path,
            format!(
                "{}
",
                lines.join(
                    "
"
                )
            ),
        )
        .unwrap();
        let mut tokens = Tokens::default();
        tokens.advance(AgentKind::Claude, &path, NOON);
        let view = tokens.view();
        assert_eq!(view.model.as_deref(), Some("claude-opus"));
        assert_eq!(view.total, tokens.total);
        let sent = serde_json::to_value(&view).unwrap();
        assert!(sent.get("models").is_none(), "the per-model detail is not in the overview");
        assert_eq!(Tokens::default().view().model, None);
        let sources = [Source { id: 1, name: "a", kind: AgentKind::Claude, project: "p", tokens: &tokens }];
        let found = breakdown(&sources, rfc3339_to_ms("2025-10-09T09:00:00Z").unwrap(), 0);
        assert_eq!(found.agents[0].models.len(), 2, "asked for on demand");
        fs::remove_dir_all(dir).unwrap();
    }
}
