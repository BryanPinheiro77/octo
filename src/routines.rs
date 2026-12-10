use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::model::{AgentId, AgentKind, AgentState, TestReport, TestState};
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::util::{DAY_MS, civil_date_from_ms, day_of};

pub const FILE: &str = "routines.json";
const LOCK_FILE: &str = "routines.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub type Stamp = Option<(SystemTime, u64)>;
pub type Offset<'a> = &'a dyn Fn(u64) -> i64;

pub const MAX_ROUTINES: usize = 50;
pub const MAX_HISTORY: usize = 20;
pub const KEEP_AGENTS: usize = 10;
pub const MAX_LAUNCHES_PER_TICK: usize = 2;
pub const MAX_NAME_CHARS: usize = 24;
pub const MAX_FOLDER_CHARS: usize = 1_024;
pub const MAX_INSTRUCTION_CHARS: usize = 4_000;
pub const MAX_NOTE_CHARS: usize = 200;
pub const MAX_EVERY_HOURS: u8 = 24;
pub const MINUTES_PER_DAY: u16 = 1_440;
pub const ON_TIME_MS: u64 = 5 * 60_000;
pub const SETTLE_AFTER_MS: u64 = 3_000;
pub const START_LIMIT_MS: u64 = 5 * 60_000;
pub const MIN_RUN_LIMIT_MS: u64 = 6 * 3_600_000;
const MINUTE_MS: u64 = 60_000;
pub(crate) const HOUR_MS: u64 = 3_600_000;
const LAST_WEEKDAY: u8 = 6;
const WEEK_DAYS: i64 = 7;
const EPOCH_WEEKDAY: i64 = 4;
pub(crate) const SKIPPED_NOTE: &str = "still running";

const EMPTY_NAME: &str = "give the routine a name";
const NAME_TOO_LONG: &str = "a routine name can have up to 24 characters";
const NO_FOLDER: &str = "choose the project folder of the routine";
const FOLDER_TOO_LONG: &str = "that folder path is too long";
const NO_INSTRUCTION: &str = "write what the agent should do";
const INSTRUCTION_TOO_LONG: &str = "the instruction can have up to 4000 characters";
const NOT_AI: &str = "a routine needs an AI agent, not a terminal";
const BAD_TIME: &str = "that time of day is not valid";
const NO_DAYS: &str = "choose at least one day of the week";
const BAD_DAY: &str = "that day of the week is not valid";
const BAD_HOURS: &str = "a routine can repeat every 1 to 24 hours";
const TAKEN: &str = "there is already a routine with that name";
const TOO_MANY: &str = "too many routines; delete some first";
const UNKNOWN: &str = "that routine no longer exists";
const BUSY: &str = "that routine is still running";
pub const TESTS_FAILED: &str = "the tests failed";
pub const STOPPED: &str = "the agent stopped before finishing";
pub const REMOVED: &str = "the agent was removed before finishing";
pub const NOT_TRUSTED: &str = "the tests were not run; trust them first";
pub const NEVER_STARTED: &str = "the agent never started";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Schedule {
    Daily { at: u16 },
    Weekdays { days: Vec<u8>, at: u16 },
    Every { hours: u8 },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Missed {
    RunOnOpen,
    #[default]
    Skip,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RunResult {
    Running,
    Done,
    Passed,
    TestsFailed,
    Failed,
    SkippedRunning,
    SkippedCap,
    SkippedCheck,
}

impl RunResult {
    pub fn is_failure(self) -> bool {
        matches!(self, RunResult::TestsFailed | RunResult::Failed)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RunTrigger {
    Manual,
    Schedule,
    Webhook,
    Telegram,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<RunTrigger>,
    #[serde(default)]
    pub agent: Option<AgentId>,
    pub result: RunResult,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_alert: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpriced: bool,
}

impl Run {
    pub(crate) fn started(at: u64) -> Self {
        Run {
            at,
            trigger: None,
            agent: None,
            result: RunResult::Running,
            note: String::new(),
            pending_alert: false,
            ended: None,
            summary: String::new(),
            cost: None,
            unpriced: false,
        }
    }

    pub(crate) fn end(&mut self, result: RunResult, note: String) {
        self.result = result;
        if !note.is_empty() {
            self.note = note;
        }
        self.pending_alert = result.is_failure();
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LastRun {
    pub at: u64,
    #[serde(default)]
    pub agent: Option<AgentId>,
    pub result: RunResult,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: u64,
    pub name: String,
    pub agent: AgentKind,
    pub enabled: bool,
    pub schedule: Schedule,
    #[serde(default)]
    pub manual_only: bool,
    pub next_due: Option<u64>,
    pub last: Option<LastRun>,
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub routine: u64,
    pub name: String,
    pub folder: String,
    pub kind: AgentKind,
    pub run: Run,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    pub folder: String,
    pub agent: AgentKind,
    pub instruction: String,
    pub schedule: Schedule,
    #[serde(default)]
    pub missed: Missed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Routine {
    pub id: u64,
    pub name: String,
    pub folder: String,
    pub agent: AgentKind,
    pub instruction: String,
    pub schedule: Schedule,
    pub enabled: bool,
    #[serde(default)]
    pub missed: Missed,
    #[serde(default)]
    pub next_due: Option<u64>,
    #[serde(default)]
    pub last_run: Option<u64>,
    #[serde(skip)]
    pub seen_due: Option<u64>,
    #[serde(default)]
    pub history: Vec<Run>,
}

impl Routine {
    pub fn running(&self) -> bool {
        self.history.iter().any(|run| run.result == RunResult::Running)
    }

    pub fn due(&self, now: u64) -> bool {
        self.enabled && self.next_due.is_some_and(|due| due <= now)
    }

    fn record(&mut self, run: Run) {
        self.history.insert(0, run);
        while self.history.len() > MAX_HISTORY {
            let Some(oldest) = self.history.iter().rposition(|kept| kept.result != RunResult::Running) else { break };
            self.history.remove(oldest);
        }
    }

    pub fn run_limit(&self) -> u64 {
        (self.schedule.interval() * 2).max(MIN_RUN_LIMIT_MS)
    }

    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id,
            name: self.name.clone(),
            agent: self.agent,
            enabled: self.enabled,
            schedule: self.schedule.clone(),
            manual_only: false,
            next_due: self.next_due,
            last: self.history.first().map(|run| LastRun { at: run.at, agent: run.agent, result: run.result }),
            running: self.running(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Routines {
    routines: Vec<Routine>,
    pub(crate) next: u64,
}

fn at_ms(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn day_ms() -> i64 {
    i64::try_from(DAY_MS).unwrap_or(i64::MAX)
}

fn weekday(day: i64) -> u8 {
    u8::try_from((day + EPOCH_WEEKDAY).rem_euclid(WEEK_DAYS)).unwrap_or(0)
}

fn local_to_utc(local: i64, offset: Offset) -> u64 {
    let before = local - offset(at_ms(local - day_ms()));
    let after = local - offset(at_ms(local + day_ms()));
    let valid = |utc: i64| utc + offset(at_ms(utc)) == local;
    at_ms(match (valid(before), valid(after)) {
        (true, true) => before.min(after),
        (true, false) => before,
        (false, true) => after,
        (false, false) => before.max(after),
    })
}

fn next_wall_time(days: Option<&[u8]>, at: u16, after: u64, offset: Offset) -> u64 {
    let today = day_of(after, offset(after));
    let minutes = i64::from(at) * i64::try_from(MINUTE_MS).unwrap_or(0);
    for day in today - 1..=today + WEEK_DAYS + 1 {
        if days.is_some_and(|days| !days.contains(&weekday(day))) {
            continue;
        }
        let utc = local_to_utc(day * day_ms() + minutes, offset);
        if utc > after {
            return utc;
        }
    }
    after + DAY_MS
}

impl Schedule {
    fn validate(&self) -> Result<(), String> {
        match self {
            Schedule::Daily { at } if *at < MINUTES_PER_DAY => Ok(()),
            Schedule::Weekdays { days, at } => {
                if *at >= MINUTES_PER_DAY {
                    return Err(BAD_TIME.to_string());
                }
                if days.is_empty() {
                    return Err(NO_DAYS.to_string());
                }
                if days.iter().any(|day| *day > LAST_WEEKDAY) {
                    return Err(BAD_DAY.to_string());
                }
                Ok(())
            }
            Schedule::Every { hours } if (1..=MAX_EVERY_HOURS).contains(hours) => Ok(()),
            Schedule::Every { .. } => Err(BAD_HOURS.to_string()),
            Schedule::Daily { .. } => Err(BAD_TIME.to_string()),
        }
    }

    pub(crate) fn cleaned(&self) -> Result<Schedule, String> {
        self.validate()?;
        Ok(match self {
            Schedule::Weekdays { days, at } => {
                let mut days = days.clone();
                days.sort_unstable();
                days.dedup();
                Schedule::Weekdays { days, at: *at }
            }
            other => other.clone(),
        })
    }

    pub(crate) fn interval(&self) -> u64 {
        self.step().unwrap_or(DAY_MS)
    }

    fn step(&self) -> Option<u64> {
        match self {
            Schedule::Every { hours } => Some(u64::from(*hours) * HOUR_MS),
            _ => None,
        }
    }

    pub fn first(&self, now: u64, offset: Offset) -> u64 {
        match self {
            Schedule::Every { hours } => now + u64::from(*hours) * HOUR_MS,
            Schedule::Daily { at } => next_wall_time(None, *at, now, offset),
            Schedule::Weekdays { days, at } => next_wall_time(Some(days), *at, now, offset),
        }
    }

    pub fn after(&self, due: u64, now: u64, offset: Offset) -> u64 {
        match self.step() {
            Some(step) if now >= due => due + step * ((now - due) / step + 1),
            Some(_) => due,
            None => self.first(now, offset),
        }
    }
}

fn clean_text(text: &str, empty: &str, long: &str, limit: usize) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(empty.to_string());
    }
    if text.chars().count() > limit {
        return Err(long.to_string());
    }
    Ok(text.to_string())
}

struct Cleaned {
    name: String,
    folder: String,
    instruction: String,
    schedule: Schedule,
}

fn clean(draft: &Draft) -> Result<Cleaned, String> {
    let name = clean_text(&draft.name, EMPTY_NAME, NAME_TOO_LONG, MAX_NAME_CHARS)?;
    let folder = clean_text(&draft.folder, NO_FOLDER, FOLDER_TOO_LONG, MAX_FOLDER_CHARS)?;
    let instruction = clean_text(&draft.instruction, NO_INSTRUCTION, INSTRUCTION_TOO_LONG, MAX_INSTRUCTION_CHARS)?;
    if !draft.agent.is_ai() {
        return Err(NOT_AI.to_string());
    }
    Ok(Cleaned { name, folder, instruction, schedule: draft.schedule.cleaned()? })
}

impl Routines {
    pub fn routines(&self) -> &[Routine] {
        &self.routines
    }

    pub fn find(&self, id: u64) -> Option<&Routine> {
        self.routines.iter().find(|routine| routine.id == id)
    }

    fn position(&self, id: u64) -> Result<usize, String> {
        self.routines.iter().position(|routine| routine.id == id).ok_or_else(|| UNKNOWN.to_string())
    }

    fn free(&self, name: &str, except: Option<u64>) -> Result<(), String> {
        let taken = self
            .routines
            .iter()
            .any(|routine| Some(routine.id) != except && routine.name.to_lowercase() == name.to_lowercase());
        if taken { Err(TAKEN.to_string()) } else { Ok(()) }
    }

    pub fn any_enabled(&self) -> bool {
        self.routines.iter().any(|routine| routine.enabled)
    }

    pub fn add(&mut self, draft: &Draft, now: u64, offset: Offset) -> Result<u64, String> {
        let Cleaned { name, folder, instruction, schedule } = clean(draft)?;
        self.free(&name, None)?;
        if self.routines.len() >= MAX_ROUTINES {
            return Err(TOO_MANY.to_string());
        }
        let id = self.routines.iter().map(|routine| routine.id).max().unwrap_or(0).max(self.next) + 1;
        self.next = id;
        let next_due = Some(schedule.first(now, offset));
        self.routines.push(Routine {
            id,
            name,
            folder,
            agent: draft.agent,
            instruction,
            schedule,
            enabled: true,
            missed: draft.missed,
            next_due,
            last_run: None,
            seen_due: None,
            history: Vec::new(),
        });
        Ok(id)
    }

    pub fn update(&mut self, id: u64, draft: &Draft, now: u64, offset: Offset) -> Result<(), String> {
        let at = self.position(id)?;
        let Cleaned { name, folder, instruction, schedule } = clean(draft)?;
        self.free(&name, Some(id))?;
        let routine = &mut self.routines[at];
        let rescheduled = routine.schedule != schedule;
        routine.name = name;
        routine.folder = folder;
        routine.agent = draft.agent;
        routine.instruction = instruction;
        routine.missed = draft.missed;
        routine.schedule = schedule;
        if rescheduled && routine.enabled {
            routine.next_due = Some(routine.schedule.first(now, offset));
        }
        Ok(())
    }

    pub fn set_enabled(&mut self, id: u64, enabled: bool, now: u64, offset: Offset) -> Result<(), String> {
        let at = self.position(id)?;
        let routine = &mut self.routines[at];
        if routine.enabled == enabled {
            return Ok(());
        }
        routine.enabled = enabled;
        routine.next_due = enabled.then(|| routine.schedule.first(now, offset));
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let at = self.position(id)?;
        self.routines.remove(at);
        Ok(())
    }

    pub fn links(&self) -> HashMap<AgentId, (u64, RunResult)> {
        self.routines
            .iter()
            .flat_map(|routine| {
                routine.history.iter().filter_map(|run| run.agent.map(|agent| (agent, (routine.id, run.result))))
            })
            .collect()
    }

    pub fn running(&self) -> Vec<(u64, u64, Option<AgentId>)> {
        self.routines
            .iter()
            .flat_map(|routine| {
                routine
                    .history
                    .iter()
                    .filter(|run| run.result == RunResult::Running)
                    .map(|run| (routine.id, run.at, run.agent))
            })
            .collect()
    }

    pub fn claim_due(&mut self, now: u64, offset: Offset, limit: usize) -> Vec<Routine> {
        let mut claimed = Vec::new();
        for routine in self.routines.iter_mut().filter(|routine| routine.due(now)) {
            let Some(due) = routine.next_due else { continue };
            let seen = match routine.seen_due {
                Some(seen) if seen >= due => seen,
                _ => now,
            };
            routine.seen_due = Some(seen);
            if claimed.len() >= limit {
                continue;
            }
            routine.seen_due = None;
            routine.next_due = Some(routine.schedule.after(due, now, offset));
            let missed = seen - due > ON_TIME_MS;
            if missed && routine.missed == Missed::Skip {
                continue;
            }
            if routine.running() {
                routine.record(Run {
                    result: RunResult::SkippedRunning,
                    note: SKIPPED_NOTE.to_string(),
                    ..Run::started(now)
                });
                continue;
            }
            routine.last_run = Some(now);
            routine.record(Run::started(now));
            claimed.push(routine.clone());
        }
        claimed
    }

    pub fn claim_now(&mut self, id: u64, now: u64) -> Result<Routine, String> {
        let at = self.position(id)?;
        let routine = &mut self.routines[at];
        if routine.running() {
            return Err(BUSY.to_string());
        }
        routine.last_run = Some(now);
        routine.record(Run::started(now));
        Ok(routine.clone())
    }

    fn run_mut(&mut self, id: u64, at: u64) -> Option<&mut Run> {
        self.routines
            .iter_mut()
            .find(|routine| routine.id == id)?
            .history
            .iter_mut()
            .find(|run| run.at == at && run.result == RunResult::Running)
    }

    pub fn attach(&mut self, id: u64, at: u64, agent: AgentId) {
        if let Some(run) = self.run_mut(id, at) {
            run.agent = Some(agent);
        }
    }

    pub fn fail(&mut self, id: u64, at: u64, note: &str) {
        if let Some(run) = self.run_mut(id, at) {
            run.end(RunResult::Failed, note.chars().take(MAX_NOTE_CHARS).collect());
        }
    }

    pub fn failures(&mut self) -> Vec<Failure> {
        let mut found = Vec::new();
        for routine in &mut self.routines {
            for run in routine.history.iter_mut().filter(|run| run.pending_alert) {
                run.pending_alert = false;
                found.push(Failure {
                    routine: routine.id,
                    name: routine.name.clone(),
                    folder: routine.folder.clone(),
                    kind: routine.agent,
                    run: run.clone(),
                });
            }
        }
        found
    }

    pub fn has_failures(&self) -> bool {
        self.routines.iter().any(|routine| routine.history.iter().any(|run| run.pending_alert))
    }

    pub fn stale_agents(&self, settled: &[u64]) -> Vec<AgentId> {
        self.routines
            .iter()
            .filter(|routine| settled.contains(&routine.id))
            .flat_map(|routine| routine.history.iter().skip(KEEP_AGENTS))
            .filter(|run| run.result != RunResult::Running)
            .filter_map(|run| run.agent)
            .collect()
    }

    pub fn settle(&mut self, now: u64, verdicts: &HashMap<AgentId, (RunResult, String)>) -> Vec<u64> {
        let mut settled = Vec::new();
        for routine in &mut self.routines {
            let limit = routine.run_limit();
            let before = settled.len();
            for run in routine.history.iter_mut().filter(|run| run.result == RunResult::Running) {
                let age = now.saturating_sub(run.at);
                match run.agent {
                    Some(agent) => {
                        if let Some((result, note)) = verdicts.get(&agent) {
                            run.end(*result, note.clone());
                        } else if age > limit {
                            run.end(RunResult::Failed, format!("still running after {}h", limit / HOUR_MS));
                        }
                    }
                    None if age > START_LIMIT_MS => run.end(RunResult::Failed, NEVER_STARTED.to_string()),
                    None => {}
                }
                if run.result != RunResult::Running && settled.len() == before {
                    settled.push(routine.id);
                }
            }
        }
        settled
    }
}

pub fn agent_name(routine: &str, at: u64, offset_ms: i64, taken: impl Fn(&str) -> bool) -> String {
    let local = u64::try_from(i64::try_from(at).unwrap_or(i64::MAX).saturating_add(offset_ms)).unwrap_or(0);
    let (year, month, day) = civil_date_from_ms(local);
    let base = format!("{routine} {year:04}-{month:02}-{day:02}");
    if !taken(&base) {
        return base;
    }
    (2..).map(|number| format!("{base}-{number}")).find(|name| !taken(name)).unwrap_or(base)
}

pub fn verdict(state: AgentState, since: u64, now: u64, test: Option<&TestReport>) -> Option<(RunResult, String)> {
    match state {
        AgentState::Exited | AgentState::Lost => Some((RunResult::Failed, STOPPED.to_string())),
        AgentState::Done if now.saturating_sub(since) >= SETTLE_AFTER_MS => match test.map(|report| report.state) {
            None => Some((RunResult::Done, String::new())),
            Some(TestState::Running) => None,
            Some(TestState::Passed) => Some((RunResult::Passed, String::new())),
            Some(TestState::Failed) => Some((RunResult::TestsFailed, TESTS_FAILED.to_string())),
            Some(TestState::Untrusted) => Some((RunResult::Done, NOT_TRUSTED.to_string())),
        },
        _ => None,
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = std::fs::metadata(path(home)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn edit<T>(home: &Home, change: impl FnOnce(&mut Routines) -> Result<T, String>) -> Result<(Routines, T), String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let before = load(home);
    let mut routines = before.clone();
    let made = change(&mut routines)?;
    if routines != before {
        save(home, &routines).map_err(|err| format!("could not keep the routines: {err}"))?;
    }
    Ok((routines, made))
}

pub fn load(home: &Home) -> Routines {
    fsutil::read_json_opt::<Routines>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn save(home: &Home, routines: &Routines) -> io::Result<()> {
    if routines.routines.is_empty() && routines.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), routines)
}

pub fn claim_due(home: &Home, now: u64, offset: Offset, limit: usize) -> Result<Vec<Routine>, String> {
    if !load(home).routines.iter().any(|routine| routine.due(now)) {
        return Ok(Vec::new());
    }
    edit(home, |routines| Ok(routines.claim_due(now, offset, limit))).map(|(_, claimed)| claimed)
}

pub fn claim_now(home: &Home, id: u64, now: u64) -> Result<Routine, String> {
    edit(home, |routines| routines.claim_now(id, now)).map(|(_, claimed)| claimed)
}

pub fn attach(home: &Home, id: u64, at: u64, agent: AgentId) -> Result<(), String> {
    edit(home, |routines| {
        routines.attach(id, at, agent);
        Ok(())
    })
    .map(|_| ())
}

pub fn fail(home: &Home, id: u64, at: u64, note: &str) -> Result<(), String> {
    edit(home, |routines| {
        routines.fail(id, at, note);
        Ok(())
    })
    .map(|_| ())
}

pub fn settle(home: &Home, now: u64, verdicts: &HashMap<AgentId, (RunResult, String)>) -> Result<Vec<u64>, String> {
    edit(home, |routines| Ok(routines.settle(now, verdicts))).map(|(_, settled)| settled)
}

pub fn take_failures(home: &Home) -> Result<Vec<Failure>, String> {
    edit(home, |routines| Ok(routines.failures())).map(|(_, failures)| failures)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::now_ms;

    const HOUR: u64 = HOUR_MS;
    const DAY: u64 = DAY_MS;
    const NOON: u64 = 20_000 * DAY + 12 * HOUR;

    fn utc(_: u64) -> i64 {
        0
    }

    fn brasilia(_: u64) -> i64 {
        -3 * HOUR as i64
    }

    fn minutes(hour: u16, minute: u16) -> u16 {
        hour * 60 + minute
    }

    fn draft(name: &str, schedule: Schedule) -> Draft {
        Draft {
            name: name.into(),
            folder: "/work/app".into(),
            agent: AgentKind::Claude,
            instruction: "update the dependencies".into(),
            schedule,
            missed: Missed::Skip,
        }
    }

    fn daily(hour: u16) -> Schedule {
        Schedule::Daily { at: minutes(hour, 0) }
    }

    fn one(schedule: Schedule, missed: Missed, now: u64) -> Routines {
        let mut routines = Routines::default();
        routines.add(&Draft { missed, ..draft("Nightly", schedule) }, now, &utc).unwrap();
        routines
    }

    #[test]
    fn a_daily_routine_runs_at_the_next_clock_time_of_the_computer() {
        let schedule = daily(9);
        assert_eq!(schedule.first(NOON, &utc), NOON + 21 * HOUR, "today's 9:00 has passed, so tomorrow");
        assert_eq!(schedule.first(NOON - 4 * HOUR, &utc), NOON - 3 * HOUR, "8:00 still has today's 9:00 ahead");
        assert_eq!(schedule.first(NOON - 3 * HOUR, &utc), NOON + 21 * HOUR, "exactly 9:00 waits for the next day");
        let at_home = schedule.first(NOON, &brasilia);
        assert_eq!(at_home, NOON + 21 * HOUR + 3 * HOUR, "9:00 in Brasilia is 12:00 UTC");
        assert_eq!(Schedule::Daily { at: 0 }.first(NOON, &brasilia), 20_001 * DAY + 3 * HOUR);
    }

    #[test]
    fn a_weekday_routine_waits_for_the_next_chosen_day() {
        let monday = 20_000 * DAY + (7 - weekday(20_000) as u64 + 1) % 7 * DAY;
        assert_eq!(weekday(i64::try_from(monday / DAY).unwrap()), 1);
        let schedule = Schedule::Weekdays { days: vec![1, 3, 5], at: minutes(9, 30) };
        let nine_thirty = monday + 9 * HOUR + 30 * 60_000;
        assert_eq!(schedule.first(monday, &utc), nine_thirty, "Monday morning is still ahead");
        assert_eq!(schedule.first(nine_thirty, &utc), nine_thirty + 2 * DAY, "Wednesday after Monday");
        assert_eq!(schedule.first(nine_thirty + 2 * DAY, &utc), nine_thirty + 4 * DAY, "Friday after Wednesday");
        assert_eq!(schedule.first(nine_thirty + 4 * DAY, &utc), nine_thirty + 7 * DAY, "back to Monday after Friday");
        let sunday_only = Schedule::Weekdays { days: vec![0], at: 0 };
        assert_eq!(weekday(i64::try_from(sunday_only.first(monday, &utc) / DAY).unwrap()), 0);
    }

    #[test]
    fn an_every_n_hours_routine_keeps_its_rhythm_and_never_returns_a_moment_in_the_past() {
        let schedule = Schedule::Every { hours: 6 };
        assert_eq!(schedule.first(NOON, &utc), NOON + 6 * HOUR);
        let due = NOON;
        assert_eq!(schedule.after(due, NOON + 1, &utc), NOON + 6 * HOUR, "on time, the next slot");
        assert_eq!(schedule.after(due, NOON + 6 * HOUR, &utc), NOON + 12 * HOUR, "a slot reached counts as taken");
        assert_eq!(schedule.after(due, NOON + 20 * HOUR, &utc), NOON + 24 * HOUR, "slept through three slots");
        assert_eq!(schedule.after(due + HOUR, due, &utc), due + HOUR, "not due yet leaves it alone");
    }

    #[test]
    fn the_clock_changing_for_summer_time_moves_the_run_with_the_wall_clock() {
        let switch = NOON;
        let new_york = move |utc: u64| if utc < switch { -5 * HOUR as i64 } else { -4 * HOUR as i64 };
        let nine = daily(9);
        let before = switch - 30 * HOUR;
        let first = nine.first(before, &new_york);
        let second = nine.first(first, &new_york);
        assert_eq!(first, switch - 22 * HOUR, "9:00 at UTC-5 is 14:00 UTC, still before the change");
        assert_eq!(second - first, 23 * HOUR, "the day of the change is one hour shorter in UTC");
        assert_eq!(second % DAY, 13 * HOUR, "9:00 at UTC-4 is 13:00 UTC");
    }

    #[test]
    fn a_time_that_does_not_exist_or_happens_twice_still_runs_once() {
        let change = 20_000 * DAY + 7 * HOUR;
        let spring = move |utc: u64| if utc < change { -5 * HOUR as i64 } else { -4 * HOUR as i64 };
        let gap = Schedule::Daily { at: minutes(2, 30) };
        let ran = gap.first(change - 6 * HOUR, &spring);
        assert_eq!(ran, change + 30 * 60_000, "2:30 never happens, so it runs when the clock reaches 3:30");
        let fall = move |utc: u64| if utc < change { -4 * HOUR as i64 } else { -5 * HOUR as i64 };
        let twice = Schedule::Daily { at: minutes(2, 30) };
        let first = twice.first(change - 12 * HOUR, &fall);
        assert_eq!(first, change - 30 * 60_000, "2:30 happens twice and the first one wins");
        assert!(twice.first(first, &fall) > first + 20 * HOUR, "the second 2:30 does not run it again");
    }

    #[test]
    fn a_routine_needs_a_name_a_folder_an_instruction_an_ai_agent_and_a_valid_schedule() {
        let mut routines = Routines::default();
        let mut add = |change: &dyn Fn(&mut Draft)| {
            let mut next = draft("Nightly", daily(9));
            change(&mut next);
            routines.add(&next, NOON, &utc)
        };
        assert_eq!(add(&|d| d.name = "  ".into()).unwrap_err(), EMPTY_NAME);
        assert_eq!(add(&|d| d.name = "a".repeat(MAX_NAME_CHARS + 1)).unwrap_err(), NAME_TOO_LONG);
        assert_eq!(add(&|d| d.folder = String::new()).unwrap_err(), NO_FOLDER);
        assert_eq!(add(&|d| d.folder = "f".repeat(MAX_FOLDER_CHARS + 1)).unwrap_err(), FOLDER_TOO_LONG);
        assert_eq!(add(&|d| d.instruction = "\n".into()).unwrap_err(), NO_INSTRUCTION);
        assert_eq!(add(&|d| d.instruction = "i".repeat(MAX_INSTRUCTION_CHARS + 1)).unwrap_err(), INSTRUCTION_TOO_LONG);
        assert_eq!(add(&|d| d.agent = AgentKind::Terminal).unwrap_err(), NOT_AI);
        assert_eq!(add(&|d| d.schedule = Schedule::Daily { at: MINUTES_PER_DAY }).unwrap_err(), BAD_TIME);
        assert_eq!(add(&|d| d.schedule = Schedule::Every { hours: 0 }).unwrap_err(), BAD_HOURS);
        assert_eq!(add(&|d| d.schedule = Schedule::Every { hours: 25 }).unwrap_err(), BAD_HOURS);
        assert_eq!(add(&|d| d.schedule = Schedule::Weekdays { days: vec![], at: 0 }).unwrap_err(), NO_DAYS);
        assert_eq!(add(&|d| d.schedule = Schedule::Weekdays { days: vec![7], at: 0 }).unwrap_err(), BAD_DAY);
        assert_eq!(add(&|d| d.schedule = Schedule::Weekdays { days: vec![1], at: 1_440 }).unwrap_err(), BAD_TIME);
        assert!(add(&|d| d.name = "é".repeat(MAX_NAME_CHARS)).is_ok(), "the limit counts characters");
        assert_eq!(routines.routines().len(), 1);
    }

    #[test]
    fn a_new_routine_starts_enabled_with_its_first_run_set_and_weekdays_are_sorted() {
        let mut routines = Routines::default();
        let id =
            routines.add(&draft(" Weekly ", Schedule::Weekdays { days: vec![5, 1, 5], at: 60 }), NOON, &utc).unwrap();
        let routine = routines.find(id).unwrap();
        assert_eq!(routine.name, "Weekly");
        assert!(routine.enabled && routine.history.is_empty() && routine.last_run.is_none());
        assert_eq!(routine.schedule, Schedule::Weekdays { days: vec![1, 5], at: 60 });
        assert!(routine.next_due.unwrap() > NOON);
    }

    #[test]
    fn names_are_unique_ignoring_case_and_the_number_of_routines_is_bounded() {
        let mut routines = Routines::default();
        routines.add(&draft("Nightly", daily(2)), NOON, &utc).unwrap();
        assert_eq!(routines.add(&draft("nightly", daily(3)), NOON, &utc).unwrap_err(), TAKEN);
        for number in 1..MAX_ROUTINES {
            routines.add(&draft(&format!("routine {number}"), daily(3)), NOON, &utc).unwrap();
        }
        assert_eq!(routines.add(&draft("one more", daily(3)), NOON, &utc).unwrap_err(), TOO_MANY);
        assert_eq!(routines.routines().len(), MAX_ROUTINES);
    }

    #[test]
    fn editing_reschedules_only_when_the_schedule_changes_and_keeps_the_history() {
        let mut routines = one(daily(9), Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        let due = routines.routines()[0].next_due;
        routines.claim_now(id, NOON).unwrap();
        routines.update(id, &Draft { name: "Renamed".into(), ..draft("x", daily(9)) }, NOON + 5, &utc).unwrap();
        assert_eq!(routines.routines()[0].next_due, due, "the same schedule keeps its next run");
        assert_eq!(routines.routines()[0].history.len(), 1);
        routines.update(id, &draft("Renamed", daily(23)), NOON + 5, &utc).unwrap();
        assert_ne!(routines.routines()[0].next_due, due);
        assert_eq!(routines.update(99, &draft("x", daily(1)), NOON, &utc).unwrap_err(), UNKNOWN);
        let other = routines.add(&draft("Other", daily(4)), NOON, &utc).unwrap();
        assert_eq!(routines.update(other, &draft("renamed", daily(4)), NOON, &utc).unwrap_err(), TAKEN);
    }

    #[test]
    fn turning_a_routine_off_clears_its_next_run_and_on_again_counts_from_now() {
        let mut routines = one(daily(9), Missed::RunOnOpen, NOON);
        let id = routines.routines()[0].id;
        routines.set_enabled(id, false, NOON, &utc).unwrap();
        assert_eq!(routines.routines()[0].next_due, None);
        assert!(routines.claim_due(NOON + 30 * DAY, &utc, 2).is_empty(), "a routine that is off never runs");
        assert!(!routines.any_enabled());
        routines.set_enabled(id, true, NOON + 30 * DAY, &utc).unwrap();
        assert!(
            routines.routines()[0].next_due.unwrap() > NOON + 30 * DAY,
            "it does not owe the runs it missed while off"
        );
        assert!(routines.any_enabled());
        assert_eq!(routines.set_enabled(99, true, NOON, &utc).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn a_routine_that_is_due_runs_once_on_time_and_waits_for_the_next_slot() {
        let mut routines = one(Schedule::Every { hours: 2 }, Missed::Skip, NOON);
        let due = routines.routines()[0].next_due.unwrap();
        assert!(routines.claim_due(due - 1, &utc, 2).is_empty(), "not yet");
        let claimed = routines.claim_due(due + 40_000, &utc, 2);
        assert_eq!(claimed.len(), 1);
        let routine = &routines.routines()[0];
        assert_eq!(routine.next_due, Some(due + 2 * HOUR));
        assert_eq!(routine.last_run, Some(due + 40_000));
        assert_eq!(routine.history[0], Run::started(due + 40_000));
        assert!(routines.claim_due(due + 50_000, &utc, 2).is_empty(), "the same slot is not claimed twice");
    }

    #[test]
    fn a_run_missed_while_the_computer_was_off_follows_the_policy_and_never_runs_twice() {
        let late = ON_TIME_MS + 1;
        let mut run = one(Schedule::Every { hours: 1 }, Missed::RunOnOpen, NOON);
        let due = run.routines()[0].next_due.unwrap();
        let claimed = run.claim_due(due + 10 * HOUR + late, &utc, 2);
        assert_eq!(claimed.len(), 1, "ten slots missed, one catch-up");
        assert!(run.routines()[0].next_due.unwrap() > due + 10 * HOUR + late, "and the next one is in the future");
        assert!(run.claim_due(due + 10 * HOUR + late + 1, &utc, 2).is_empty());
        let mut skip = one(Schedule::Every { hours: 1 }, Missed::Skip, NOON);
        assert!(skip.claim_due(due + 10 * HOUR + late, &utc, 2).is_empty(), "skipped");
        assert!(skip.routines()[0].history.is_empty(), "a skipped run leaves no trace and starts nothing");
        assert!(skip.routines()[0].next_due.unwrap() > due + 10 * HOUR + late, "but the schedule moves on");
        let mut slept = one(daily(9), Missed::Skip, NOON);
        let nine = slept.routines()[0].next_due.unwrap();
        assert_eq!(slept.claim_due(nine + ON_TIME_MS, &utc, 2).len(), 1, "waking a few minutes late still runs it");
    }

    #[test]
    fn a_delay_caused_by_the_launch_cap_never_counts_as_missed() {
        let mut routines = Routines::default();
        for number in 0..30 {
            routines
                .add(&Draft { missed: Missed::Skip, ..draft(&format!("Nightly {number}"), daily(9)) }, NOON, &utc)
                .unwrap();
        }
        let nine = routines.routines()[0].next_due.unwrap();
        let mut started = 0;
        let mut now = nine;
        while now < nine + 20 * 60_000 {
            started += routines.claim_due(now, &utc, 2).len();
            now += 30_000;
        }
        assert_eq!(started, 30, "every routine runs even when the cap spreads them over more than five minutes");
        assert!(routines.routines().iter().all(|routine| routine.history.len() == 1));
    }

    #[test]
    fn a_routine_whose_last_run_is_still_working_is_not_started_again() {
        let mut routines = one(Schedule::Every { hours: 1 }, Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        let due = routines.routines()[0].next_due.unwrap();
        assert_eq!(routines.claim_due(due, &utc, 2).len(), 1);
        let next = routines.routines()[0].next_due.unwrap();
        assert!(routines.claim_due(next, &utc, 2).is_empty());
        let history = &routines.routines()[0].history;
        assert_eq!(history[0].result, RunResult::SkippedRunning);
        assert_eq!(history[0].note, "still running");
        assert_eq!(history[1].result, RunResult::Running);
        assert_eq!(routines.claim_now(id, next + 1).unwrap_err(), BUSY, "run now is refused too");
        routines.attach(id, due, 7);
        routines.settle(next, &HashMap::new());
        assert!(routines.routines()[0].running(), "a run that is still working stays so");
        routines.settle(next + 1, &HashMap::from([(7, (RunResult::Passed, String::new()))]));
        assert!(!routines.routines()[0].running());
        assert!(routines.claim_now(id, next + 2).is_ok(), "once it finished it can run again");
    }

    #[test]
    fn the_history_keeps_the_last_twenty_runs_newest_first() {
        let mut routines = one(daily(9), Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        for number in 1..=MAX_HISTORY as u32 + 5 {
            let at = NOON + u64::from(number);
            routines.claim_now(id, at).unwrap();
            routines.attach(id, at, number);
            routines.settle(at, &HashMap::from([(number, (RunResult::Passed, String::new()))]));
        }
        let history = &routines.routines()[0].history;
        assert_eq!(history.len(), MAX_HISTORY);
        assert_eq!(history[0].agent, Some(MAX_HISTORY as u32 + 5));
        assert_eq!(history[MAX_HISTORY - 1].agent, Some(6));
    }

    #[test]
    fn a_run_whose_agent_never_appeared_is_failed_after_a_while_and_a_start_that_failed_says_why() {
        let mut routines = one(daily(9), Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        routines.claim_now(id, NOON).unwrap();
        routines.settle(NOON + START_LIMIT_MS, &HashMap::new());
        assert!(routines.routines()[0].running(), "the start may still be going on");
        routines.settle(NOON + START_LIMIT_MS + 1, &HashMap::new());
        let run = &routines.routines()[0].history[0];
        assert_eq!((run.result, run.note.as_str()), (RunResult::Failed, NEVER_STARTED));
        routines.claim_now(id, NOON + 9).unwrap();
        routines.fail(id, NOON + 9, &"x".repeat(500));
        let run = &routines.routines()[0].history[0];
        assert_eq!(run.result, RunResult::Failed);
        assert_eq!(run.note.chars().count(), MAX_NOTE_CHARS);
        routines.fail(id, NOON + 9, "again");
        assert_eq!(routines.routines()[0].history[0].note.chars().count(), MAX_NOTE_CHARS, "a settled run is final");
    }

    #[test]
    fn a_run_names_its_agent_after_the_routine_and_the_local_date_and_never_repeats_a_name() {
        let at = 20_000 * DAY + 2 * HOUR;
        assert_eq!(agent_name("Nightly", at, 0, |_| false), "Nightly 2024-10-04");
        assert_eq!(agent_name("Nightly", at, -3 * HOUR as i64, |_| false), "Nightly 2024-10-03", "the date at home");
        let taken = |name: &str| name == "Nightly 2024-10-04" || name == "Nightly 2024-10-04-2";
        assert_eq!(agent_name("Nightly", at, 0, taken), "Nightly 2024-10-04-3");
        let longest = agent_name(&"é".repeat(MAX_NAME_CHARS), at, 0, |_| false);
        assert!(longest.chars().count() + 3 <= crate::model::MAX_AGENT_NAME_LEN, "{longest}");
    }

    fn report(state: TestState) -> TestReport {
        TestReport { state, command: "cargo test".into(), started_at_ms: 1, finished_at_ms: Some(2), code: Some(0) }
    }

    #[test]
    fn the_verdict_waits_for_the_tests_and_separates_passing_failing_and_stopped_runs() {
        let now = 100_000;
        let ended = now - SETTLE_AFTER_MS;
        let said = |state, since, test: Option<TestReport>| verdict(state, since, now, test.as_ref());
        assert_eq!(said(AgentState::Working, 0, None), None);
        assert_eq!(said(AgentState::Paused, 0, None), None, "waiting on the user is not the end");
        assert_eq!(said(AgentState::Done, now - 1, None), None, "the tests may not have started yet");
        assert_eq!(said(AgentState::Done, ended, Some(report(TestState::Running))), None);
        assert_eq!(said(AgentState::Done, ended, None), Some((RunResult::Done, String::new())), "no test command");
        assert_eq!(
            said(AgentState::Done, ended, Some(report(TestState::Passed))),
            Some((RunResult::Passed, String::new()))
        );
        assert_eq!(
            said(AgentState::Done, ended, Some(report(TestState::Failed))),
            Some((RunResult::TestsFailed, TESTS_FAILED.to_string()))
        );
        assert_eq!(
            said(AgentState::Done, ended, Some(report(TestState::Untrusted))),
            Some((RunResult::Done, NOT_TRUSTED.to_string()))
        );
        for state in [AgentState::Exited, AgentState::Lost] {
            assert_eq!(said(state, 0, None), Some((RunResult::Failed, STOPPED.to_string())));
        }
        assert!(RunResult::TestsFailed.is_failure() && RunResult::Failed.is_failure());
        assert!(
            !RunResult::Passed.is_failure() && !RunResult::Done.is_failure() && !RunResult::SkippedRunning.is_failure()
        );
    }

    #[test]
    fn links_name_the_routine_and_result_of_every_agent_a_routine_started() {
        let mut routines = one(daily(9), Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        routines.claim_now(id, NOON).unwrap();
        routines.attach(id, NOON, 4);
        routines.settle(NOON, &HashMap::from([(4, (RunResult::TestsFailed, TESTS_FAILED.into()))]));
        routines.claim_now(id, NOON + 1).unwrap();
        routines.attach(id, NOON + 1, 5);
        let links = routines.links();
        assert_eq!(links.get(&4), Some(&(id, RunResult::TestsFailed)));
        assert_eq!(links.get(&5), Some(&(id, RunResult::Running)));
        assert_eq!(links.len(), 2);
        assert_eq!(routines.running(), vec![(id, NOON + 1, Some(5))]);
    }

    #[test]
    fn the_wire_format_is_camel_case_and_an_old_file_still_reads() {
        let mut routines = Routines::default();
        routines.add(&draft("Nightly", Schedule::Weekdays { days: vec![1], at: 540 }), NOON, &utc).unwrap();
        let sent = serde_json::to_value(routines.routines()).unwrap();
        assert_eq!(sent[0]["schedule"], serde_json::json!({"kind": "weekdays", "days": [1], "at": 540}));
        assert_eq!(sent[0]["missed"], "skip");
        assert_eq!(sent[0]["agent"], "claude");
        assert!(sent[0].get("nextDue").is_some() && sent[0].get("lastRun").is_some());
        let every: Schedule = serde_json::from_str(r#"{"kind":"every","hours":6}"#).unwrap();
        assert_eq!(every, Schedule::Every { hours: 6 });
        let run = serde_json::to_value(Run { agent: Some(2), result: RunResult::TestsFailed, ..Run::started(1) });
        assert_eq!(run.unwrap(), serde_json::json!({"at": 1, "agent": 2, "result": "testsFailed"}));
        let old: Routine = serde_json::from_str(
            r#"{"id":1,"name":"n","folder":"/w","agent":"codex","instruction":"i","schedule":{"kind":"daily","at":60},"enabled":true}"#,
        )
        .unwrap();
        assert_eq!((old.missed, old.next_due, old.history.len()), (Missed::Skip, None, 0));
    }

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-routines-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    #[test]
    fn the_routines_survive_a_restart_and_an_empty_list_leaves_no_file() {
        let home = temp_home("persist");
        assert_eq!(load(&home), Routines::default());
        let (kept, id) = edit(&home, |routines| routines.add(&draft("Nightly", daily(2)), NOON, &utc)).unwrap();
        assert_eq!(load(&home), kept);
        edit(&home, |routines| routines.remove(id)).unwrap();
        assert!(load(&home).routines().is_empty());
        assert_eq!(edit(&home, |routines| routines.remove(id)).unwrap_err(), UNKNOWN);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn an_empty_list_keeps_the_counter_so_a_new_routine_never_reuses_an_old_id() {
        let home = temp_home("counter");
        let (_, first) = edit(&home, |routines| routines.add(&draft("Nightly", daily(2)), NOON, &utc)).unwrap();
        edit(&home, |routines| routines.remove(first)).unwrap();
        let (_, second) = edit(&home, |routines| routines.add(&draft("Nightly", daily(2)), NOON, &utc)).unwrap();
        assert!(second > first, "{second} reuses {first}");
        edit(&home, |routines| routines.remove(second)).unwrap();
        assert_eq!(load(&home).next, second);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_failed_change_or_one_that_changes_nothing_writes_nothing() {
        let home = temp_home("quiet");
        edit(&home, |routines| routines.add(&draft("One", daily(2)), NOON, &utc)).unwrap();
        let before = std::fs::read(path(&home)).unwrap();
        assert!(edit(&home, |routines| routines.add(&draft("one", daily(3)), NOON, &utc)).is_err());
        assert_eq!(std::fs::read(path(&home)).unwrap(), before);
        let modified = std::fs::metadata(path(&home)).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(claim_due(&home, NOON, &utc, 2).unwrap().is_empty());
        edit(&home, |routines| {
            routines.settle(NOON, &HashMap::new());
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::metadata(path(&home)).unwrap().modified().unwrap(), modified, "nothing was rewritten");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_damaged_file_means_no_routines() {
        let home = temp_home("damaged");
        std::fs::write(path(&home), "{ not json").unwrap();
        assert_eq!(load(&home), Routines::default());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn two_processes_looking_at_the_same_due_routine_start_it_exactly_once() {
        let home = temp_home("once");
        let (_, id) =
            edit(&home, |routines| routines.add(&draft("Nightly", Schedule::Every { hours: 1 }), NOON, &utc)).unwrap();
        let due = load(&home).routines()[0].next_due.unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let (home, start) = (home.clone(), std::sync::Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    claim_due(&home, due + 1_000, &utc, 2)
                })
            })
            .collect();
        let claimed: usize =
            workers.into_iter().map(|worker| worker.join().unwrap().map_or(0, |list| list.len())).sum();
        assert_eq!(claimed, 1, "the file lock lets one process claim the run");
        let routine = load(&home).routines()[0].clone();
        assert_eq!(routine.history.len(), 1);
        assert_eq!(routine.last_run, Some(due + 1_000));
        assert_eq!(routine.next_due, Some(due + HOUR));
        assert_eq!(routine.id, id);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn settling_through_the_file_marks_the_run_and_an_attach_after_it_changes_nothing() {
        let home = temp_home("settle");
        let (_, id) = edit(&home, |routines| routines.add(&draft("Nightly", daily(2)), NOON, &utc)).unwrap();
        let claimed = claim_now(&home, id, NOON).unwrap();
        assert_eq!(claimed.last_run, Some(NOON));
        attach(&home, id, NOON, 9).unwrap();
        settle(&home, NOON + 1, &HashMap::from([(9, (RunResult::Passed, String::new()))])).unwrap();
        attach(&home, id, NOON, 10).unwrap();
        let run = load(&home).routines()[0].history[0].clone();
        assert_eq!((run.agent, run.result), (Some(9), RunResult::Passed));
        assert_eq!(claim_now(&home, 99, NOON).unwrap_err(), UNKNOWN);
        let _ = std::fs::remove_dir_all(home.root());
    }

    fn started(routines: &mut Routines, id: u64, at: u64, agent: AgentId) {
        routines.claim_now(id, at).unwrap();
        routines.attach(id, at, agent);
    }

    #[test]
    fn a_run_that_is_still_working_is_never_pushed_out_of_the_history() {
        let mut routines = one(Schedule::Every { hours: 1 }, Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        started(&mut routines, id, NOON, 7);
        for slot in 1..=MAX_HISTORY as u64 + 5 {
            routines.claim_due(routines.routines()[0].next_due.unwrap() + slot, &utc, 2);
        }
        let history = &routines.routines()[0].history;
        assert_eq!(history.len(), MAX_HISTORY);
        assert_eq!(history[history.len() - 1].result, RunResult::Running, "the link to the live agent stays");
        assert!(routines.routines()[0].running(), "so no second agent is started");
        assert_eq!(routines.running(), vec![(id, NOON, Some(7))]);
        assert_eq!(routines.claim_now(id, NOON + 9 * HOUR).unwrap_err(), BUSY);
    }

    #[test]
    fn a_run_still_going_after_twice_its_interval_or_six_hours_fails_and_the_routine_goes_on() {
        let hourly = one(Schedule::Every { hours: 1 }, Missed::Skip, NOON).routines()[0].clone();
        let daily = one(daily(9), Missed::Skip, NOON).routines()[0].clone();
        assert_eq!(hourly.run_limit(), 6 * HOUR, "short intervals get six hours");
        assert_eq!(daily.run_limit(), 2 * DAY, "a daily routine gets two days");
        let mut routines = one(Schedule::Every { hours: 1 }, Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        started(&mut routines, id, NOON, 7);
        assert_eq!(routines.settle(NOON + 6 * HOUR, &HashMap::new()), Vec::<u64>::new());
        assert!(routines.routines()[0].running());
        assert_eq!(routines.settle(NOON + 6 * HOUR + 1, &HashMap::new()), vec![id]);
        let run = &routines.routines()[0].history[0];
        assert_eq!((run.result, run.note.as_str()), (RunResult::Failed, "still running after 6h"));
        assert!(!routines.routines()[0].running());
        assert!(routines.claim_now(id, NOON + 7 * HOUR).is_ok(), "the routine continues with a new run");
    }

    #[test]
    fn only_failed_runs_wait_for_an_alert_and_each_is_raised_once() {
        let mut routines = one(daily(9), Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        assert!(!routines.has_failures());
        started(&mut routines, id, NOON, 1);
        routines.settle(NOON, &HashMap::from([(1, (RunResult::Passed, String::new()))]));
        started(&mut routines, id, NOON + 1, 2);
        routines.settle(NOON + 1, &HashMap::from([(2, (RunResult::TestsFailed, TESTS_FAILED.into()))]));
        routines.claim_now(id, NOON + 2).unwrap();
        routines.fail(id, NOON + 2, "could not start the agent: /work/app is not inside a git repository");
        routines.claim_now(id, NOON + 3).unwrap();
        routines.settle(NOON + 3 + START_LIMIT_MS + 1, &HashMap::new());
        assert!(routines.has_failures());
        let raised = routines.failures();
        let notes: Vec<&str> = raised.iter().map(|failure| failure.run.note.as_str()).collect();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes.contains(&NEVER_STARTED) && notes.contains(&TESTS_FAILED));
        assert!(raised.iter().all(|failure| failure.routine == id && failure.name == "Nightly"));
        assert!(!routines.has_failures() && routines.failures().is_empty(), "raised once");
    }

    #[test]
    fn a_failure_waiting_for_its_alert_survives_a_restart_and_an_old_file_raises_nothing() {
        let home = temp_home("alerted");
        let (_, id) = edit(&home, |routines| routines.add(&draft("Nightly", daily(2)), NOON, &utc)).unwrap();
        claim_now(&home, id, NOON).unwrap();
        fail(&home, id, NOON, "boom").unwrap();
        assert!(load(&home).has_failures(), "the flag is on disk");
        assert_eq!(take_failures(&home).unwrap().len(), 1);
        assert!(take_failures(&home).unwrap().is_empty());
        assert!(!load(&home).has_failures());
        let old: Run = serde_json::from_str(r#"{"at":1,"agent":2,"result":"failed","note":"x"}"#).unwrap();
        assert!(!old.pending_alert, "a failure from before this version is not announced again");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn at_most_the_given_number_of_due_routines_start_per_check_and_the_rest_wait_their_turn() {
        let mut routines = Routines::default();
        for number in 0..5 {
            let draft =
                Draft { missed: Missed::RunOnOpen, ..draft(&format!("r{number}"), Schedule::Every { hours: 1 }) };
            routines.add(&draft, NOON, &utc).unwrap();
        }
        let late = NOON + HOUR + ON_TIME_MS + 1;
        let names = |claimed: Vec<Routine>| claimed.into_iter().map(|routine| routine.name).collect::<Vec<_>>();
        assert_eq!(names(routines.claim_due(late, &utc, 2)), vec!["r0", "r1"]);
        assert_eq!(names(routines.claim_due(late + 1, &utc, 2)), vec!["r2", "r3"]);
        assert_eq!(names(routines.claim_due(late + 2, &utc, 2)), vec!["r4"]);
        assert!(routines.claim_due(late + 3, &utc, 2).is_empty());
        assert!(routines.routines().iter().all(|routine| routine.history.len() == 1));
    }

    #[test]
    fn the_agents_of_runs_older_than_the_last_ten_are_the_stale_ones_and_a_working_run_never_is() {
        let mut routines = one(daily(9), Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        for number in 1..=13u32 {
            let at = NOON + u64::from(number);
            started(&mut routines, id, at, number);
            routines.settle(at, &HashMap::from([(number, (RunResult::Passed, String::new()))]));
        }
        routines.routines[0].history[11].result = RunResult::Running;
        assert_eq!(routines.stale_agents(&[id]), vec![3, 1], "agent 2 is still working");
        assert!(routines.stale_agents(&[id + 1]).is_empty(), "only the routines that just settled are looked at");
        assert!(routines.stale_agents(&[]).is_empty());
    }

    #[test]
    fn the_summary_carries_what_the_list_needs_and_none_of_the_instruction_or_history() {
        let mut routines = one(Schedule::Every { hours: 6 }, Missed::Skip, NOON);
        let id = routines.routines()[0].id;
        assert_eq!(routines.routines()[0].summary().last, None);
        started(&mut routines, id, NOON, 4);
        let summary = routines.routines()[0].summary();
        assert_eq!(summary.last, Some(LastRun { at: NOON, agent: Some(4), result: RunResult::Running }));
        assert!(summary.running && summary.enabled);
        let sent = serde_json::to_value(&summary).unwrap();
        assert_eq!(sent["last"], serde_json::json!({"at": NOON, "agent": 4, "result": "running"}));
        assert!(sent.get("instruction").is_none() && sent.get("history").is_none() && sent.get("folder").is_none());
        assert_eq!(sent["schedule"], serde_json::json!({"kind": "every", "hours": 6}));
        assert!(sent.get("nextDue").is_some());
    }
}
