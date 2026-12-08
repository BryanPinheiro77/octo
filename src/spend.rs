use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::model::{AgentId, AgentKind};
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};
use crate::tokens::{Counts, Spent, Tokens};
use crate::util::{civil_date_from_ms, days_from_civil, fnv1a64, local_offset_ms};

pub const MAX_PERIOD_DAYS: i64 = 400;
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_KEYS_PER_AGENT: usize = 256;
const MAX_SEEN_AGENTS: usize = 64;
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

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    agents: BTreeMap<AgentId, Recent>,
}

#[derive(Default, Serialize, Deserialize)]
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

fn append_locked(home: &Home, who: &Who, usages: &[Spent]) -> io::Result<usize> {
    let mut seen: Seen = fsutil::read_json_opt(&seen_file(home)).ok().flatten().unwrap_or_default();
    let recent = seen.agents.entry(who.agent).or_default();
    let mut known: HashSet<u64> = recent.keys.iter().copied().collect();
    let mut months: BTreeMap<String, String> = BTreeMap::new();
    let mut added = 0;
    for usage in usages {
        let hash = fnv1a64(usage.key.as_bytes());
        if !known.insert(hash) {
            continue;
        }
        recent.keys.push(hash);
        recent.last = recent.last.max(usage.at);
        let day = day_text(usage.at);
        let line = Line {
            at: usage.at,
            day: day.clone(),
            agent: who.agent,
            name: who.name.clone(),
            kind: who.kind,
            bot: None,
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
    for (month, text) in months {
        let mut file = OpenOptions::new().create(true).append(true).open(month_file(home, &month))?;
        file.write_all(text.as_bytes())?;
    }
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
    if let Ok(data) = serde_json::to_vec(&seen) {
        let _ = fsutil::write_atomic(&seen_file(home), &data);
    }
    Ok(added)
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

fn scan_file(path: &Path, from: &str, to: &str, each: &mut impl FnMut(&Line), scan: &mut Scan) -> io::Result<()> {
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
        scan_file(&month_file(home, &month), from_day, to_day, &mut each, &mut scan)?;
    }
    Ok(scan)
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
}
