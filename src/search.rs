use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat;
use crate::model::{AgentId, AgentKind};

pub const MAX_HITS: usize = 50;
pub const MAX_PER_AGENT: usize = 3;
pub const SNIPPET_CHARS: usize = 160;
pub const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_QUERY_CHARS: usize = 200;
pub const MAX_WORDS: usize = 8;
const SNIPPET_LEAD_CHARS: usize = 40;
const ELLIPSIS: char = '…';
const CODEX_MESSAGE: &str = "\"type\":\"message\"";
const CODEX_RECORD: &str = "response_item";
const CODEX_INSTRUCTIONS: &str = "# AGENTS.md instructions";
const WRAPPED: char = '<';
const USER_ROLE: &str = "user";
const ASSISTANT_ROLE: &str = "assistant";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Want {
    #[default]
    Hits,
    Agents,
}

impl Want {
    pub fn per_agent(self) -> usize {
        match self {
            Want::Hits => MAX_PER_AGENT,
            Want::Agents => 1,
        }
    }

    pub fn slot(self) -> usize {
        match self {
            Want::Hits => 0,
            Want::Agents => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Scrollback,
    Log,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub agent: AgentId,
    pub source: Origin,
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub hits: Vec<Hit>,
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub agent: AgentId,
    pub kind: AgentKind,
    pub log: Option<PathBuf>,
}

pub type Screens = HashMap<AgentId, Vec<String>>;

fn fold(text: &str) -> String {
    text.chars().map(|char| char.to_lowercase().next().unwrap_or(char)).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    words: Vec<String>,
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let clipped: String = text.chars().take(MAX_QUERY_CHARS).collect();
        let mut words: Vec<String> = Vec::new();
        for word in fold(&clipped).split_whitespace() {
            if words.len() == MAX_WORDS {
                break;
            }
            if !words.iter().any(|known| known == word) {
                words.push(word.to_string());
            }
        }
        Self { words }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    fn first_match(&self, text: &str) -> Option<usize> {
        let folded = fold(text);
        let mut first: Option<usize> = None;
        for word in &self.words {
            let at = folded.find(word.as_str())?;
            first = Some(first.map_or(at, |known| known.min(at)));
        }
        first.map(|byte| folded[..byte].chars().count())
    }

    fn snippet(&self, text: &str) -> Option<String> {
        let at = self.first_match(text)?;
        let start = at.saturating_sub(SNIPPET_LEAD_CHARS);
        let body: String = text
            .chars()
            .skip(start)
            .take(SNIPPET_CHARS)
            .map(|char| if char.is_control() { ' ' } else { char })
            .collect();
        let more = text.chars().nth(start + SNIPPET_CHARS).is_some();
        let mut snippet = String::new();
        if start > 0 {
            snippet.push(ELLIPSIS);
        }
        snippet.push_str(body.trim());
        if more {
            snippet.push(ELLIPSIS);
        }
        Some(snippet)
    }
}

fn codex_texts(line: &str) -> Vec<String> {
    if !line.contains(CODEX_MESSAGE) {
        return Vec::new();
    }
    let Ok(record) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    if record.get("type").and_then(Value::as_str) != Some(CODEX_RECORD) {
        return Vec::new();
    }
    let Some(payload) = record.get("payload") else { return Vec::new() };
    let role = payload.get("role").and_then(Value::as_str);
    if !matches!(role, Some(USER_ROLE | ASSISTANT_ROLE)) {
        return Vec::new();
    }
    let Some(Value::Array(blocks)) = payload.get("content") else { return Vec::new() };
    blocks
        .iter()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .filter(|text| role != Some(USER_ROLE) || !(text.starts_with(WRAPPED) || text.starts_with(CODEX_INSTRUCTIONS)))
        .map(str::to_string)
        .collect()
}

fn spoken(kind: AgentKind, line: &str) -> Vec<String> {
    match kind {
        AgentKind::Claude => chat::spoken_texts(line),
        AgentKind::Codex => codex_texts(line),
        _ => Vec::new(),
    }
}

struct Scan<'a> {
    query: &'a Query,
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
    cut: Cell<bool>,
}

impl Scan<'_> {
    fn stopped(&self) -> bool {
        let stop = self.cut.get() || Instant::now() >= self.deadline || (self.cancelled)();
        if stop {
            self.cut.set(true);
        }
        stop
    }

    fn screen(&self, agent: AgentId, lines: &[String], room: usize) -> Vec<Hit> {
        let mut hits: Vec<Hit> = Vec::new();
        for (at, line) in lines.iter().enumerate().rev() {
            if hits.len() == room || self.stopped() {
                break;
            }
            let Some(snippet) = self.query.snippet(line) else { continue };
            if hits.iter().all(|hit| hit.snippet != snippet) {
                hits.push(Hit { agent, source: Origin::Scrollback, snippet, line: Some(at as u64) });
            }
        }
        hits
    }

    fn log(&self, target: &Target, room: usize, known: &[Hit]) -> Vec<Hit> {
        let Some(path) = target.log.as_ref().filter(|_| room > 0) else { return Vec::new() };
        let Ok(file) = File::open(path) else { return Vec::new() };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else { return Vec::new() };
        let start = len.saturating_sub(MAX_LOG_BYTES);
        let mut reader = BufReader::new(file);
        if reader.seek(SeekFrom::Start(start)).is_err() {
            return Vec::new();
        }
        let mut reader = reader.take(len - start);
        let mut raw: Vec<u8> = Vec::new();
        if start > 0 && reader.read_until(b'\n', &mut raw).is_err() {
            return Vec::new();
        }
        let mut found: VecDeque<String> = VecDeque::new();
        while !self.stopped() {
            raw.clear();
            if !matches!(reader.read_until(b'\n', &mut raw), Ok(read) if read > 0) {
                break;
            }
            let line = String::from_utf8_lossy(&raw);
            for text in spoken(target.kind, &line) {
                let Some(snippet) = self.query.snippet(&text) else { continue };
                if known.iter().any(|hit| hit.snippet == snippet) || found.contains(&snippet) {
                    continue;
                }
                found.push_back(snippet);
                if found.len() > room {
                    found.pop_front();
                }
            }
        }
        found
            .into_iter()
            .rev()
            .map(|snippet| Hit { agent: target.agent, source: Origin::Log, snippet, line: None })
            .collect()
    }
}

pub fn run(
    text: &str,
    per_agent: usize,
    targets: &[Target],
    screens: &Screens,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Outcome {
    let query = Query::parse(text);
    if query.is_empty() {
        return Outcome::default();
    }
    let scan = Scan { query: &query, deadline, cancelled, cut: Cell::new(false) };
    let per_agent = per_agent.clamp(1, MAX_PER_AGENT);
    let mut hits: Vec<Hit> = Vec::new();
    for target in targets {
        if hits.len() >= MAX_HITS || scan.stopped() {
            break;
        }
        if let Some(lines) = screens.get(&target.agent) {
            hits.extend(scan.screen(target.agent, lines, per_agent.min(MAX_HITS - hits.len())));
        }
    }
    for target in targets {
        if hits.len() >= MAX_HITS || scan.stopped() {
            break;
        }
        let own: Vec<Hit> = hits.iter().filter(|hit| hit.agent == target.agent).cloned().collect();
        let room = per_agent.saturating_sub(own.len()).min(MAX_HITS - hits.len());
        let found = scan.log(target, room, &own);
        hits.extend(found);
    }
    let truncated = scan.cut.get() || hits.len() >= MAX_HITS;
    Outcome { hits, truncated }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("orkai-search-{tag}-{}-{}", std::process::id(), crate::util::now_ms()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    fn never() -> bool {
        false
    }

    fn screen(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    fn claude_user(text: &str) -> String {
        format!("{}\n", serde_json::json!({ "type": "user", "message": { "role": "user", "content": text } }))
    }

    fn claude_says(text: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": text }] } })
        )
    }

    fn claude_tool(output: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "t", "content": output }] } })
        )
    }

    fn codex(role: &str, kind: &str, text: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({ "timestamp": "t", "type": "response_item", "payload": { "type": "message", "role": role, "content": [{ "type": kind, "text": text }] } })
        )
    }

    fn log(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn target(agent: AgentId, kind: AgentKind, log: Option<PathBuf>) -> Target {
        Target { agent, kind, log }
    }

    fn screens(entries: &[(AgentId, &[&str])]) -> Screens {
        entries.iter().map(|(agent, lines)| (*agent, screen(lines))).collect()
    }

    fn snippets(outcome: &Outcome) -> Vec<&str> {
        outcome.hits.iter().map(|hit| hit.snippet.as_str()).collect()
    }

    #[test]
    fn the_scrollback_of_an_agent_is_searched_newest_first_with_the_line_to_open() {
        let lines = ["$ stripe listen", "ready", "Stripe webhook signed", "idle", "wrote the STRIPE client"];
        let found =
            run("stripe", 3, &[target(1, AgentKind::Terminal, None)], &screens(&[(1, &lines)]), later(), &never);
        assert_eq!(snippets(&found), ["wrote the STRIPE client", "Stripe webhook signed", "$ stripe listen"]);
        assert_eq!(found.hits.iter().map(|hit| hit.line).collect::<Vec<_>>(), [Some(4), Some(2), Some(0)]);
        assert!(found.hits.iter().all(|hit| hit.source == Origin::Scrollback && hit.agent == 1));
        assert!(!found.truncated);
    }

    #[test]
    fn every_word_must_be_on_the_same_line_and_case_is_ignored_beyond_ascii() {
        let lines = ["stripe is here", "the webhook is there", "Stripe WEBHOOK retried", "Ação de cobrança ÇÃO"];
        let on = |text: &str| {
            snippets(&run(text, 3, &[target(1, AgentKind::Terminal, None)], &screens(&[(1, &lines)]), later(), &never))
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(on("stripe webhook"), ["Stripe WEBHOOK retried"]);
        assert_eq!(on("  WEBHOOK   stripe "), ["Stripe WEBHOOK retried"]);
        assert_eq!(on("ação"), ["Ação de cobrança ÇÃO"]);
        assert_eq!(on("çÃo"), ["Ação de cobrança ÇÃO"]);
        assert!(on("stripe nowhere").is_empty());
        assert!(on("   ").is_empty());
    }

    #[test]
    fn a_match_is_cut_around_to_a_short_snippet_with_marks_for_what_was_left_out() {
        let long = format!("{} needle {}", "a".repeat(300), "b".repeat(300));
        let found = run(
            "needle",
            3,
            &[target(1, AgentKind::Terminal, None)],
            &screens(&[(1, &[long.as_str()])]),
            later(),
            &never,
        );
        let snippet = &found.hits[0].snippet;
        assert!(snippet.contains("needle") && snippet.starts_with('…') && snippet.ends_with('…'), "{snippet}");
        assert!(snippet.chars().count() <= SNIPPET_CHARS + 2);
        let control = run(
            "tab",
            3,
            &[target(1, AgentKind::Terminal, None)],
            &screens(&[(1, &["a\ttab\u{1b}[0m here"])]),
            later(),
            &never,
        );
        assert_eq!(control.hits[0].snippet, "a tab [0m here");
        let short =
            run("cc", 3, &[target(1, AgentKind::Terminal, None)], &screens(&[(1, &["ààà cc"])]), later(), &never);
        assert_eq!(short.hits[0].snippet, "ààà cc", "a short line is kept whole");
    }

    #[test]
    fn the_session_log_of_claude_gives_only_what_was_said_and_typed_newest_first() {
        let dir = temp_dir("claude");
        let text = [
            claude_user("add the stripe webhook"),
            claude_tool("stripe tool output that is noise"),
            claude_says("The stripe webhook handler is in billing.rs"),
            line_of_other("stripe in a title"),
            claude_user("<system-reminder>stripe</system-reminder>"),
            claude_says("Done with stripe"),
        ]
        .concat();
        let path = log(&dir, "claude.jsonl", &text);
        let found = run("stripe", 3, &[target(7, AgentKind::Claude, Some(path))], &Screens::new(), later(), &never);
        assert_eq!(
            snippets(&found),
            ["Done with stripe", "The stripe webhook handler is in billing.rs", "add the stripe webhook"]
        );
        assert!(found.hits.iter().all(|hit| hit.source == Origin::Log && hit.line.is_none() && hit.agent == 7));
        fs::remove_dir_all(dir).unwrap();
    }

    fn line_of_other(text: &str) -> String {
        format!("{}\n", serde_json::json!({ "type": "ai-title", "aiTitle": text }))
    }

    #[test]
    fn the_session_log_of_codex_gives_the_messages_and_not_the_injected_context() {
        let dir = temp_dir("codex");
        let text = [
            codex("user", "input_text", "<environment_context>stripe</environment_context>"),
            codex("user", "input_text", "# AGENTS.md instructions for /w\nstripe rules"),
            codex("user", "input_text", "where did we touch Stripe?"),
            codex("assistant", "output_text", "In billing.rs we call Stripe"),
            codex("developer", "input_text", "stripe developer note"),
            format!("{}\n", serde_json::json!({ "type": "event_msg", "payload": { "type": "message", "role": "user", "content": [{ "text": "stripe event" }] } })),
            format!("{}\n", serde_json::json!({ "type": "response_item", "payload": { "type": "function_call", "arguments": "stripe" } })),
        ]
        .concat();
        let path = log(&dir, "rollout.jsonl", &text);
        let found = run("stripe", 3, &[target(2, AgentKind::Codex, Some(path))], &Screens::new(), later(), &never);
        assert_eq!(snippets(&found), ["In billing.rs we call Stripe", "where did we touch Stripe?"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_tail_of_a_big_log_is_read_and_a_cut_line_is_not_parsed() {
        let dir = temp_dir("tail");
        let old = claude_says("stripe from long ago");
        let filler = claude_says(&"x".repeat(1024 * 1024));
        let mut text = old.clone();
        for _ in 0..9 {
            text.push_str(&filler);
        }
        text.push_str(&claude_says("stripe from today"));
        let path = log(&dir, "big.jsonl", &text);
        assert!(fs::metadata(&path).unwrap().len() > MAX_LOG_BYTES);
        let found = run("stripe", 3, &[target(1, AgentKind::Claude, Some(path))], &Screens::new(), later(), &never);
        assert_eq!(snippets(&found), ["stripe from today"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_without_its_end_yet_or_a_missing_file_gives_nothing_and_does_not_fail() {
        let dir = temp_dir("partial");
        let mut text = claude_says("stripe is done");
        text.push_str("{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"stripe hal");
        let path = log(&dir, "partial.jsonl", &text);
        let targets = [
            target(1, AgentKind::Claude, Some(path)),
            target(2, AgentKind::Claude, Some(dir.join("missing.jsonl"))),
            target(3, AgentKind::Terminal, Some(dir.join("shell.log"))),
        ];
        let found = run("stripe", 3, &targets, &Screens::new(), later(), &never);
        assert_eq!(snippets(&found), ["stripe is done"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_scrollback_comes_first_and_the_log_fills_what_is_left_without_repeating() {
        let dir = temp_dir("order");
        let path = log(
            &dir,
            "claude.jsonl",
            &[claude_says("stripe one"), claude_says("stripe two"), claude_says("stripe three")].concat(),
        );
        let targets = [target(1, AgentKind::Claude, Some(path.clone())), target(2, AgentKind::Claude, Some(path))];
        let seen = screens(&[(2, &["stripe two", "stripe live"])]);
        let found = run("stripe", 3, &targets, &seen, later(), &never);
        let of = |agent: AgentId| {
            found
                .hits
                .iter()
                .filter(|hit| hit.agent == agent)
                .map(|hit| (hit.source, hit.snippet.as_str()))
                .collect::<Vec<_>>()
        };
        assert_eq!(found.hits[0].agent, 2, "every scrollback hit comes before any log hit");
        assert_eq!(
            of(2),
            [(Origin::Scrollback, "stripe live"), (Origin::Scrollback, "stripe two"), (Origin::Log, "stripe three")]
        );
        assert_eq!(of(1), [(Origin::Log, "stripe three"), (Origin::Log, "stripe two"), (Origin::Log, "stripe one")]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hits_are_capped_per_agent_and_in_total() {
        let many: Vec<String> = (0..20).map(|n| format!("stripe {n}")).collect();
        let lines: Vec<&str> = many.iter().map(String::as_str).collect();
        let one = run("stripe", 3, &[target(1, AgentKind::Terminal, None)], &screens(&[(1, &lines)]), later(), &never);
        assert_eq!(one.hits.len(), MAX_PER_AGENT);
        assert_eq!(snippets(&one), ["stripe 19", "stripe 18", "stripe 17"]);
        let agents =
            run("stripe", 1, &[target(1, AgentKind::Terminal, None)], &screens(&[(1, &lines)]), later(), &never);
        assert_eq!(agents.hits.len(), 1);
        let ids: Vec<AgentId> = (1..=80).collect();
        let targets: Vec<Target> = ids.iter().map(|id| target(*id, AgentKind::Terminal, None)).collect();
        let all: Screens = ids.iter().map(|id| (*id, screen(&lines))).collect();
        let total = run("stripe", 3, &targets, &all, later(), &never);
        assert_eq!(total.hits.len(), MAX_HITS);
        assert!(total.truncated);
        let only = run("stripe", 1, &targets, &all, later(), &never);
        assert_eq!(only.hits.iter().map(|hit| hit.agent).collect::<Vec<_>>(), (1..=50).collect::<Vec<_>>());
        assert_eq!(run("stripe", 99, &targets[..1], &all, later(), &never).hits.len(), MAX_PER_AGENT);
    }

    #[test]
    fn a_passed_deadline_or_a_newer_search_stops_the_work_and_says_it_is_partial() {
        let lines = ["stripe a", "stripe b"];
        let seen = screens(&[(1, &lines)]);
        let targets = [target(1, AgentKind::Terminal, None)];
        let late = run("stripe", 3, &targets, &seen, Instant::now() - Duration::from_secs(1), &never);
        assert!(late.hits.is_empty() && late.truncated);
        let superseded = run("stripe", 3, &targets, &seen, later(), &|| true);
        assert!(superseded.hits.is_empty() && superseded.truncated);
        let calls = Cell::new(0);
        let dir = temp_dir("cancel");
        let text: String = (0..200).map(|n| claude_says(&format!("stripe {n}"))).collect();
        let path = log(&dir, "claude.jsonl", &text);
        let midway = run("stripe", 3, &[target(1, AgentKind::Claude, Some(path))], &Screens::new(), later(), &|| {
            calls.set(calls.get() + 1);
            calls.get() > 30
        });
        assert!(midway.truncated, "stopped while reading the log");
        assert!(calls.get() < 60, "it did not keep reading after being cancelled: {}", calls.get());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_query_is_bounded_and_without_repeated_words() {
        assert!(Query::parse("").is_empty());
        let many = (0..30).map(|n| format!("w{n}")).collect::<Vec<_>>().join(" ");
        assert_eq!(Query::parse(&many).words.len(), MAX_WORDS);
        assert_eq!(Query::parse("Stripe stripe STRIPE").words, ["stripe"]);
        assert!(Query::parse(&"a".repeat(MAX_QUERY_CHARS * 3)).words[0].chars().count() <= MAX_QUERY_CHARS);
    }

    #[test]
    fn the_wire_form_of_a_hit_and_of_what_is_wanted() {
        let hit = Hit { agent: 3, source: Origin::Scrollback, snippet: "x".into(), line: Some(9) };
        assert_eq!(
            serde_json::to_value(&hit).unwrap(),
            serde_json::json!({ "agent": 3, "source": "scrollback", "snippet": "x", "line": 9 })
        );
        let log = Hit { source: Origin::Log, line: None, ..hit };
        assert_eq!(
            serde_json::to_value(&log).unwrap(),
            serde_json::json!({ "agent": 3, "source": "log", "snippet": "x" })
        );
        assert_eq!(serde_json::from_str::<Want>("\"agents\"").unwrap(), Want::Agents);
        assert_eq!((Want::Hits.per_agent(), Want::Agents.per_agent()), (MAX_PER_AGENT, 1));
        assert_ne!(Want::Hits.slot(), Want::Agents.slot());
    }
}
