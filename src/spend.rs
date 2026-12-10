use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::launch;
use crate::model::{AgentId, AgentKind, AgentRecord};
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};
use crate::store::Store;
use crate::tokens::{self, Counts, Spent, Tokens};
use crate::trash;
use crate::tui::format::project_label;
use crate::util::{civil_date_from_ms, days_from_civil, fnv1a64, local_offset_ms, now_ms};

pub const MAX_PERIOD_DAYS: i64 = 400;
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_KEYS_PER_AGENT: usize = 256;
const MAX_SEEN_AGENTS: usize = 1024;
const FUTURE_SLACK_MS: u64 = 86_400_000;
const LOCK_FILE: &str = "ledger.lock";
const LOCK_WAIT: Duration = Duration::from_secs(5);
const SEEN_FILE: &str = "seen.json";
const BACKFILL_FILE: &str = "backfill.done";
const LEDGER_SUFFIX: &str = ".jsonl";
const MONTH_LEN: usize = 7;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub at: u64,
    pub day: String,
    pub agent: AgentId,
    pub name: String,
    pub kind: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine: Option<u64>,
    pub project: String,
    pub device: String,
    pub model: String,
    #[serde(flatten)]
    pub counts: Counts,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub agent: AgentId,
    pub name: String,
    pub kind: AgentKind,
    pub bot: Option<String>,
    pub routine: Option<u64>,
    pub project: String,
    pub device: String,
}

pub type Legacy = Vec<(Who, Vec<Spent>)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub lines: u64,
    pub skipped: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub lines: u64,
    pub skipped: u64,
    pub counts: Counts,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    agents: BTreeMap<AgentId, Recent>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Recent {
    last: u64,
    keys: Vec<u64>,
}

fn seen_file(home: &Home) -> PathBuf {
    home.spend_dir().join(SEEN_FILE)
}

fn month_file(home: &Home, month: &str) -> PathBuf {
    home.spend_dir().join(format!("{month}{LEDGER_SUFFIX}"))
}

pub(crate) fn day_text(at: u64) -> String {
    let (year, month, day) = civil_date_from_ms(at.saturating_add_signed(local_offset_ms(at)));
    format!("{year:04}-{month:02}-{day:02}")
}

fn lock(home: &Home) -> io::Result<relay::Presence> {
    create_private_dir(&home.spend_dir())?;
    relay::lock_for(&home.spend_dir().join(LOCK_FILE), LOCK_WAIT)
}

pub fn record(home: &Home, who: &Who, usages: &[Spent]) -> io::Result<usize> {
    if usages.is_empty() {
        return Ok(0);
    }
    let _shared = lock(home)?;
    append_locked(home, who, usages)
}

fn append_text(path: &Path, text: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).read(true).append(true).open(path)?;
    let length = file.metadata()?.len();
    let mut out = String::new();
    if length > 0 {
        file.seek(SeekFrom::Start(length - 1))?;
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            out.push('\n');
        }
    }
    out.push_str(text);
    file.write_all(out.as_bytes())
}

fn append_locked(home: &Home, who: &Who, usages: &[Spent]) -> io::Result<usize> {
    let original: Seen = fsutil::read_json_opt(&seen_file(home)).ok().flatten().unwrap_or_default();
    let mut seen = original.clone();
    let recent = seen.agents.entry(who.agent).or_default();
    let prior = recent.last;
    let known: HashSet<u64> = recent.keys.iter().copied().collect();
    let ceiling = now_ms().saturating_add(FUTURE_SLACK_MS);
    let mut batch: HashSet<u64> = HashSet::new();
    let mut stamps: Vec<(u64, u64)> = Vec::new();
    let mut months: BTreeMap<String, String> = BTreeMap::new();
    let mut added = 0;
    for usage in usages {
        if usage.at < prior {
            continue;
        }
        let hash = fnv1a64(usage.key.as_bytes());
        if usage.at == prior && known.contains(&hash) {
            continue;
        }
        if !batch.insert(hash) {
            continue;
        }
        if usage.at <= ceiling {
            stamps.push((usage.at, hash));
        }
        let day = day_text(usage.at);
        let line = Line {
            at: usage.at,
            day: day.clone(),
            agent: who.agent,
            name: who.name.clone(),
            kind: who.kind,
            bot: who.bot.clone(),
            routine: who.routine,
            project: who.project.clone(),
            device: who.device.clone(),
            model: usage.model.clone(),
            counts: usage.counts,
            key: usage.key.clone(),
        };
        let text = serde_json::to_string(&line).map_err(io::Error::other)?;
        let buffer = months.entry(day[..MONTH_LEN].to_string()).or_default();
        buffer.push_str(&text);
        buffer.push('\n');
        added += 1;
    }
    if added == 0 {
        return Ok(0);
    }
    let top = stamps.iter().map(|(at, _)| *at).max().unwrap_or(prior);
    if top > prior {
        recent.last = top;
        recent.keys.clear();
    }
    recent.keys.extend(stamps.iter().filter(|(at, _)| *at == top).map(|(_, hash)| *hash));
    if recent.keys.len() > MAX_KEYS_PER_AGENT {
        let excess = recent.keys.len() - MAX_KEYS_PER_AGENT;
        recent.keys.drain(..excess);
    }
    if seen.agents.len() > MAX_SEEN_AGENTS {
        let mut by_age: Vec<(u64, AgentId)> = seen.agents.iter().map(|(id, recent)| (recent.last, *id)).collect();
        by_age.sort();
        for (_, id) in by_age.into_iter().take(seen.agents.len() - MAX_SEEN_AGENTS) {
            seen.agents.remove(&id);
        }
    }
    let data = serde_json::to_vec(&seen).map_err(io::Error::other)?;
    fsutil::write_atomic(&seen_file(home), &data)?;
    let mut written = false;
    for (month, text) in months {
        if let Err(err) = append_text(&month_file(home, &month), &text) {
            if !written && let Ok(before) = serde_json::to_vec(&original) {
                let _ = fsutil::write_atomic(&seen_file(home), &before);
            }
            return Err(err);
        }
        written = true;
    }
    Ok(added)
}

pub fn who_of(record: &AgentRecord, device: &str) -> Who {
    Who {
        agent: record.id,
        name: record.name.clone(),
        kind: record.kind,
        bot: None,
        routine: None,
        project: project_label(record.project_dir()),
        device: device.to_string(),
    }
}

pub struct Reading {
    pub next: Tokens,
    pub changed: bool,
    pub usages: Vec<Spent>,
}

pub fn read_agent(store: &Store, record: &AgentRecord, claude: Option<&Path>, codex: Option<&Path>) -> Option<Reading> {
    let session = record.conversation_id.as_deref()?;
    let known = tokens::known_file(&record.tokens, session);
    let path =
        known.or_else(|| tokens::locate(record.kind, &record.cwd, session, record.created_at_ms, claude, codex))?;
    let mut next = record.tokens.clone();
    if !next.has_state()
        && let Ok(Some(state)) = store.read_token_state(record.id)
    {
        next.restore(state);
    }
    let before = next.state();
    let mut usages = Vec::new();
    if !next.advance_session(record.kind, &path, session, now_ms(), &mut usages) {
        return None;
    }
    let changed = next.state() != before || !store.has_token_state(record.id);
    Some(Reading { next, changed, usages })
}

pub fn persist(store: &Store, who: &Who, reading: &Reading) -> bool {
    if record(store.home(), who, &reading.usages).is_err() {
        return false;
    }
    let id = who.agent;
    let state_stored = if reading.changed { store.write_token_state(id, &reading.next.state()) } else { Ok(()) };
    state_stored
        .and_then(|()| {
            store.load_agent(id).and_then(|mut record| {
                record.tokens = reading.next.clone();
                store.save_agent(&record)
            })
        })
        .is_ok()
}

pub fn backfill_stored(store: &Store, device: &str) -> io::Result<usize> {
    if backfilled(store.home()) {
        return Ok(0);
    }
    let mut records = store.list_agents()?;
    records.extend(trash::open_records(store.home(), now_ms()));
    let legacy: Legacy = records
        .iter()
        .map(|record| (who_of(record, device), legacy_usages(&record.tokens, record.created_at_ms)))
        .filter(|(_, usages)| !usages.is_empty())
        .collect();
    backfill(store.home(), &legacy)
}

pub fn settle(store: &Store, record: &AgentRecord, who: &Who, claude: Option<&Path>, codex: Option<&Path>) {
    if !tokens::supports(record.kind) || record.conversation_id.is_none() {
        return;
    }
    let _ = backfill_stored(store, &who.device);
    if let Some(reading) = read_agent(store, record, claude, codex) {
        persist(store, who, &reading);
    }
}

pub fn settle_local(store: &Store, id: AgentId) {
    let Ok(record) = store.load_agent(id) else { return };
    let device = gethostname::gethostname().to_string_lossy().to_lowercase();
    settle(
        store,
        &record,
        &who_of(&record, &device),
        launch::claude_home().as_deref(),
        launch::codex_home().as_deref(),
    );
}

pub fn legacy_usages(tokens: &Tokens, at: u64) -> Vec<Spent> {
    let mut rest = tokens.total;
    let mut usages: Vec<Spent> = Vec::new();
    for (model, counts) in &tokens.models {
        rest = Counts {
            input: rest.input.saturating_sub(counts.input),
            output: rest.output.saturating_sub(counts.output),
            cache_read: rest.cache_read.saturating_sub(counts.cache_read),
            cache_write: rest.cache_write.saturating_sub(counts.cache_write),
        };
        usages.push(Spent { at, model: model.clone(), counts: *counts, key: format!("backfill:{model}") });
    }
    usages.push(Spent { at, model: String::new(), counts: rest, key: "backfill:".into() });
    usages.retain(|usage| usage.counts != Counts::default());
    usages
}

pub fn backfilled(home: &Home) -> bool {
    home.spend_dir().join(BACKFILL_FILE).is_file()
}

pub fn backfill(home: &Home, agents: &Legacy) -> io::Result<usize> {
    let _shared = lock(home)?;
    let marker = home.spend_dir().join(BACKFILL_FILE);
    if marker.is_file() {
        return Ok(0);
    }
    let mut added = 0;
    for (who, usages) in agents {
        added += append_locked(home, who, usages)?;
    }
    fsutil::write_atomic(&marker, b"done")?;
    Ok(added)
}

pub(crate) fn parse_day(text: &str) -> io::Result<(i64, u32, u32)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, format!("{text:?} is not a day as YYYY-MM-DD"));
    let mut parts = text.split('-');
    let (Some(year), Some(month), Some(day), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(invalid());
    };
    let year: i64 = year.parse().map_err(|_| invalid())?;
    let month: u32 = month.parse().map_err(|_| invalid())?;
    let day: u32 = day.parse().map_err(|_| invalid())?;
    if year.to_string().len() != 4 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(invalid());
    }
    Ok((year, month, day))
}

fn months_between(from: (i64, u32, u32), to: (i64, u32, u32)) -> Vec<String> {
    let (mut year, mut month) = (from.0, from.1);
    let mut months = Vec::new();
    while (year, month) <= (to.0, to.1) {
        months.push(format!("{year:04}-{month:02}"));
        (year, month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    }
    months
}

fn skip_rest_of_line(reader: &mut impl BufRead) -> io::Result<()> {
    let mut chunk = Vec::new();
    loop {
        chunk.clear();
        let got = reader.by_ref().take(MAX_LINE_BYTES as u64).read_until(b'\n', &mut chunk)?;
        if got == 0 || chunk.last() == Some(&b'\n') {
            return Ok(());
        }
    }
}

fn scan_file(
    path: &Path,
    from: &str,
    to: &str,
    needle: Option<&[u8]>,
    each: &mut impl FnMut(&Line),
    scan: &mut Scan,
) -> io::Result<()> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let mut reader = BufReader::new(file);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let got = reader.by_ref().take(MAX_LINE_BYTES as u64 + 1).read_until(b'\n', &mut buffer)?;
        if got == 0 {
            return Ok(());
        }
        if buffer.last() != Some(&b'\n') {
            if got > MAX_LINE_BYTES {
                scan.skipped += 1;
                skip_rest_of_line(&mut reader)?;
                continue;
            }
            return Ok(());
        }
        if needle.is_some_and(|needle| !buffer.windows(needle.len()).any(|window| window == needle)) {
            continue;
        }
        match serde_json::from_slice::<Line>(&buffer[..buffer.len() - 1]) {
            Ok(line) if line.day.as_str() >= from && line.day.as_str() <= to => {
                scan.lines += 1;
                each(&line);
            }
            Ok(_) => {}
            Err(_) => scan.skipped += 1,
        }
    }
}

pub(crate) fn period_days(from_day: &str, to_day: &str) -> io::Result<i64> {
    let (from, to) = (parse_day(from_day)?, parse_day(to_day)?);
    let days = days_from_civil(to.0, i64::from(to.1), i64::from(to.2))
        - days_from_civil(from.0, i64::from(from.1), i64::from(from.2))
        + 1;
    if !(1..=MAX_PERIOD_DAYS).contains(&days) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the period must have between 1 and {MAX_PERIOD_DAYS} days"),
        ));
    }
    Ok(days)
}

pub fn read(home: &Home, from_day: &str, to_day: &str, mut each: impl FnMut(&Line)) -> io::Result<Scan> {
    period_days(from_day, to_day)?;
    let (from, to) = (parse_day(from_day)?, parse_day(to_day)?);
    let mut scan = Scan::default();
    for month in months_between(from, to) {
        scan_file(&month_file(home, &month), from_day, to_day, None, &mut each, &mut scan)?;
    }
    Ok(scan)
}

pub fn read_day(home: &Home, day: &str, mut each: impl FnMut(&Line)) -> io::Result<Scan> {
    parse_day(day)?;
    let mut scan = Scan::default();
    let needle = format!("\"day\":\"{day}\"");
    scan_file(
        &month_file(home, day.get(..MONTH_LEN).unwrap_or(day)),
        day,
        day,
        Some(needle.as_bytes()),
        &mut each,
        &mut scan,
    )?;
    Ok(scan)
}

pub fn month_stamp(home: &Home, day: &str) -> (Option<SystemTime>, u64) {
    let month = day.get(..MONTH_LEN).unwrap_or(day);
    std::fs::metadata(month_file(home, month)).map(|meta| (meta.modified().ok(), meta.len())).unwrap_or((None, 0))
}

pub fn totals(home: &Home, from_day: &str, to_day: &str) -> io::Result<Totals> {
    let mut counts = Counts::default();
    let scan = read(home, from_day, to_day, |line| counts.add(&line.counts))?;
    Ok(Totals { lines: scan.lines, skipped: scan.skipped, counts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::Tokens;
    use std::fs;

    const MARCH: u64 = 1_773_000_000_000;

    fn scratch(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-spend-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    fn who(agent: AgentId) -> Who {
        Who {
            agent,
            name: format!("agent-{agent}"),
            kind: AgentKind::Claude,
            bot: None,
            routine: None,
            project: "octo".into(),
            device: "pc".into(),
        }
    }

    fn usage(at: u64, key: &str, input: u64) -> Spent {
        Spent {
            at,
            model: "claude-opus".into(),
            counts: Counts { input, output: 1, cache_read: 2, cache_write: 3 },
            key: key.into(),
        }
    }

    fn day(at: u64) -> String {
        day_text(at)
    }

    fn whole_period(home: &Home, at: u64) -> Totals {
        let day = day(at);
        totals(home, &day, &day).unwrap()
    }

    #[test]
    fn a_usage_becomes_a_line_with_who_spent_it_and_when() {
        let home = scratch("line");
        let mut routine = who(7);
        routine.routine = Some(3);
        assert_eq!(record(&home, &routine, &[usage(MARCH, "a", 10)]).unwrap(), 1);
        let mut lines = Vec::new();
        read(&home, &day(MARCH), &day(MARCH), |line| lines.push(line.clone())).unwrap();
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!((line.agent, line.name.as_str(), line.kind), (7, "agent-7", AgentKind::Claude));
        assert_eq!(
            (line.routine, line.bot.as_deref(), line.project.as_str(), line.device.as_str()),
            (Some(3), None, "octo", "pc")
        );
        assert_eq!((line.at, line.day.as_str(), line.model.as_str()), (MARCH, day(MARCH).as_str(), "claude-opus"));
        assert_eq!(line.counts, Counts { input: 10, output: 1, cache_read: 2, cache_write: 3 });
        assert!(home.spend_dir().join(format!("{}.jsonl", &day(MARCH)[..7])).is_file());
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn deleting_the_agent_and_emptying_the_trash_keeps_the_total_of_the_period() {
        let home = scratch("survives");
        fs::create_dir_all(home.agent_dir(5)).unwrap();
        fs::write(home.token_state_file(5), "{}").unwrap();
        fs::create_dir_all(home.trashed_dir(1).join("agent")).unwrap();
        record(&home, &who(5), &[usage(MARCH, "a", 10), usage(MARCH + 1, "b", 20)]).unwrap();
        let before = whole_period(&home, MARCH);
        assert_eq!(before.counts.input, 30);
        fs::remove_dir_all(home.agent_dir(5)).unwrap();
        fs::remove_dir_all(home.trash_dir()).unwrap();
        fs::remove_dir_all(home.agents_dir()).unwrap();
        assert_eq!(whole_period(&home, MARCH), before);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn reading_the_same_segment_again_adds_nothing_even_after_a_restart() {
        let home = scratch("dedupe");
        let first = [usage(MARCH, "m1:1", 10), usage(MARCH + 1, "m2:1", 20)];
        assert_eq!(record(&home, &who(1), &first).unwrap(), 2);
        assert_eq!(record(&home, &who(1), &first).unwrap(), 0, "same process");
        let restarted = Home::at(home.root());
        let grown = [usage(MARCH, "m1:1", 10), usage(MARCH + 2, "m1:2", 5)];
        assert_eq!(record(&restarted, &who(1), &grown).unwrap(), 1, "a new process knows what was recorded");
        assert_eq!(whole_period(&home, MARCH).counts.input, 35);
        assert_eq!(whole_period(&home, MARCH).lines, 3);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_memory_of_recorded_keys_stays_bounded() {
        let home = scratch("bounded");
        let many: Vec<Spent> = (0..MAX_KEYS_PER_AGENT + 50).map(|n| usage(MARCH, &format!("k{n}"), 1)).collect();
        record(&home, &who(1), &many).unwrap();
        for agent in 2..(MAX_SEEN_AGENTS as AgentId + 10) {
            record(&home, &who(agent), &[usage(MARCH + u64::from(agent), "x", 1)]).unwrap();
        }
        let seen: Seen = fsutil::read_json(&seen_file(&home)).unwrap();
        assert!(seen.agents.len() <= MAX_SEEN_AGENTS);
        assert!(seen.agents.values().all(|recent| recent.keys.len() <= MAX_KEYS_PER_AGENT));
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn re_reading_a_long_transcript_from_the_start_adds_nothing() {
        let home = scratch("long");
        let all: Vec<Spent> =
            (0..MAX_KEYS_PER_AGENT as u64 + 100).map(|n| usage(MARCH + n * 1_000, &format!("long:{n}"), 1)).collect();
        assert_eq!(record(&home, &who(1), &all).unwrap(), all.len());
        assert_eq!(record(&home, &who(1), &all).unwrap(), 0);
        let grown: Vec<Spent> = all.iter().cloned().chain([usage(MARCH + 400_000, "long:new", 7)]).collect();
        assert_eq!(record(&home, &who(1), &grown).unwrap(), 1);
        assert_eq!(whole_period(&home, MARCH).lines as usize, all.len() + 1);
        let seen: Seen = fsutil::read_json(&seen_file(&home)).unwrap();
        assert!(seen.agents[&1].keys.len() <= MAX_KEYS_PER_AGENT);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn records_with_the_same_timestamp_as_the_last_one_are_told_apart_by_their_key() {
        let home = scratch("ties");
        assert_eq!(record(&home, &who(1), &[usage(MARCH, "a", 1), usage(MARCH, "b", 1)]).unwrap(), 2);
        let again = [usage(MARCH, "a", 1), usage(MARCH, "b", 1), usage(MARCH, "c", 1)];
        assert_eq!(record(&home, &who(1), &again).unwrap(), 1);
        assert_eq!(record(&home, &who(1), &again).unwrap(), 0);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn a_batch_out_of_order_is_recorded_whole_and_a_future_timestamp_does_not_block_later_use() {
        let home = scratch("order");
        let batch = [usage(MARCH + 5, "late", 1), usage(MARCH, "early", 1)];
        assert_eq!(record(&home, &who(1), &batch).unwrap(), 2);
        let far = now_ms() + 10 * FUTURE_SLACK_MS;
        assert_eq!(record(&home, &who(1), &[usage(far, "future", 1)]).unwrap(), 1);
        assert_eq!(record(&home, &who(1), &[usage(MARCH + 10, "next", 1)]).unwrap(), 1);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn a_crash_after_the_seen_file_never_double_counts_and_a_failed_append_is_retried() {
        let home = scratch("order-of-writes");
        let first = [usage(MARCH, "a", 1)];
        record(&home, &who(1), &first).unwrap();
        let file = month_file(&home, &day(MARCH)[..7]);
        let before = fs::read(&file).unwrap();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(record(&home, &who(1), &[usage(MARCH + 1, "b", 1)]).is_err());
        fs::remove_dir(&file).unwrap();
        fs::write(&file, before).unwrap();
        assert_eq!(record(&home, &who(1), &[usage(MARCH + 1, "b", 1)]).unwrap(), 1, "the seen file was put back");
        assert_eq!(whole_period(&home, MARCH).lines, 2);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn a_half_written_line_does_not_swallow_the_next_valid_one() {
        let home = scratch("partial");
        record(&home, &who(1), &[usage(MARCH, "a", 1)]).unwrap();
        let file = month_file(&home, &day(MARCH)[..7]);
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str("{\"at\":1,\"da");
        fs::write(&file, text).unwrap();
        record(&home, &who(1), &[usage(MARCH + 1, "b", 1)]).unwrap();
        let found = whole_period(&home, MARCH);
        assert_eq!((found.lines, found.skipped, found.counts.input), (2, 1, 2));
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn two_writers_appending_at_once_do_not_corrupt_lines() {
        let home = scratch("writers");
        let handles: Vec<_> = (1..=2)
            .map(|agent| {
                let home = home.clone();
                std::thread::spawn(move || {
                    for n in 0..40 {
                        let usages: Vec<Spent> =
                            (0..5).map(|part| usage(MARCH + n, &format!("w{agent}-{n}-{part}"), 1)).collect();
                        record(&home, &who(agent), &usages).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let found = whole_period(&home, MARCH);
        assert_eq!((found.lines, found.skipped), (400, 0));
        assert_eq!(found.counts.input, 400);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn reading_a_period_opens_only_the_months_it_touches_and_streams_the_lines() {
        let home = scratch("months");
        let (january, february, march) = (MARCH - 60 * 86_400_000, MARCH - 30 * 86_400_000, MARCH);
        record(&home, &who(1), &[usage(january, "j", 1), usage(february, "f", 2), usage(march, "m", 4)]).unwrap();
        let january_file = month_file(&home, &day(january)[..7]);
        let noise: String = (0..5_000).map(|_| "not json\n").collect();
        fs::write(&january_file, noise).unwrap();
        let mut seen = 0;
        let scan = read(&home, &day(february), &day(march), |_| seen += 1).unwrap();
        assert_eq!((seen, scan.lines, scan.skipped), (2, 2, 0), "the january file was never opened");
        let all = read(&home, &day(january), &day(march), |_| {}).unwrap();
        assert_eq!(all.skipped, 5_000);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn only_the_days_of_the_period_are_counted_inside_a_month() {
        let home = scratch("days");
        let next_day = MARCH + 86_400_000;
        record(&home, &who(1), &[usage(MARCH, "a", 1), usage(next_day, "b", 10)]).unwrap();
        assert_eq!(whole_period(&home, MARCH).counts.input, 1);
        assert_eq!(totals(&home, &day(MARCH), &day(next_day)).unwrap().counts.input, 11);
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn a_corrupt_or_huge_line_is_skipped_and_counted_and_a_half_written_tail_is_ignored() {
        let home = scratch("corrupt");
        record(&home, &who(1), &[usage(MARCH, "a", 1)]).unwrap();
        let file = month_file(&home, &day(MARCH)[..7]);
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str("{broken\n");
        text.push_str(&"x".repeat(MAX_LINE_BYTES * 3));
        text.push('\n');
        text.push_str(&fs::read_to_string(&file).unwrap().replace("\"key\":\"a\"", "\"key\":\"b\""));
        text.push_str("{\"at\":1,\"da");
        fs::write(&file, text).unwrap();
        let found = whole_period(&home, MARCH);
        assert_eq!((found.lines, found.skipped, found.counts.input), (2, 2, 2));
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_period_is_validated_and_bounded() {
        let home = scratch("period");
        for (from, to) in [
            ("2026-12-31", "2026-12-01"),
            ("nope", "2026-12-01"),
            ("2026-13-01", "2026-13-02"),
            ("2025-01-01", "2026-12-31"),
        ] {
            assert_eq!(read(&home, from, to, |_| {}).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{from} {to}");
        }
        assert_eq!(totals(&home, "2026-01-01", "2026-02-04").unwrap(), Totals::default());
        assert_eq!(read(&home, "2024-12-31", "2026-02-04", |_| {}).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(read(&home, "2025-12-31", "2026-12-04", |_| {}).is_ok());
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_backfill_imports_what_the_agents_already_knew_once() {
        let home = scratch("backfill");
        let mut known = Tokens::default();
        known.total = Counts { input: 100, output: 50, cache_read: 10, cache_write: 5 };
        known.models.insert("claude-opus".into(), Counts { input: 60, output: 30, cache_read: 10, cache_write: 5 });
        let usages = legacy_usages(&known, MARCH);
        assert_eq!(usages.len(), 2);
        assert_eq!(usages[1].model, "");
        assert_eq!(usages[1].counts, Counts { input: 40, output: 20, cache_read: 0, cache_write: 0 });
        assert!(legacy_usages(&Tokens::default(), MARCH).is_empty());
        assert!(!backfilled(&home));
        let agents = vec![(who(1), usages.clone())];
        assert_eq!(backfill(&home, &agents).unwrap(), 2);
        assert!(backfilled(&home));
        assert_eq!(backfill(&home, &agents).unwrap(), 0, "never again");
        let found = whole_period(&home, MARCH);
        assert_eq!((found.lines, found.counts.input, found.counts.output), (2, 100, 50));
        fs::remove_dir_all(home.root()).unwrap();
    }

    fn new_agent(store: &Store, name: &str) -> AgentRecord {
        store
            .create_agent(crate::model::NewAgent {
                session: "default".into(),
                name: name.into(),
                kind: AgentKind::Claude,
                cwd: PathBuf::from("/work/app"),
                task: String::new(),
            })
            .unwrap()
    }

    fn with_input(store: &Store, mut record: AgentRecord, input: u64) -> AgentRecord {
        record.tokens.total = Counts { input, output: 0, cache_read: 0, cache_write: 0 };
        store.save_agent(&record).unwrap();
        record
    }

    #[test]
    fn the_backfill_includes_the_agents_in_the_trash() {
        let home = scratch("backfill-trash");
        let store = Store::open(home.clone()).unwrap();
        let live = with_input(&store, new_agent(&store, "live"), 10);
        let gone = with_input(&store, new_agent(&store, "gone"), 20);
        trash::put(&store, None, &[(gone.id, None)], now_ms()).unwrap();
        assert_eq!(backfill_stored(&store, "pc").unwrap(), 2);
        assert_eq!(backfill_stored(&store, "pc").unwrap(), 0);
        let found = whole_period(&home, live.created_at_ms.max(gone.created_at_ms));
        assert_eq!((found.lines, found.counts.input), (2, 30));
        fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn settling_an_agent_before_it_goes_records_what_the_last_tick_missed_once() {
        let home = scratch("settle");
        let store = Store::open(home.clone()).unwrap();
        let mut record = new_agent(&store, "last");
        record.conversation_id = Some("abc-1".into());
        store.save_agent(&record).unwrap();
        let claude = home.root().join("claude");
        let project = claude.join("projects").join("p");
        fs::create_dir_all(&project).unwrap();
        let stamp = "2026-03-10T08:53:20Z";
        let line = |id: &str, input: u64| {
            format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"{stamp}\",\"message\":{{\"id\":\"{id}\",\"model\":\"claude-opus\",\"usage\":{{\"input_tokens\":{input},\"output_tokens\":1,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}}}}
"
            )
        };
        fs::write(project.join("abc-1.jsonl"), format!("{}{}", line("m1", 10), line("m2", 5))).unwrap();
        let who = who_of(&record, "pc");
        settle(&store, &record, &who, Some(&claude), None);
        let found = totals(&home, "2026-03-10", "2026-03-10").unwrap();
        assert_eq!((found.lines, found.counts.input), (2, 15));
        let saved = store.load_agent(record.id).unwrap();
        assert_eq!(saved.tokens.total.input, 15, "the agent record carries what was read");
        settle(&store, &saved, &who, Some(&claude), None);
        assert_eq!(totals(&home, "2026-03-10", "2026-03-10").unwrap().lines, 2);
        fs::remove_dir_all(home.root()).unwrap();
    }
}
