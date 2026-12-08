use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::launch::takes_effort;
use crate::model::AgentKind;
use crate::models;
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::routines::{self, Missed, Offset, Routine, Run, Schedule};
use crate::util::now_ms;

pub const FILE: &str = "bots.json";
const LOCK_FILE: &str = "bots.lock";
const MIGRATED_FILE: &str = "bots.migrated";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub const MAX_BOTS: usize = 50;
pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_FOLDER_CHARS: usize = 1_024;
pub const MAX_INSTRUCTIONS_BYTES: usize = 32 * 1_024;
pub const MAX_SCHEDULES: usize = 8;
pub const MAX_CONNECTORS: usize = 20;
pub const MAX_CONNECTOR_CHARS: usize = 64;

const EMPTY_NAME: &str = "give the bot a name";
const NAME_TOO_LONG: &str = "a bot name can have up to 60 characters";
const NO_FOLDER: &str = "choose the folder of the bot";
const FOLDER_TOO_LONG: &str = "that folder path is too long";
const NO_INSTRUCTIONS: &str = "write what the bot should do";
const INSTRUCTIONS_TOO_LONG: &str = "the instructions can have up to 32768 bytes";
const NOT_AI: &str = "a bot needs an AI agent, not a terminal";
const BAD_MODEL: &str = "that model name is not valid";
const BAD_EFFORT: &str = "that effort level is not valid";
const NO_EFFORT: &str = "that agent has no effort setting";
const NO_TRIGGER: &str = "choose when the bot runs: by hand or on a schedule";
const TOO_MANY_SCHEDULES: &str = "a bot can have up to 8 schedules";
const BAD_CAP: &str = "the daily spending cap must be more than zero";
const TOO_MANY_CONNECTORS: &str = "a bot can have up to 20 connectors";
const BAD_CONNECTOR: &str = "that connector name is not valid";
const TAKEN: &str = "there is already a bot with that name";
const TOO_MANY: &str = "too many bots; delete some first";
const UNKNOWN: &str = "that bot no longer exists";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Autonomy {
    #[default]
    FolderOnly,
    AskBefore,
    FullAccess,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Triggers {
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub schedules: Vec<Schedule>,
}

impl Default for Triggers {
    fn default() -> Self {
        Triggers { manual: true, schedules: Vec::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    pub instructions: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub folder: String,
    #[serde(default = "keeps_memory")]
    pub memory: bool,
    #[serde(default)]
    pub autonomy: Autonomy,
    #[serde(default)]
    pub triggers: Triggers,
    #[serde(default)]
    pub connectors: Vec<String>,
    #[serde(default)]
    pub daily_cap: Option<u64>,
    #[serde(default)]
    pub missed: Missed,
}

fn keeps_memory() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Bot {
    pub id: u64,
    pub name: String,
    pub instructions: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub folder: String,
    #[serde(default = "keeps_memory")]
    pub memory: bool,
    #[serde(default)]
    pub autonomy: Autonomy,
    #[serde(default)]
    pub triggers: Triggers,
    #[serde(default)]
    pub connectors: Vec<String>,
    #[serde(default)]
    pub daily_cap: Option<u64>,
    pub enabled: bool,
    #[serde(default)]
    pub missed: Missed,
    #[serde(default)]
    pub next_due: Option<u64>,
    #[serde(default)]
    pub last_run: Option<u64>,
    #[serde(default)]
    pub history: Vec<Run>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl Bot {
    pub fn memory_dir(&self, home: &Home) -> PathBuf {
        home.bot_memory_dir(self.id)
    }

    fn from_routine(routine: &Routine, now: u64) -> Self {
        Bot {
            id: routine.id,
            name: routine.name.clone(),
            instructions: routine.instruction.clone(),
            agent: routine.agent,
            model: None,
            effort: None,
            folder: routine.folder.clone(),
            memory: true,
            autonomy: Autonomy::default(),
            triggers: Triggers { manual: true, schedules: vec![routine.schedule.clone()] },
            connectors: Vec::new(),
            daily_cap: None,
            enabled: routine.enabled,
            missed: routine.missed,
            next_due: routine.next_due,
            last_run: routine.last_run,
            history: routine.history.clone(),
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Bots {
    bots: Vec<Bot>,
    next: u64,
}

struct Cleaned {
    name: String,
    instructions: String,
    folder: String,
    model: Option<String>,
    effort: Option<String>,
    triggers: Triggers,
    connectors: Vec<String>,
}

fn clean_triggers(triggers: &Triggers) -> Result<Triggers, String> {
    if triggers.schedules.len() > MAX_SCHEDULES {
        return Err(TOO_MANY_SCHEDULES.to_string());
    }
    let mut schedules: Vec<Schedule> = Vec::new();
    for schedule in &triggers.schedules {
        let schedule = schedule.cleaned()?;
        if !schedules.contains(&schedule) {
            schedules.push(schedule);
        }
    }
    if !triggers.manual && schedules.is_empty() {
        return Err(NO_TRIGGER.to_string());
    }
    Ok(Triggers { manual: triggers.manual, schedules })
}

fn clean_connectors(connectors: &[String]) -> Result<Vec<String>, String> {
    if connectors.len() > MAX_CONNECTORS {
        return Err(TOO_MANY_CONNECTORS.to_string());
    }
    let mut kept: Vec<String> = Vec::new();
    for connector in connectors {
        let connector = connector.trim();
        if connector.is_empty() || connector.chars().count() > MAX_CONNECTOR_CHARS {
            return Err(BAD_CONNECTOR.to_string());
        }
        if !kept.iter().any(|known| known == connector) {
            kept.push(connector.to_string());
        }
    }
    Ok(kept)
}

fn clean(draft: &Draft) -> Result<Cleaned, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(EMPTY_NAME.to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NAME_TOO_LONG.to_string());
    }
    let folder = draft.folder.trim();
    if folder.is_empty() {
        return Err(NO_FOLDER.to_string());
    }
    if folder.chars().count() > MAX_FOLDER_CHARS {
        return Err(FOLDER_TOO_LONG.to_string());
    }
    let instructions = draft.instructions.trim();
    if instructions.is_empty() {
        return Err(NO_INSTRUCTIONS.to_string());
    }
    if instructions.len() > MAX_INSTRUCTIONS_BYTES {
        return Err(INSTRUCTIONS_TOO_LONG.to_string());
    }
    if !draft.agent.is_ai() {
        return Err(NOT_AI.to_string());
    }
    let model = draft.model.as_deref().map(str::trim).filter(|model| !model.is_empty());
    if model.is_some_and(|model| !models::is_valid_id(model)) {
        return Err(BAD_MODEL.to_string());
    }
    let effort = draft.effort.as_deref().map(str::trim).filter(|effort| !effort.is_empty());
    if let Some(effort) = effort {
        if !models::is_valid_effort(effort) {
            return Err(BAD_EFFORT.to_string());
        }
        if !takes_effort(draft.agent) {
            return Err(NO_EFFORT.to_string());
        }
    }
    if draft.daily_cap == Some(0) {
        return Err(BAD_CAP.to_string());
    }
    Ok(Cleaned {
        name: name.to_string(),
        instructions: instructions.to_string(),
        folder: folder.to_string(),
        model: model.map(str::to_string),
        effort: effort.map(str::to_string),
        triggers: clean_triggers(&draft.triggers)?,
        connectors: clean_connectors(&draft.connectors)?,
    })
}

fn first_due(triggers: &Triggers, now: u64, offset: Offset) -> Option<u64> {
    triggers.schedules.iter().map(|schedule| schedule.first(now, offset)).min()
}

impl Bots {
    pub fn bots(&self) -> &[Bot] {
        &self.bots
    }

    pub fn find(&self, id: u64) -> Option<&Bot> {
        self.bots.iter().find(|bot| bot.id == id)
    }

    fn position(&self, id: u64) -> Result<usize, String> {
        self.bots.iter().position(|bot| bot.id == id).ok_or_else(|| UNKNOWN.to_string())
    }

    fn free(&self, name: &str, except: Option<u64>) -> Result<(), String> {
        let taken =
            self.bots.iter().any(|bot| Some(bot.id) != except && bot.name.to_lowercase() == name.to_lowercase());
        if taken { Err(TAKEN.to_string()) } else { Ok(()) }
    }

    pub fn add(&mut self, draft: &Draft, now: u64, offset: Offset) -> Result<u64, String> {
        let cleaned = clean(draft)?;
        self.free(&cleaned.name, None)?;
        if self.bots.len() >= MAX_BOTS {
            return Err(TOO_MANY.to_string());
        }
        let id = self.bots.iter().map(|bot| bot.id).max().unwrap_or(0).max(self.next) + 1;
        self.next = id;
        let next_due = first_due(&cleaned.triggers, now, offset);
        self.bots.push(Bot {
            id,
            name: cleaned.name,
            instructions: cleaned.instructions,
            agent: draft.agent,
            model: cleaned.model,
            effort: cleaned.effort,
            folder: cleaned.folder,
            memory: draft.memory,
            autonomy: draft.autonomy,
            triggers: cleaned.triggers,
            connectors: cleaned.connectors,
            daily_cap: draft.daily_cap,
            enabled: true,
            missed: draft.missed,
            next_due,
            last_run: None,
            history: Vec::new(),
            created_at: now,
            updated_at: now,
        });
        Ok(id)
    }

    pub fn update(&mut self, id: u64, draft: &Draft, now: u64, offset: Offset) -> Result<(), String> {
        let at = self.position(id)?;
        let cleaned = clean(draft)?;
        self.free(&cleaned.name, Some(id))?;
        let bot = &mut self.bots[at];
        let rescheduled = bot.triggers.schedules != cleaned.triggers.schedules;
        bot.name = cleaned.name;
        bot.instructions = cleaned.instructions;
        bot.agent = draft.agent;
        bot.model = cleaned.model;
        bot.effort = cleaned.effort;
        bot.folder = cleaned.folder;
        bot.memory = draft.memory;
        bot.autonomy = draft.autonomy;
        bot.triggers = cleaned.triggers;
        bot.connectors = cleaned.connectors;
        bot.daily_cap = draft.daily_cap;
        bot.missed = draft.missed;
        bot.updated_at = now;
        if rescheduled && bot.enabled {
            bot.next_due = first_due(&bot.triggers, now, offset);
        }
        Ok(())
    }

    pub fn set_enabled(&mut self, id: u64, enabled: bool, now: u64, offset: Offset) -> Result<(), String> {
        let at = self.position(id)?;
        let bot = &mut self.bots[at];
        if bot.enabled == enabled {
            return Ok(());
        }
        bot.enabled = enabled;
        bot.updated_at = now;
        bot.next_due = if enabled { first_due(&bot.triggers, now, offset) } else { None };
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let at = self.position(id)?;
        self.bots.remove(at);
        Ok(())
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

fn migrated_path(home: &Home) -> PathBuf {
    home.root().join(MIGRATED_FILE)
}

pub fn edit<T>(home: &Home, change: impl FnOnce(&mut Bots) -> Result<T, String>) -> Result<(Bots, T), String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    migrate_locked(home, now_ms())?;
    let before = load(home);
    let mut bots = before.clone();
    let made = change(&mut bots)?;
    if bots != before {
        save(home, &bots).map_err(|err| format!("could not keep the bots: {err}"))?;
    }
    Ok((bots, made))
}

pub fn migrate(home: &Home, now: u64) -> Result<bool, String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    migrate_locked(home, now)
}

fn migrate_locked(home: &Home, now: u64) -> Result<bool, String> {
    let marker = migrated_path(home);
    if marker.exists() {
        return Ok(false);
    }
    let keep_marker = || fsutil::write_atomic(&marker, b"routines.json\n").map_err(|err| err.to_string());
    if path(home).exists() {
        keep_marker()?;
        return Ok(false);
    }
    if !routines::path(home).exists() {
        return Ok(false);
    }
    let old = routines::load(home);
    let bots = Bots {
        bots: old.routines().iter().map(|routine| Bot::from_routine(routine, now)).collect(),
        next: old.routines().iter().map(|routine| routine.id).max().unwrap_or(0).max(old.next),
    };
    save(home, &bots).map_err(|err| format!("could not keep the bots: {err}"))?;
    keep_marker()?;
    Ok(!bots.bots.is_empty())
}

pub fn load(home: &Home) -> Bots {
    fsutil::read_json_opt::<Bots>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn save(home: &Home, bots: &Bots) -> io::Result<()> {
    if bots.bots.is_empty() && bots.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), bots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routines::RunResult;

    const HOUR: u64 = 3_600_000;
    const NOON: u64 = 20_000 * 86_400_000 + 12 * HOUR;

    fn utc(_: u64) -> i64 {
        0
    }

    fn draft(name: &str) -> Draft {
        Draft {
            name: name.into(),
            instructions: "  summarize the open pull requests  ".into(),
            agent: AgentKind::Claude,
            model: Some(" claude-opus-5-5 ".into()),
            effort: Some("high".into()),
            folder: "/work/app".into(),
            memory: true,
            autonomy: Autonomy::FolderOnly,
            triggers: Triggers { manual: true, schedules: vec![Schedule::Daily { at: 540 }] },
            connectors: Vec::new(),
            daily_cap: None,
            missed: Missed::Skip,
        }
    }

    fn with(name: &str, change: impl Fn(&mut Draft)) -> Draft {
        let mut next = draft(name);
        change(&mut next);
        next
    }

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-bots-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    const SAMPLE_ROUTINES: &str = r#"{
        "routines": [
            {"id": 3, "name": "Nightly", "folder": "/work/app", "agent": "codex", "instruction": "update the dependencies",
             "schedule": {"kind": "weekdays", "days": [1, 3], "at": 120}, "enabled": true, "missed": "runOnOpen",
             "nextDue": 1700000000000, "lastRun": 1699990000000,
             "history": [
                {"at": 1699990000000, "agent": 42, "result": "passed"},
                {"at": 1699900000000, "agent": 41, "result": "failed", "note": "the agent stopped before finishing", "pendingAlert": true}
             ]},
            {"id": 7, "name": "Weekly", "folder": "/work/site", "agent": "claude", "instruction": "check the links",
             "schedule": {"kind": "every", "hours": 6}, "enabled": false},
            {"id": 9, "name": "Plain", "folder": "/work/x", "agent": "claude", "instruction": "i",
             "schedule": {"kind": "daily", "at": 60}, "enabled": true}
        ],
        "next": 12
    }"#;

    fn with_routines_file(tag: &str) -> Home {
        let home = temp_home(tag);
        std::fs::write(routines::path(&home), SAMPLE_ROUTINES).unwrap();
        home
    }

    #[test]
    fn a_bot_is_created_trimmed_read_back_edited_and_deleted() {
        let home = temp_home("crud");
        assert_eq!(load(&home), Bots::default());
        let (_, id) = edit(&home, |bots| bots.add(&draft(" Reviewer "), NOON, &utc)).unwrap();
        let bot = load(&home).find(id).unwrap().clone();
        assert_eq!((bot.name.as_str(), bot.instructions.as_str()), ("Reviewer", "summarize the open pull requests"));
        assert_eq!((bot.model.as_deref(), bot.effort.as_deref()), (Some("claude-opus-5-5"), Some("high")));
        assert!(bot.enabled && bot.memory && bot.history.is_empty() && bot.connectors.is_empty());
        assert_eq!((bot.autonomy, bot.created_at, bot.updated_at), (Autonomy::FolderOnly, NOON, NOON));
        assert!(bot.next_due.unwrap() > NOON);
        let changed = Draft {
            autonomy: Autonomy::AskBefore,
            daily_cap: Some(5_000_000),
            model: None,
            effort: None,
            agent: AgentKind::Codex,
            connectors: vec![" github ".into(), "github".into()],
            ..draft("Renamed")
        };
        edit(&home, |bots| bots.update(id, &changed, NOON + 5, &utc)).unwrap();
        let bot = load(&home).find(id).unwrap().clone();
        assert_eq!((bot.name.as_str(), bot.agent, bot.model.clone()), ("Renamed", AgentKind::Codex, None));
        assert_eq!(
            (bot.autonomy, bot.daily_cap, bot.updated_at, bot.created_at),
            (Autonomy::AskBefore, Some(5_000_000), NOON + 5, NOON)
        );
        assert_eq!(bot.connectors, vec!["github".to_string()]);
        edit(&home, |bots| bots.remove(id)).unwrap();
        assert!(load(&home).bots().is_empty());
        assert_eq!(load(&home).next, id, "the counter stays so an id is not reused");
        assert_eq!(edit(&home, |bots| bots.remove(id)).unwrap_err(), UNKNOWN);
        assert_eq!(edit(&home, |bots| bots.update(id, &draft("x"), NOON, &utc)).unwrap_err(), UNKNOWN);
        let (_, again) = edit(&home, |bots| bots.add(&draft("Again"), NOON, &utc)).unwrap();
        assert!(again > id, "an id is never reused");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_bot_is_refused_when_any_field_is_wrong() {
        let mut bots = Bots::default();
        let mut add = |change: &dyn Fn(&mut Draft)| bots.add(&with("Bot", change), NOON, &utc);
        assert_eq!(add(&|d| d.name = "  ".into()).unwrap_err(), EMPTY_NAME);
        assert_eq!(add(&|d| d.name = "a".repeat(MAX_NAME_CHARS + 1)).unwrap_err(), NAME_TOO_LONG);
        assert_eq!(add(&|d| d.folder = " ".into()).unwrap_err(), NO_FOLDER);
        assert_eq!(add(&|d| d.folder = "f".repeat(MAX_FOLDER_CHARS + 1)).unwrap_err(), FOLDER_TOO_LONG);
        assert_eq!(add(&|d| d.instructions = "\n".into()).unwrap_err(), NO_INSTRUCTIONS);
        assert_eq!(
            add(&|d| d.instructions = "i".repeat(MAX_INSTRUCTIONS_BYTES + 1)).unwrap_err(),
            INSTRUCTIONS_TOO_LONG
        );
        assert_eq!(
            add(&|d| d.instructions = "é".repeat(MAX_INSTRUCTIONS_BYTES / 2 + 1)).unwrap_err(),
            INSTRUCTIONS_TOO_LONG
        );
        assert_eq!(add(&|d| d.agent = AgentKind::Terminal).unwrap_err(), NOT_AI);
        assert_eq!(add(&|d| d.model = Some("--bypass".into())).unwrap_err(), BAD_MODEL);
        assert_eq!(add(&|d| d.effort = Some("a b".into())).unwrap_err(), BAD_EFFORT);
        assert_eq!(
            add(&|d| {
                d.agent = AgentKind::Kilo;
                d.effort = Some("high".into());
            })
            .unwrap_err(),
            NO_EFFORT
        );
        assert_eq!(add(&|d| d.daily_cap = Some(0)).unwrap_err(), BAD_CAP);
        assert_eq!(add(&|d| d.triggers = Triggers { manual: false, schedules: vec![] }).unwrap_err(), NO_TRIGGER);
        assert_eq!(
            add(&|d| d.triggers.schedules = vec![Schedule::Every { hours: 0 }]).unwrap_err(),
            "a routine can repeat every 1 to 24 hours"
        );
        assert_eq!(
            add(&|d| d.triggers.schedules =
                (1..=MAX_SCHEDULES as u8 + 1).map(|hours| Schedule::Every { hours }).collect())
            .unwrap_err(),
            TOO_MANY_SCHEDULES
        );
        assert_eq!(add(&|d| d.connectors = vec![" ".into()]).unwrap_err(), BAD_CONNECTOR);
        assert_eq!(add(&|d| d.connectors = vec!["c".repeat(MAX_CONNECTOR_CHARS + 1)]).unwrap_err(), BAD_CONNECTOR);
        assert_eq!(
            add(&|d| d.connectors = (0..=MAX_CONNECTORS).map(|number| format!("c{number}")).collect()).unwrap_err(),
            TOO_MANY_CONNECTORS
        );
        assert!(add(&|d| d.name = "é".repeat(MAX_NAME_CHARS)).is_ok(), "the name limit counts characters");
        assert!(
            add(&|d| {
                d.name = "Big".into();
                d.instructions = "i".repeat(MAX_INSTRUCTIONS_BYTES);
            })
            .is_ok()
        );
        assert_eq!(bots.bots().len(), 2, "a refused bot is never kept");
    }

    #[test]
    fn names_are_unique_ignoring_case_and_the_number_of_bots_is_bounded() {
        let mut bots = Bots::default();
        let first = bots.add(&draft("Nightly"), NOON, &utc).unwrap();
        assert_eq!(bots.add(&draft("nightly"), NOON, &utc).unwrap_err(), TAKEN);
        bots.update(first, &draft("NIGHTLY"), NOON, &utc).unwrap();
        for number in 1..MAX_BOTS {
            bots.add(&draft(&format!("bot {number}")), NOON, &utc).unwrap();
        }
        assert_eq!(bots.add(&draft("one more"), NOON, &utc).unwrap_err(), TOO_MANY);
        assert_eq!(bots.update(first, &draft("bot 1"), NOON, &utc).unwrap_err(), TAKEN);
        assert_eq!(bots.bots().len(), MAX_BOTS);
    }

    #[test]
    fn triggers_are_cleaned_and_decide_the_next_run() {
        let mut bots = Bots::default();
        let twice = Triggers {
            manual: false,
            schedules: vec![
                Schedule::Weekdays { days: vec![5, 1, 5], at: 60 },
                Schedule::Every { hours: 2 },
                Schedule::Every { hours: 2 },
            ],
        };
        let id = bots.add(&Draft { triggers: twice, ..draft("Multi") }, NOON, &utc).unwrap();
        let bot = bots.find(id).unwrap();
        assert_eq!(
            bot.triggers.schedules,
            vec![Schedule::Weekdays { days: vec![1, 5], at: 60 }, Schedule::Every { hours: 2 }]
        );
        assert_eq!(bot.next_due, Some(NOON + 2 * HOUR), "the nearest schedule wins");
        let by_hand = Draft { triggers: Triggers::default(), ..draft("Manual") };
        let manual = bots.add(&by_hand, NOON, &utc).unwrap();
        assert_eq!(bots.find(manual).unwrap().next_due, None);
        let due = bots.find(id).unwrap().next_due;
        let kept = bots.find(id).unwrap().triggers.clone();
        bots.update(id, &Draft { triggers: kept, ..draft("Multi 2") }, NOON + 5, &utc).unwrap();
        assert_eq!(bots.find(id).unwrap().next_due, due, "the same schedules keep the next run");
        bots.set_enabled(id, false, NOON, &utc).unwrap();
        assert_eq!(bots.find(id).unwrap().next_due, None);
        bots.set_enabled(id, true, NOON + 9 * HOUR, &utc).unwrap();
        assert!(bots.find(id).unwrap().next_due.unwrap() > NOON + 9 * HOUR);
        assert_eq!(bots.set_enabled(99, true, NOON, &utc).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn the_wire_format_is_camel_case_with_safe_defaults_and_an_old_shape_still_reads() {
        let mut bots = Bots::default();
        bots.add(&draft("Wire"), NOON, &utc).unwrap();
        let sent = serde_json::to_value(bots.bots()).unwrap();
        assert_eq!(sent[0]["autonomy"], "folderOnly");
        assert_eq!(
            sent[0]["triggers"],
            serde_json::json!({"manual": true, "schedules": [{"kind": "daily", "at": 540}]})
        );
        for key in [
            "agent",
            "instructions",
            "model",
            "effort",
            "folder",
            "memory",
            "connectors",
            "dailyCap",
            "createdAt",
            "updatedAt",
        ] {
            assert!(sent[0].get(key).is_some(), "{key}");
        }
        let minimal: Bot = serde_json::from_str(
            r#"{"id":1,"name":"n","instructions":"i","agent":"codex","folder":"/w","enabled":true}"#,
        )
        .unwrap();
        assert_eq!(minimal.autonomy, Autonomy::FolderOnly);
        assert_eq!(minimal.triggers, Triggers::default());
        assert!(minimal.memory && minimal.connectors.is_empty() && minimal.daily_cap.is_none());
    }

    #[test]
    fn the_memory_folder_lives_under_the_data_folder_by_bot() {
        let home = Home::at("/data/Octo");
        let mut bots = Bots::default();
        let id = bots.add(&draft("Memo"), NOON, &utc).unwrap();
        let dir = bots.find(id).unwrap().memory_dir(&home);
        assert_eq!(dir, std::path::Path::new("/data/Octo").join("bots").join(id.to_string()).join("memory"));
    }

    #[test]
    fn routines_become_bots_keeping_ids_schedules_history_and_the_disabled_state() {
        let home = with_routines_file("migrate");
        let before = std::fs::read(routines::path(&home)).unwrap();
        assert!(migrate(&home, NOON).unwrap());
        let bots = load(&home);
        assert_eq!(bots.bots().iter().map(|bot| bot.id).collect::<Vec<_>>(), vec![3, 7, 9]);
        let nightly = bots.find(3).unwrap();
        assert_eq!(
            (nightly.name.as_str(), nightly.agent, nightly.folder.as_str()),
            ("Nightly", AgentKind::Codex, "/work/app")
        );
        assert_eq!(nightly.instructions, "update the dependencies");
        assert_eq!(
            nightly.triggers,
            Triggers { manual: true, schedules: vec![Schedule::Weekdays { days: vec![1, 3], at: 120 }] }
        );
        assert_eq!(
            (nightly.missed, nightly.next_due, nightly.last_run),
            (Missed::RunOnOpen, Some(1_700_000_000_000), Some(1_699_990_000_000))
        );
        assert_eq!(nightly.history.len(), 2);
        assert_eq!((nightly.history[0].agent, nightly.history[0].result), (Some(42), RunResult::Passed));
        assert!(nightly.history[1].pending_alert && nightly.history[1].note == routines::STOPPED);
        assert_eq!((nightly.autonomy, nightly.model.clone(), nightly.daily_cap), (Autonomy::FolderOnly, None, None));
        assert!(nightly.enabled && nightly.memory && nightly.created_at == NOON);
        let weekly = bots.find(7).unwrap();
        assert!(!weekly.enabled && weekly.next_due.is_none() && weekly.history.is_empty());
        assert_eq!(weekly.triggers.schedules, vec![Schedule::Every { hours: 6 }]);
        assert_eq!(bots.find(9).unwrap().missed, Missed::Skip, "a missing field takes the default");
        assert_eq!(std::fs::read(routines::path(&home)).unwrap(), before, "routines.json is the untouched backup");
        let (grown, id) = edit(&home, |bots| bots.add(&draft("New"), NOON, &utc)).unwrap();
        assert_eq!(id, 13, "the routine counter carries over so no id is reused");
        assert_eq!(grown.bots().len(), 4);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_migration_runs_once_and_never_brings_back_what_was_deleted() {
        let home = with_routines_file("once");
        assert!(migrate(&home, NOON).unwrap());
        assert!(!migrate(&home, NOON + 1).unwrap());
        for id in [3, 7, 9] {
            edit(&home, |bots| bots.remove(id)).unwrap();
        }
        assert!(load(&home).bots().is_empty());
        assert!(!migrate(&home, NOON + 2).unwrap());
        edit(&home, |bots| bots.add(&draft("Fresh"), NOON, &utc)).unwrap();
        assert_eq!(load(&home).bots().len(), 1, "the marker stops a second conversion");
        assert!(home.root().join(MIGRATED_FILE).exists() && routines::path(&home).exists());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn an_edit_before_any_migration_converts_first_and_no_routines_means_no_marker() {
        let home = with_routines_file("first");
        edit(&home, |bots| bots.add(&draft("New"), NOON, &utc)).unwrap();
        assert_eq!(load(&home).bots().len(), 4, "the routines were converted before the new bot");
        let _ = std::fs::remove_dir_all(home.root());
        let empty = temp_home("none");
        assert!(!migrate(&empty, NOON).unwrap());
        assert!(!empty.root().join(MIGRATED_FILE).exists() && !path(&empty).exists());
        edit(&empty, |bots| bots.add(&draft("Solo"), NOON, &utc)).unwrap();
        assert!(!migrate(&empty, NOON).unwrap());
        assert!(empty.root().join(MIGRATED_FILE).exists(), "an existing bots.json is never overwritten");
        assert_eq!(load(&empty).bots().len(), 1);
        let _ = std::fs::remove_dir_all(empty.root());
    }

    #[test]
    fn a_damaged_bots_file_means_no_bots_and_a_damaged_routines_file_migrates_nothing() {
        let home = temp_home("damaged");
        std::fs::write(path(&home), "{ not json").unwrap();
        assert_eq!(load(&home), Bots::default());
        let other = temp_home("damaged-routines");
        std::fs::write(routines::path(&other), "{ not json").unwrap();
        assert!(!migrate(&other, NOON).unwrap());
        assert!(load(&other).bots().is_empty());
        assert_eq!(std::fs::read_to_string(routines::path(&other)).unwrap(), "{ not json");
        let _ = std::fs::remove_dir_all(home.root());
        let _ = std::fs::remove_dir_all(other.root());
    }

    #[test]
    fn a_failed_change_or_one_that_changes_nothing_writes_nothing() {
        let home = temp_home("quiet");
        edit(&home, |bots| bots.add(&draft("One"), NOON, &utc)).unwrap();
        let before = std::fs::read(path(&home)).unwrap();
        assert!(edit(&home, |bots| bots.add(&draft("one"), NOON, &utc)).is_err());
        assert_eq!(std::fs::read(path(&home)).unwrap(), before);
        let modified = std::fs::metadata(path(&home)).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        edit(&home, |_| Ok(())).unwrap();
        assert_eq!(std::fs::metadata(path(&home)).unwrap().modified().unwrap(), modified, "nothing was rewritten");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn writers_in_parallel_never_lose_an_update_or_repeat_an_id() {
        let home = with_routines_file("threads");
        let start = std::sync::Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|number| {
                let (home, start) = (home.clone(), std::sync::Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    edit(&home, |bots| bots.add(&draft(&format!("worker {number}")), NOON, &utc)).map(|(_, id)| id)
                })
            })
            .collect();
        let mut ids: Vec<u64> = workers.into_iter().map(|worker| worker.join().unwrap().unwrap()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 8, "every writer got its own id");
        let bots = load(&home);
        assert_eq!(bots.bots().len(), 11, "three migrated routines once, plus eight new bots");
        assert!((0..8).all(|number| bots.bots().iter().any(|bot| bot.name == format!("worker {number}"))));
        let _ = std::fs::remove_dir_all(home.root());
    }
}
