use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat::claude_transcript;
use crate::launch::recent_codex_rollouts;
use crate::model::{AgentId, AgentKind};
use crate::util::{day_of, rfc3339_to_ms};

pub const BUCKET_MS: u64 = 30 * 60 * 1_000;
pub const SESSION_WINDOW_MS: u64 = 5 * 60 * 60 * 1_000;
pub const MAX_LINES: usize = 50;
const DAY_MS: u64 = 86_400_000;
const WEEK_DAYS: u64 = 7;
const RETAIN_BUCKETS: u64 = (WEEK_DAYS + 1) * DAY_MS / BUCKET_MS;
const MAX_MODELS: usize = 8;
const CHUNK_BYTES: usize = 1024 * 1024;
const MAX_TICK_BYTES: usize = 8 * CHUNK_BYTES;
const CLAUDE_USAGE_KEY: &str = "\"usage\"";
const CODEX_TOKEN_EVENT: &str = "token_count";
const CODEX_TURN_CONTEXT: &str = "turn_context";
const CODEX_SESSION_SUFFIX: &str = ".jsonl";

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

    fn add(&mut self, other: &Counts) {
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

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Carry {
    id: String,
    model: String,
    seen: Counts,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Tokens {
    pub file: Option<String>,
    pub offset: u64,
    pub total: Counts,
    pub models: BTreeMap<String, Counts>,
    pub buckets: BTreeMap<u64, u64>,
    carry: Carry,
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
    pub models: Vec<ModelUse>,
    #[serde(default)]
    pub plan_share: Option<u8>,
}

pub fn supports(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Claude | AgentKind::Codex)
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
        _ => None,
    }
}

fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

impl Tokens {
    pub fn is_empty(&self) -> bool {
        self.total.is_zero()
    }

    pub fn fresh_since(&self, from_ms: u64) -> u64 {
        self.buckets.range(from_ms / BUCKET_MS..).fold(0u64, |sum, (_, tokens)| sum.saturating_add(*tokens))
    }

    pub fn view(&self) -> TokenView {
        TokenView {
            total: self.total,
            models: self
                .models
                .iter()
                .map(|(model, counts)| ModelUse { model: model.clone(), counts: *counts })
                .collect(),
            plan_share: None,
        }
    }

    pub fn advance(&mut self, kind: AgentKind, path: &Path, now: u64) -> bool {
        let before = (self.offset, self.file.clone());
        let name = path.to_string_lossy().into_owned();
        if self.file.as_deref() != Some(name.as_str()) {
            self.file = Some(name);
            self.offset = 0;
            self.carry = Carry::default();
        }
        let Ok(mut file) = File::open(path) else { return false };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else { return false };
        if len < self.offset {
            self.offset = 0;
            self.carry = Carry::default();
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
                    AgentKind::Claude => self.claude_line(&text, now),
                    AgentKind::Codex => self.codex_line(&text, now),
                    _ => {}
                }
            }
            self.offset += (end + 1) as u64;
        }
        let floor = (now / BUCKET_MS).saturating_sub(RETAIN_BUCKETS);
        self.buckets = self.buckets.split_off(&floor);
        before != (self.offset, self.file.clone())
    }

    fn claude_line(&mut self, line: &str, now: u64) {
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
        let repeated = !id.is_empty() && id == self.carry.id;
        let delta = if repeated { seen.since(&self.carry.seen) } else { seen };
        self.carry = Carry { id: id.to_string(), model: model.to_string(), seen };
        self.record(model, &delta, stamp(&entry, now));
    }

    fn codex_line(&mut self, line: &str, now: u64) {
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
        self.record(&model, &delta, stamp(&entry, now));
    }

    fn record(&mut self, model: &str, delta: &Counts, at: u64) {
        if delta.is_zero() {
            return;
        }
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
        assert_eq!(back, tokens);
        append(&path, &format!("{}\n", claude("a", "m", "2025-10-09T08:53:21Z", 7, 4, 1, 2)));
        back.advance(AgentKind::Claude, &path, NOON);
        assert_eq!(back.total.output, 4, "the dedupe memory came back with it");
        assert_eq!(serde_json::from_str::<Tokens>("{}").unwrap(), Tokens::default());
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
        for kind in [AgentKind::Qwen, AgentKind::Pi, AgentKind::Cursor, AgentKind::Terminal] {
            assert!(!supports(kind));
            assert_eq!(locate(kind, Path::new("/w"), "abc-1", 0, Some(&claude_home), Some(&claude_home)), None);
        }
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
}
