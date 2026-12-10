use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::botchat;
use crate::botcheck::Check;
use crate::fsutil;
use crate::launch::{can_confine, takes_effort};
use crate::model::{AgentId, AgentKind};
use crate::models;
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::prices::Prices;
use crate::routines::{
    self, Failure, LastRun, Missed, Offset, Routine, Run, RunResult, RunTrigger, Schedule, Stamp, Summary,
};
use crate::spend;
use crate::tokens::Counts;
use crate::util::{DAY_MS, civil_date_from_ms, local_offset_ms, lock, now_ms, random_bytes, to_hex};
use crate::vault::{self, Secret, Vault};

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
pub const MAX_SUMMARY_CHARS: usize = 1_000;
pub const MAX_MEMORY_BYTES: usize = 16 * 1_024;
pub const MEMORY_FILE: &str = "memory.md";
pub const MAX_AVATAR_SEED_CHARS: usize = 64;
pub const HOOK_ID_BYTES: usize = 16;
const HOOK_TOKEN_BYTES: usize = 32;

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
pub(crate) const UNKNOWN: &str = "that bot no longer exists";
const BUSY: &str = "that bot is still running";
const HOOK_PAUSED: &str = "that bot is paused";
const HOOK_ON: &str = "the webhook of that bot is already on; rotate it to get a new token";
const BAD_AVATAR_SEED: &str = "that avatar seed is not valid";
const BAD_AVATAR_COLOR: &str = "an avatar color is a hex code like #3b93f0";
const NO_NOTES: &str = "No notes yet.";
const MEMORY_HEADER: &str = "\n\n## Memory of this bot\n\n";
const MEMORY_TAIL: &str = "Keep each entry short.";
pub const OVER_CAP: &str = "over daily cap";
pub const UNPRICED: &str = "usage without a known price";
const UNPRICED_TODAY: &str =
    "this bot used a model without a known price today, so its daily spending cap counts as reached until tomorrow";
const OVER_CAP_TODAY: &str = "this bot is over its daily spending cap and starts again tomorrow";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Autonomy {
    #[default]
    FolderOnly,
    AskBefore,
    FullAccess,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AvatarStyle {
    #[default]
    Flat,
    Plush,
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
pub struct Webhook {
    pub hook_id: String,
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
    #[serde(default)]
    pub check: Option<Check>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<Webhook>,
    #[serde(default)]
    pub daily_cap: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    #[serde(default)]
    pub avatar_seed: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    #[serde(default)]
    pub avatar_style: AvatarStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_agent: Option<AgentId>,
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
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl Draft {
    pub fn new(name: &str, instructions: &str, agent: AgentKind, folder: &str) -> Self {
        Draft {
            name: name.to_string(),
            instructions: instructions.to_string(),
            agent,
            model: None,
            effort: None,
            folder: folder.to_string(),
            memory: keeps_memory(),
            autonomy: Autonomy::default(),
            triggers: Triggers::default(),
            connectors: Vec::new(),
            daily_cap: None,
            missed: Missed::default(),
            check: None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        clean(self).map(|_| ())
    }

    pub fn from_routine(routine: &routines::Draft) -> Self {
        Draft {
            name: routine.name.clone(),
            instructions: routine.instruction.clone(),
            agent: routine.agent,
            model: None,
            effort: None,
            folder: routine.folder.clone(),
            memory: keeps_memory(),
            autonomy: Autonomy::default(),
            triggers: Triggers { manual: true, schedules: vec![routine.schedule.clone()] },
            connectors: Vec::new(),
            daily_cap: None,
            missed: routine.missed,
            check: None,
        }
    }

    pub fn over(bot: &Bot, routine: &routines::Draft) -> Self {
        let same_agent = bot.agent == routine.agent;
        let mut schedules = bot.triggers.schedules.clone();
        match schedules.first_mut() {
            Some(first) => *first = routine.schedule.clone(),
            None if routine.schedule != bot.legacy_schedule() => schedules.push(routine.schedule.clone()),
            None => {}
        }
        Draft {
            name: routine.name.clone(),
            instructions: routine.instruction.clone(),
            agent: routine.agent,
            model: bot.model.clone().filter(|_| same_agent),
            effort: bot.effort.clone().filter(|_| same_agent),
            folder: routine.folder.clone(),
            memory: bot.memory,
            autonomy: bot.autonomy,
            triggers: Triggers { manual: bot.triggers.manual, schedules },
            connectors: bot.connectors.clone(),
            daily_cap: bot.daily_cap,
            missed: routine.missed,
            check: bot.check.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub result: RunResult,
    pub note: String,
    pub summary: String,
    pub cost: Option<u64>,
    pub unpriced: bool,
}

impl Outcome {
    pub fn new(result: RunResult, note: String) -> Self {
        Outcome { result, note, summary: String::new(), cost: None, unpriced: false }
    }
}

impl Bot {
    pub fn memory_dir(&self, home: &Home) -> PathBuf {
        home.bot_memory_dir(self.id)
    }

    pub fn running(&self) -> bool {
        self.history.iter().any(|run| run.result == RunResult::Running)
    }

    pub fn effective_autonomy(&self) -> Autonomy {
        match self.autonomy {
            Autonomy::FolderOnly if !can_confine(self.agent) => Autonomy::AskBefore,
            level => level,
        }
    }

    pub fn paused(&self, now: u64) -> bool {
        self.paused_until.is_some_and(|until| until > now)
    }

    pub fn chat_allowed(&self, now: u64, spent: &SpentToday) -> Result<(), String> {
        if !self.enabled {
            return Err(botchat::PAUSED.to_string());
        }
        if self.paused(now) || self.over_cap(spent) {
            return Err(self.cap_error(spent));
        }
        Ok(())
    }

    fn over_cap(&self, spent: &SpentToday) -> bool {
        let today = spent.get(&self.id).copied().unwrap_or_default();
        self.daily_cap.is_some_and(|cap| today.cost >= cap || today.unpriced)
    }

    fn cap_error(&self, spent: &SpentToday) -> String {
        match self.cap_note(spent) {
            UNPRICED => UNPRICED_TODAY.to_string(),
            _ => OVER_CAP_TODAY.to_string(),
        }
    }

    fn cap_note(&self, spent: &SpentToday) -> &'static str {
        match spent.get(&self.id) {
            Some(today) if today.unpriced && self.daily_cap.is_some_and(|cap| today.cost < cap) => UNPRICED,
            _ => OVER_CAP,
        }
    }

    fn pause_for_today(&mut self, now: u64, offset: Offset) {
        let local = now.saturating_add_signed(offset(now));
        let tomorrow = (local / DAY_MS + 1) * DAY_MS;
        self.paused_until = Some(tomorrow.saturating_add_signed(-offset(now)));
    }

    pub fn due(&self, now: u64) -> bool {
        self.enabled && self.next_due.is_some_and(|due| due <= now)
    }

    fn record(&mut self, run: Run) {
        self.history.insert(0, run);
        while self.history.len() > routines::MAX_HISTORY {
            let Some(oldest) = self.history.iter().rposition(|kept| kept.result != RunResult::Running) else { break };
            self.history.remove(oldest);
        }
    }

    fn run_limit(&self) -> u64 {
        let longest = self.triggers.schedules.iter().map(Schedule::interval).max().unwrap_or(0);
        (longest * 2).max(routines::MIN_RUN_LIMIT_MS)
    }

    fn legacy_schedule(&self) -> Schedule {
        self.triggers.schedules.first().cloned().unwrap_or(Schedule::Every { hours: routines::MAX_EVERY_HOURS })
    }

    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id,
            name: self.name.clone(),
            agent: self.agent,
            enabled: self.enabled,
            schedule: self.legacy_schedule(),
            manual_only: self.triggers.schedules.is_empty(),
            next_due: self.next_due,
            last: self.history.first().map(|run| LastRun { at: run.at, agent: run.agent, result: run.result }),
            running: self.running(),
        }
    }

    pub fn as_routine(&self) -> Routine {
        Routine {
            id: self.id,
            name: self.name.clone(),
            folder: self.folder.clone(),
            agent: self.agent,
            instruction: self.instructions.clone(),
            schedule: self.legacy_schedule(),
            enabled: self.enabled,
            missed: self.missed,
            next_due: self.next_due,
            last_run: self.last_run,
            seen_due: None,
            history: self.history.clone(),
        }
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
            webhook: None,
            daily_cap: None,
            check: None,
            avatar_seed: derived_seed(routine.id),
            avatar_color: None,
            avatar_style: AvatarStyle::default(),
            paused_until: None,
            chat_agent: None,
            enabled: routine.enabled,
            missed: routine.missed,
            next_due: routine.next_due,
            last_run: routine.last_run,
            seen_due: None,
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
    check: Option<Check>,
}

fn derived_seed(id: u64) -> String {
    format!("bot-{id}")
}

fn fresh_seed(id: u64) -> String {
    random_bytes::<6>().map(|bytes| to_hex(&bytes)).unwrap_or_else(|_| derived_seed(id))
}

pub(crate) fn valid_avatar_seed(seed: &str) -> bool {
    !seed.is_empty()
        && seed.len() <= MAX_AVATAR_SEED_CHARS
        && seed.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(crate) fn clean_avatar_color(color: &str) -> Result<String, String> {
    let digits = color.trim().strip_prefix('#').unwrap_or("");
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(BAD_AVATAR_COLOR.to_string());
    }
    Ok(format!("#{}", digits.to_ascii_lowercase()))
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
        check: draft.check.as_ref().map(Check::cleaned).transpose()?,
    })
}

fn first_due(triggers: &Triggers, now: u64, offset: Offset) -> Option<u64> {
    triggers.schedules.iter().map(|schedule| schedule.first(now, offset)).min()
}

fn next_after(triggers: &Triggers, due: u64, now: u64, offset: Offset) -> Option<u64> {
    triggers.schedules.iter().map(|schedule| schedule.after(due, now, offset)).min()
}

fn finish(run: &mut Run, now: u64, outcome: &Outcome) {
    run.end(outcome.result, outcome.note.clone());
    run.ended = Some(now);
    run.summary = outcome.summary.chars().take(MAX_SUMMARY_CHARS).collect();
    run.cost = outcome.cost;
    run.unpriced = outcome.unpriced;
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
            webhook: None,
            daily_cap: draft.daily_cap,
            check: cleaned.check,
            avatar_seed: fresh_seed(id),
            avatar_color: None,
            avatar_style: AvatarStyle::default(),
            paused_until: None,
            chat_agent: None,
            enabled: true,
            missed: draft.missed,
            next_due,
            last_run: None,
            seen_due: None,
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
        bot.check = cleaned.check;
        if bot.daily_cap != draft.daily_cap {
            bot.paused_until = None;
        }
        bot.daily_cap = draft.daily_cap;
        bot.missed = draft.missed;
        bot.updated_at = now;
        if rescheduled && bot.enabled {
            bot.next_due = first_due(&bot.triggers, now, offset);
        }
        Ok(())
    }

    pub fn set_avatar(
        &mut self,
        id: u64,
        seed: Option<&str>,
        color: Option<&str>,
        style: AvatarStyle,
        now: u64,
    ) -> Result<(), String> {
        let at = self.position(id)?;
        let seed = seed.map(str::trim);
        if seed.is_some_and(|seed| !valid_avatar_seed(seed)) {
            return Err(BAD_AVATAR_SEED.to_string());
        }
        let color = color.map(str::trim).filter(|color| !color.is_empty()).map(clean_avatar_color).transpose()?;
        let bot = &mut self.bots[at];
        if let Some(seed) = seed {
            bot.avatar_seed = seed.to_string();
        }
        bot.avatar_color = color;
        bot.avatar_style = style;
        bot.updated_at = now;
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

    pub fn resume(&mut self, id: u64, now: u64, offset: Offset) -> Result<(), String> {
        let at = self.position(id)?;
        self.bots[at].paused_until = None;
        self.set_enabled(id, true, now, offset)
    }

    pub fn set_chat_agent(&mut self, id: u64, agent: Option<AgentId>) -> Result<(), String> {
        let at = self.position(id)?;
        self.bots[at].chat_agent = agent;
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let at = self.position(id)?;
        self.bots.remove(at);
        Ok(())
    }

    pub fn any_enabled(&self) -> bool {
        self.bots.iter().any(|bot| bot.enabled)
    }

    pub fn links(&self) -> HashMap<AgentId, (u64, RunResult)> {
        self.bots
            .iter()
            .flat_map(|bot| {
                let chat = bot.chat_agent.map(|agent| (agent, (bot.id, RunResult::Running)));
                bot.history.iter().filter_map(|run| run.agent.map(|agent| (agent, (bot.id, run.result)))).chain(chat)
            })
            .collect()
    }

    pub fn running(&self) -> Vec<(u64, u64, Option<AgentId>)> {
        self.bots
            .iter()
            .flat_map(|bot| {
                bot.history.iter().filter(|run| run.result == RunResult::Running).map(|run| (bot.id, run.at, run.agent))
            })
            .collect()
    }

    pub fn claim_due(&mut self, now: u64, offset: Offset, limit: usize, spent: &SpentToday) -> Vec<Bot> {
        let mut claimed = Vec::new();
        for bot in self.bots.iter_mut().filter(|bot| bot.due(now)) {
            let Some(due) = bot.next_due else { continue };
            let seen = match bot.seen_due {
                Some(seen) if seen >= due => seen,
                _ => now,
            };
            bot.seen_due = Some(seen);
            if claimed.len() >= limit {
                continue;
            }
            bot.seen_due = None;
            bot.next_due = next_after(&bot.triggers, due, now, offset);
            let missed = seen - due > routines::ON_TIME_MS;
            if missed && bot.missed == Missed::Skip {
                continue;
            }
            if bot.paused(now) {
                continue;
            }
            if bot.over_cap(spent) {
                bot.pause_for_today(now, offset);
                bot.record(Run {
                    result: RunResult::SkippedCap,
                    note: bot.cap_note(spent).to_string(),
                    pending_alert: true,
                    ..Run::started(now)
                });
                continue;
            }
            if bot.running() {
                bot.record(Run {
                    result: RunResult::SkippedRunning,
                    note: routines::SKIPPED_NOTE.to_string(),
                    ..Run::started(now)
                });
                continue;
            }
            bot.last_run = Some(now);
            bot.record(Run { trigger: Some(RunTrigger::Schedule), ..Run::started(now) });
            claimed.push(bot.clone());
        }
        claimed
    }

    pub fn claim_now(&mut self, id: u64, now: u64, spent: &SpentToday) -> Result<Bot, String> {
        self.claim(id, now, spent, RunTrigger::Manual)
    }

    pub fn claim_telegram(&mut self, id: u64, now: u64, spent: &SpentToday) -> Result<Bot, String> {
        self.claim(id, now, spent, RunTrigger::Telegram)
    }

    pub fn claim_hook(&mut self, hook_id: &str, now: u64, spent: &SpentToday) -> Result<Bot, String> {
        let bot = self.find_hook(hook_id).ok_or_else(|| UNKNOWN.to_string())?;
        if !bot.enabled {
            return Err(HOOK_PAUSED.to_string());
        }
        let id = bot.id;
        self.claim(id, now, spent, RunTrigger::Webhook)
    }

    fn claim(&mut self, id: u64, now: u64, spent: &SpentToday, trigger: RunTrigger) -> Result<Bot, String> {
        let at = self.position(id)?;
        let bot = &mut self.bots[at];
        if bot.running() {
            return Err(BUSY.to_string());
        }
        if bot.paused(now) || bot.over_cap(spent) {
            return Err(bot.cap_error(spent));
        }
        bot.last_run = Some(now);
        bot.record(Run { trigger: Some(trigger), ..Run::started(now) });
        Ok(bot.clone())
    }

    pub fn find_hook(&self, hook_id: &str) -> Option<&Bot> {
        self.bots.iter().find(|bot| bot.webhook.as_ref().is_some_and(|webhook| webhook.hook_id == hook_id))
    }

    pub fn set_webhook(&mut self, id: u64, webhook: Option<Webhook>, now: u64) -> Result<(), String> {
        let at = self.position(id)?;
        let bot = &mut self.bots[at];
        bot.webhook = webhook;
        bot.updated_at = now;
        Ok(())
    }

    fn run_mut(&mut self, id: u64, at: u64) -> Option<&mut Run> {
        self.bots
            .iter_mut()
            .find(|bot| bot.id == id)?
            .history
            .iter_mut()
            .find(|run| run.at == at && run.result == RunResult::Running)
    }

    pub fn attach(&mut self, id: u64, at: u64, agent: AgentId, note: &str) {
        if let Some(run) = self.run_mut(id, at) {
            run.agent = Some(agent);
            run.note = note.chars().take(routines::MAX_NOTE_CHARS).collect();
        }
    }

    pub fn fail(&mut self, id: u64, at: u64, note: &str, now: u64) {
        if let Some(run) = self.run_mut(id, at) {
            let note: String = note.chars().take(routines::MAX_NOTE_CHARS).collect();
            finish(run, now, &Outcome::new(RunResult::Failed, note));
        }
    }

    pub fn conclude(&mut self, id: u64, at: u64, now: u64, outcome: &Outcome) {
        if let Some(run) = self.run_mut(id, at) {
            finish(run, now, outcome);
        }
    }

    pub fn failures(&mut self) -> Vec<Failure> {
        let mut found = Vec::new();
        for bot in &mut self.bots {
            for run in bot.history.iter_mut().filter(|run| run.pending_alert) {
                run.pending_alert = false;
                found.push(Failure {
                    routine: bot.id,
                    name: bot.name.clone(),
                    folder: bot.folder.clone(),
                    kind: bot.agent,
                    run: run.clone(),
                });
            }
        }
        found
    }

    pub fn has_failures(&self) -> bool {
        self.bots.iter().any(|bot| bot.history.iter().any(|run| run.pending_alert))
    }

    pub fn stale_agents(&self, settled: &[u64]) -> Vec<AgentId> {
        self.bots
            .iter()
            .filter(|bot| settled.contains(&bot.id))
            .flat_map(|bot| bot.history.iter().skip(routines::KEEP_AGENTS))
            .filter(|run| run.result != RunResult::Running)
            .filter_map(|run| run.agent)
            .collect()
    }

    pub fn settle(&mut self, now: u64, outcomes: &HashMap<AgentId, Outcome>) -> Vec<u64> {
        let mut settled = Vec::new();
        for bot in &mut self.bots {
            let limit = bot.run_limit();
            let before = settled.len();
            for run in bot.history.iter_mut().filter(|run| run.result == RunResult::Running) {
                let age = now.saturating_sub(run.at);
                match run.agent {
                    Some(agent) => {
                        if let Some(outcome) = outcomes.get(&agent) {
                            finish(run, now, outcome);
                        } else if age > limit {
                            let note = format!("still running after {}h", limit / routines::HOUR_MS);
                            finish(run, now, &Outcome::new(RunResult::Failed, note));
                        }
                    }
                    None if age
                        > routines::START_LIMIT_MS
                            + bot.check.as_ref().map_or(0, |check| check.timeout_secs * 1_000) =>
                    {
                        finish(run, now, &Outcome::new(RunResult::Failed, routines::NEVER_STARTED.to_string()));
                    }
                    None => {}
                }
                if run.result != RunResult::Running && settled.len() == before {
                    settled.push(bot.id);
                }
            }
        }
        settled
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

fn migrated_path(home: &Home) -> PathBuf {
    home.root().join(MIGRATED_FILE)
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = std::fs::metadata(path(home)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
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
    let mut bots = fsutil::read_json_opt::<Bots>(&path(home)).ok().flatten().unwrap_or_default();
    for bot in bots.bots.iter_mut().filter(|bot| bot.avatar_seed.is_empty()) {
        bot.avatar_seed = derived_seed(bot.id);
    }
    bots
}

pub fn save(home: &Home, bots: &Bots) -> io::Result<()> {
    if bots.bots.is_empty() && bots.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), bots)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DaySpend {
    pub cost: u64,
    pub unpriced: bool,
}

pub type SpentToday = HashMap<u64, DaySpend>;

type LedgerStamp = (Option<SystemTime>, u64);
type DayCounts = HashMap<u64, HashMap<String, Counts>>;

type DayLedger = (LedgerStamp, String, DayCounts);

static DAY_LEDGERS: OnceLock<Mutex<HashMap<PathBuf, DayLedger>>> = OnceLock::new();

fn day_counts(home: &Home, today: &str) -> DayCounts {
    let key = home.spend_dir();
    let stamp = spend::month_stamp(home, today);
    let cache = DAY_LEDGERS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((cached, day, counts)) = lock(cache).get(&key)
        && *cached == stamp
        && day == today
    {
        return counts.clone();
    }
    let mut counts: DayCounts = HashMap::new();
    let _ = spend::read_day(home, today, |line| {
        let Some(bot) = line.bot.as_deref().and_then(|bot| bot.parse::<u64>().ok()) else { return };
        counts.entry(bot).or_default().entry(line.model.clone()).or_default().add(&line.counts);
    });
    lock(cache).insert(key, (stamp, today.to_string(), counts.clone()));
    counts
}

pub fn spent_today(home: &Home, ids: &[u64], now: u64, offset: Offset) -> SpentToday {
    let mut spent: SpentToday = HashMap::new();
    if ids.is_empty() {
        return spent;
    }
    let (year, month, day) = civil_date_from_ms(now.saturating_add_signed(offset(now)));
    let today = format!("{year:04}-{month:02}-{day:02}");
    let prices = Prices::load(home);
    let counts = day_counts(home, &today);
    for id in ids {
        let Some(models) = counts.get(id) else { continue };
        let total = spent.entry(*id).or_default();
        for (model, tokens) in models {
            match prices.cost(model, tokens) {
                Some(cost) => total.cost = total.cost.saturating_add(cost.total()),
                None => total.unpriced |= tokens != &Counts::default(),
            }
        }
    }
    spent
}

pub fn spent_by_capped(home: &Home, bots: &Bots, now: u64, offset: Offset, only: impl Fn(&Bot) -> bool) -> SpentToday {
    let ids: Vec<u64> = bots
        .bots
        .iter()
        .filter(|bot| bot.daily_cap.is_some() && !bot.paused(now) && only(bot))
        .map(|bot| bot.id)
        .collect();
    spent_today(home, &ids, now, offset)
}

pub fn claim_due(home: &Home, now: u64, offset: Offset, limit: usize) -> Result<Vec<Bot>, String> {
    let current = load(home);
    if !current.bots.iter().any(|bot| bot.due(now)) {
        return Ok(Vec::new());
    }
    let spent = spent_by_capped(home, &current, now, offset, |bot| bot.due(now));
    edit(home, |bots| Ok(bots.claim_due(now, offset, limit, &spent))).map(|(_, claimed)| claimed)
}

pub fn claim_now(home: &Home, id: u64, now: u64) -> Result<Bot, String> {
    let spent = spent_by_capped(home, &load(home), now, &local_offset_ms, |bot| bot.id == id);
    edit(home, |bots| bots.claim_now(id, now, &spent)).map(|(_, claimed)| claimed)
}

pub fn attach(home: &Home, id: u64, at: u64, agent: AgentId, note: &str) -> Result<(), String> {
    edit(home, |bots| {
        bots.attach(id, at, agent, note);
        Ok(())
    })
    .map(|_| ())
}

pub fn attach_chat(home: &Home, id: u64, agent: Option<AgentId>) -> Result<(), String> {
    edit(home, |bots| bots.set_chat_agent(id, agent)).map(|_| ())
}

pub fn fail(home: &Home, id: u64, at: u64, note: &str) -> Result<(), String> {
    edit(home, |bots| {
        bots.fail(id, at, note, now_ms());
        Ok(())
    })
    .map(|_| ())
}

pub fn settle(home: &Home, now: u64, outcomes: &HashMap<AgentId, Outcome>) -> Result<Vec<u64>, String> {
    edit(home, |bots| Ok(bots.settle(now, outcomes))).map(|(_, settled)| settled)
}

pub fn conclude(home: &Home, id: u64, at: u64, outcome: &Outcome) -> Result<(), String> {
    edit(home, |bots| {
        bots.conclude(id, at, now_ms(), outcome);
        Ok(())
    })
    .map(|_| ())
}

pub fn take_failures(home: &Home) -> Result<Vec<Failure>, String> {
    edit(home, |bots| Ok(bots.failures())).map(|(_, failures)| failures)
}

pub fn set_webhook(home: &Home, id: u64, enable: bool, rotate: bool) -> Result<Option<String>, String> {
    let vault = Vault::open(home).map_err(|err| err.to_string())?;
    let name = vault::webhook_name(id);
    let now = now_ms();
    let current = load(home).find(id).ok_or_else(|| UNKNOWN.to_string())?.webhook.clone();
    if !enable {
        edit(home, |bots| bots.set_webhook(id, None, now))?;
        vault.delete(&name).map_err(|err| err.to_string())?;
        return Ok(None);
    }
    if current.is_some() && !rotate {
        return Err(HOOK_ON.to_string());
    }
    let generated = |err: io::Error| err.to_string();
    let hook_id = to_hex(&random_bytes::<HOOK_ID_BYTES>().map_err(generated)?);
    let token = to_hex(&random_bytes::<HOOK_TOKEN_BYTES>().map_err(generated)?);
    vault.set(&name, &Secret::new(token.as_str())).map_err(generated)?;
    edit(home, |bots| bots.set_webhook(id, Some(Webhook { hook_id }), now))?;
    Ok(Some(token))
}

pub fn webhook_token(home: &Home, id: u64) -> Option<Secret> {
    Vault::open(home).ok()?.get(&vault::webhook_name(id)).ok().flatten()
}

pub fn forget(home: &Home, id: u64) -> io::Result<()> {
    let _ = Vault::open(home).and_then(|vault| vault.delete(&vault::webhook_name(id)));
    match home.bot_memory_dir(id).parent() {
        Some(folder) => fsutil::remove_dir_all_retry(folder),
        None => Ok(()),
    }
}

fn memory_notes(home: &Home, bot: &Bot) -> String {
    let Ok(mut file) = File::open(bot.memory_dir(home).join(MEMORY_FILE)) else { return String::new() };
    let Ok(length) = file.metadata().map(|meta| meta.len()) else { return String::new() };
    let start = length.saturating_sub(MAX_MEMORY_BYTES as u64);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(MAX_MEMORY_BYTES as u64).read_to_end(&mut bytes).is_err()
    {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let kept = match (start > 0, text.find('\n')) {
        (true, Some(line)) => &text[line + 1..],
        (true, None) => text.trim_start_matches('\u{FFFD}'),
        (false, _) => &text,
    };
    kept.trim().to_string()
}

pub fn task(home: &Home, bot: &Bot) -> String {
    if !bot.memory {
        return bot.instructions.clone();
    }
    let folder = bot.memory_dir(home);
    let _ = std::fs::create_dir_all(&folder);
    let notes = memory_notes(home, bot);
    let notes = if notes.is_empty() { NO_NOTES } else { notes.as_str() };
    format!(
        "{}\n\n## Memory of this bot\n\nNotes from your earlier runs, oldest first:\n\n{notes}\n\nBefore you finish, append to {} \
         what the next run should know: what you did, what you found and what is left. Create the file if it does \
         not exist and never rewrite earlier notes. Keep each entry short.",
        bot.instructions,
        folder.join(MEMORY_FILE).display()
    )
}

pub fn visible_task(task: &str) -> String {
    let Some(start) = task.find(MEMORY_HEADER) else { return task.to_string() };
    let after = &task[start..];
    let rest = after.find(MEMORY_TAIL).map_or("", |end| &after[end + MEMORY_TAIL.len()..]);
    format!("{}{rest}", &task[..start]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botcheck;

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
            check: None,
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
    fn a_bot_keeps_a_cleaned_check_that_an_update_can_change_or_remove_and_a_bad_one_is_refused() {
        let mut bots = Bots::default();
        let watch = Check { command: "  ./watch.sh  ".into(), timeout_secs: 30 };
        let id = bots.add(&with("Watcher", |d| d.check = Some(watch.clone())), NOON, &utc).unwrap();
        assert_eq!(bots.find(id).unwrap().check, Some(Check { command: "./watch.sh".into(), timeout_secs: 30 }));
        let blank = Check { command: " ".into(), timeout_secs: 30 };
        assert!(bots.add(&with("Blank", |d| d.check = Some(blank.clone())), NOON, &utc).is_err());
        let slow = Check { command: "x".into(), timeout_secs: 601 };
        assert!(bots.update(id, &with("Watcher", |d| d.check = Some(slow.clone())), NOON, &utc).is_err());
        assert!(bots.find(id).unwrap().check.is_some(), "a refused edit changes nothing");
        bots.update(id, &with("Watcher", |d| d.check = Some(Check::new("other.sh", None))), NOON + 1, &utc).unwrap();
        assert_eq!(bots.find(id).unwrap().check, Some(Check { command: "other.sh".into(), timeout_secs: 60 }));
        bots.update(id, &draft("Watcher"), NOON + 2, &utc).unwrap();
        assert_eq!(bots.find(id).unwrap().check, None);
        let plain = serde_json::to_string(&bots).unwrap();
        assert!(!plain.contains("check"), "{plain}");
    }

    #[test]
    fn a_run_ended_by_its_check_is_skipped_at_no_cost_without_an_alert_and_a_second_ending_changes_nothing() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Watcher"), NOON, &utc).unwrap();
        bots.claim_now(id, NOON, &HashMap::new()).unwrap();
        assert!(bots.find(id).unwrap().running());
        let mut skipped = Outcome::new(RunResult::SkippedCheck, botcheck::NOTHING_NEW.to_string());
        skipped.cost = Some(0);
        bots.conclude(id, NOON, NOON + 10, &skipped);
        let run = &bots.find(id).unwrap().history[0];
        assert_eq!(
            (run.result, run.note.as_str(), run.cost, run.ended, run.agent, run.pending_alert),
            (RunResult::SkippedCheck, "Check found nothing new", Some(0), Some(NOON + 10), None, false)
        );
        assert!(!bots.find(id).unwrap().running());
        assert!(bots.failures().is_empty());
        let failed = Outcome::new(RunResult::Failed, "later".to_string());
        bots.conclude(id, NOON, NOON + 20, &failed);
        assert_eq!(bots.find(id).unwrap().history[0].result, RunResult::SkippedCheck);
        assert!(bots.claim_now(id, NOON + 30, &HashMap::new()).is_ok(), "the bot can run again");
    }

    #[test]
    fn a_failed_check_is_a_failed_run_that_raises_an_alert() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Watcher"), NOON, &utc).unwrap();
        bots.claim_now(id, NOON, &HashMap::new()).unwrap();
        let mut broken = Outcome::new(RunResult::Failed, "Check failed with exit code 2".to_string());
        broken.summary = "Check failed with exit code 2: boom".to_string();
        bots.conclude(id, NOON, NOON + 10, &broken);
        let found = bots.failures();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].run.summary, "Check failed with exit code 2: boom");
    }

    #[test]
    fn a_run_still_waiting_for_its_check_is_not_called_never_started_until_the_check_could_have_ended() {
        let mut bots = Bots::default();
        let id = bots.add(&with("Watcher", |d| d.check = Some(Check::new("slow.sh", Some(600)))), NOON, &utc).unwrap();
        bots.claim_now(id, NOON, &HashMap::new()).unwrap();
        assert!(bots.settle(NOON + routines::START_LIMIT_MS + 1, &HashMap::new()).is_empty());
        assert!(bots.find(id).unwrap().running());
        let late = NOON + routines::START_LIMIT_MS + 600_000 + 1;
        assert_eq!(bots.settle(late, &HashMap::new()), vec![id]);
        assert_eq!(bots.find(id).unwrap().history[0].result, RunResult::Failed);
        let plain = bots.add(&draft("Plain"), NOON, &utc).unwrap();
        bots.claim_now(plain, NOON, &HashMap::new()).unwrap();
        assert_eq!(bots.settle(NOON + routines::START_LIMIT_MS + 1, &HashMap::new()), vec![plain]);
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
    fn every_new_bot_gets_its_own_random_avatar_seed_and_the_flat_style() {
        let mut bots = Bots::default();
        let first = bots.add(&draft("One"), NOON, &utc).unwrap();
        let second = bots.add(&draft("Two"), NOON, &utc).unwrap();
        let (one, two) = (bots.find(first).unwrap(), bots.find(second).unwrap());
        assert!(valid_avatar_seed(&one.avatar_seed) && valid_avatar_seed(&two.avatar_seed));
        assert_ne!(one.avatar_seed, two.avatar_seed);
        assert_eq!((one.avatar_color.clone(), one.avatar_style), (None, AvatarStyle::Flat));
    }

    #[test]
    fn bots_saved_before_avatars_and_migrated_routines_get_a_seed_derived_from_their_id() {
        let old: Bot = serde_json::from_str(
            r#"{"id":7,"name":"n","instructions":"i","agent":"codex","folder":"/w","enabled":true}"#,
        )
        .unwrap();
        assert_eq!((old.avatar_seed.as_str(), old.avatar_style), ("", AvatarStyle::Flat));
        let home = temp_home("avatar-seed");
        fsutil::write_json_atomic(&path(&home), &Bots { bots: vec![old], next: 7 }).unwrap();
        assert_eq!(load(&home).find(7).unwrap().avatar_seed, "bot-7");
        let routine: Routine =
            serde_json::from_str::<routines::Routines>(SAMPLE_ROUTINES).unwrap().routines()[0].clone();
        assert_eq!(Bot::from_routine(&routine, NOON).avatar_seed, format!("bot-{}", routine.id));
    }

    #[test]
    fn a_bot_can_be_talked_to_unless_it_is_paused_or_over_its_cap() {
        let mut bots = Bots::default();
        let id = bots.add(&Draft { daily_cap: Some(100), ..draft("Talker") }, NOON, &utc).unwrap();
        let none = HashMap::new();
        let spent = |amount: u64| HashMap::from([(id, DaySpend { cost: amount, unpriced: false })]);
        let bot = |bots: &Bots| bots.find(id).unwrap().clone();
        assert_eq!(bot(&bots).chat_allowed(NOON, &none), Ok(()));
        assert_eq!(bot(&bots).chat_allowed(NOON, &spent(99)), Ok(()));
        assert_eq!(bot(&bots).chat_allowed(NOON, &spent(100)).unwrap_err(), OVER_CAP_TODAY);
        bots.set_enabled(id, false, NOON, &utc).unwrap();
        assert_eq!(bot(&bots).chat_allowed(NOON, &none).unwrap_err(), botchat::PAUSED);
        bots.set_enabled(id, true, NOON, &utc).unwrap();
        bots.bots[0].paused_until = Some(NOON + 1);
        assert_eq!(bot(&bots).chat_allowed(NOON, &none).unwrap_err(), OVER_CAP_TODAY);
        assert_eq!(bot(&bots).chat_allowed(NOON + 1, &none), Ok(()), "the pause of the day ends");
    }

    #[test]
    fn the_agent_of_a_chat_links_to_its_bot_like_the_agent_of_a_run_and_is_kept_on_disk() {
        let home = temp_home("chat-agent");
        let (_, id) = edit(&home, |bots| bots.add(&draft("Talker"), NOON, &utc)).unwrap();
        assert!(load(&home).links().is_empty());
        attach_chat(&home, id, Some(31)).unwrap();
        assert_eq!(load(&home).find(id).unwrap().chat_agent, Some(31));
        assert_eq!(load(&home).links().get(&31), Some(&(id, RunResult::Running)));
        let sent = serde_json::to_value(load(&home).bots()).unwrap();
        assert_eq!(sent[0]["chatAgent"], 31);
        attach_chat(&home, id, None).unwrap();
        assert!(load(&home).links().is_empty());
        assert!(serde_json::to_value(load(&home).bots()).unwrap()[0].get("chatAgent").is_none());
        assert_eq!(attach_chat(&home, 99, Some(1)).unwrap_err(), UNKNOWN);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_avatar_is_changed_with_a_valid_color_and_seed_and_nothing_else_moves() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Face"), NOON, &utc).unwrap();
        let before = bots.find(id).unwrap().clone();
        bots.set_avatar(id, Some(" my-seed_1 "), Some(" #3B93F0 "), AvatarStyle::Plush, NOON + 1).unwrap();
        let bot = bots.find(id).unwrap();
        assert_eq!(bot.avatar_seed, "my-seed_1");
        assert_eq!(bot.avatar_color.as_deref(), Some("#3b93f0"));
        assert_eq!(bot.avatar_style, AvatarStyle::Plush);
        assert_eq!((bot.updated_at, bot.name.as_str()), (NOON + 1, before.name.as_str()));
        bots.set_avatar(id, None, Some(""), AvatarStyle::Flat, NOON + 2).unwrap();
        let bot = bots.find(id).unwrap();
        assert_eq!((bot.avatar_seed.as_str(), bot.avatar_color.clone()), ("my-seed_1", None));
    }

    #[test]
    fn a_bad_avatar_seed_or_color_is_refused_and_leaves_the_bot_as_it_was() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Face"), NOON, &utc).unwrap();
        let before = bots.find(id).unwrap().clone();
        for color in ["blue", "#12345", "#1234567", "#12345g", "3b93f0"] {
            let result = bots.set_avatar(id, None, Some(color), AvatarStyle::Flat, NOON);
            assert_eq!(result, Err(BAD_AVATAR_COLOR.to_string()), "{color}");
        }
        for seed in ["", "  ", "a b", "x/../y", &"a".repeat(MAX_AVATAR_SEED_CHARS + 1)] {
            let result = bots.set_avatar(id, Some(seed), None, AvatarStyle::Flat, NOON);
            assert_eq!(result, Err(BAD_AVATAR_SEED.to_string()), "{seed}");
        }
        assert_eq!(bots.set_avatar(99, None, None, AvatarStyle::Flat, NOON), Err(UNKNOWN.to_string()));
        assert_eq!(bots.find(id).unwrap(), &before);
    }

    #[test]
    fn the_avatar_travels_as_camel_case_and_a_missing_color_is_left_out() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Wire"), NOON, &utc).unwrap();
        let sent = serde_json::to_value(bots.find(id).unwrap()).unwrap();
        assert!(sent.get("avatarSeed").is_some() && sent.get("avatarColor").is_none());
        assert_eq!(sent["avatarStyle"], "flat");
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
    const LATE: u64 = routines::ON_TIME_MS + 1_000;

    fn bot_due_at(home: &Home, draft: &Draft, due: u64) -> u64 {
        let (_, id) = edit(home, |bots| {
            let id = bots.add(draft, NOON, &utc)?;
            bots.bots.iter_mut().find(|bot| bot.id == id).unwrap().next_due = Some(due);
            Ok(id)
        })
        .unwrap();
        id
    }

    fn ids(claimed: &[Bot]) -> Vec<u64> {
        claimed.iter().map(|bot| bot.id).collect()
    }

    #[test]
    fn a_due_bot_is_claimed_once_and_moves_to_the_nearest_of_its_schedules() {
        let home = temp_home("claim");
        let both = with("Both", |draft| {
            draft.triggers.schedules = vec![Schedule::Every { hours: 2 }, Schedule::Daily { at: 0 }];
        });
        let id = bot_due_at(&home, &both, NOON);
        assert!(claim_due(&home, NOON - 1, &utc, 2).unwrap().is_empty(), "not yet");
        let claimed = claim_due(&home, NOON, &utc, 2).unwrap();
        assert_eq!(ids(&claimed), [id]);
        assert_eq!(claimed[0].history[0].result, RunResult::Running);
        assert!(claim_due(&home, NOON, &utc, 2).unwrap().is_empty(), "the same moment fires it only once");
        let bot = load(&home).find(id).unwrap().clone();
        assert_eq!((bot.last_run, bot.next_due), (Some(NOON), Some(NOON + 2 * HOUR)));
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_bot_by_hand_runs_on_demand_but_not_twice_and_a_paused_or_unscheduled_one_never_fires() {
        let home = temp_home("manual");
        let by_hand = with("Hand", |draft| draft.triggers = Triggers { manual: true, schedules: Vec::new() });
        let (_, id) = edit(&home, |bots| bots.add(&by_hand, NOON, &utc)).unwrap();
        assert_eq!(load(&home).find(id).unwrap().next_due, None);
        assert!(claim_due(&home, NOON + 30 * HOUR, &utc, 2).unwrap().is_empty());
        let run = claim_now(&home, id, NOON).unwrap();
        assert_eq!((run.history[0].result, run.last_run), (RunResult::Running, Some(NOON)));
        assert_eq!(claim_now(&home, id, NOON + 1).unwrap_err(), BUSY, "a bot that is running is not run twice");
        assert_eq!(claim_now(&home, id + 1, NOON).unwrap_err(), UNKNOWN);
        let paused = bot_due_at(&home, &draft("Paused"), NOON);
        edit(&home, |bots| {
            bots.set_enabled(paused, false, NOON, &utc)?;
            bots.bots.iter_mut().find(|bot| bot.id == paused).unwrap().next_due = Some(NOON);
            Ok(())
        })
        .unwrap();
        assert!(claim_due(&home, NOON + 30 * HOUR, &utc, 5).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_missed_run_is_skipped_or_run_on_open_by_the_policy_of_the_bot() {
        let home = temp_home("missed");
        let skip = bot_due_at(&home, &with("Skip", |draft| draft.missed = Missed::Skip), NOON);
        let open = bot_due_at(&home, &with("Open", |draft| draft.missed = Missed::RunOnOpen), NOON);
        let claimed = claim_due(&home, NOON + LATE, &utc, 5).unwrap();
        assert_eq!(ids(&claimed), [open]);
        let bots = load(&home);
        let skipped = bots.find(skip).unwrap();
        assert!(skipped.history.is_empty(), "a skipped run leaves no run behind");
        assert!(skipped.next_due.unwrap() > NOON + LATE, "and the schedule moved on");
        assert_eq!(bots.find(open).unwrap().history.len(), 1);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_due_bot_still_running_is_recorded_as_skipped_and_each_tick_starts_a_bounded_number() {
        let home = temp_home("busy");
        let busy = bot_due_at(&home, &draft("Busy"), NOON);
        claim_now(&home, busy, NOON - HOUR).unwrap();
        assert!(claim_due(&home, NOON, &utc, 2).unwrap().is_empty());
        assert_eq!(load(&home).find(busy).unwrap().history[0].result, RunResult::SkippedRunning);
        let others: Vec<u64> = (0..5).map(|number| bot_due_at(&home, &draft(&format!("b{number}")), NOON)).collect();
        let claimed = claim_due(&home, NOON, &utc, 2).unwrap();
        assert_eq!(claimed.len(), 2);
        let bots = load(&home);
        let waiting = others.iter().filter(|id| bots.find(**id).unwrap().next_due == Some(NOON)).count();
        assert_eq!(waiting, 3, "the rest wait for the next tick");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_warning_given_when_the_agent_starts_stays_as_the_note_of_a_run_that_ends_without_one() {
        let home = temp_home("warned");
        let (_, id) = edit(&home, |bots| bots.add(&draft("Warned"), NOON, &utc)).unwrap();
        claim_now(&home, id, NOON).unwrap();
        attach(&home, id, NOON, 7, "connectors: github: the login expired").unwrap();
        assert_eq!(load(&home).find(id).unwrap().history[0].note, "connectors: github: the login expired");
        let outcomes = HashMap::from([(7, Outcome::new(RunResult::Passed, String::new()))]);
        settle(&home, NOON + 5_000, &outcomes).unwrap();
        let bots = load(&home);
        let run = &bots.find(id).unwrap().history[0];
        assert_eq!((run.result, run.note.as_str()), (RunResult::Passed, "connectors: github: the login expired"));
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_run_ends_with_its_duration_summary_and_cost_and_a_failure_is_alerted_once() {
        let home = temp_home("outcome");
        let (_, ok) = edit(&home, |bots| bots.add(&draft("Ok"), NOON, &utc)).unwrap();
        let (_, bad) = edit(&home, |bots| bots.add(&draft("Bad"), NOON, &utc)).unwrap();
        for (id, agent) in [(ok, 7), (bad, 8)] {
            claim_now(&home, id, NOON).unwrap();
            attach(&home, id, NOON, agent, "").unwrap();
        }
        let long = "r".repeat(MAX_SUMMARY_CHARS + 50);
        let outcomes = HashMap::from([
            (
                7,
                Outcome {
                    summary: long,
                    cost: Some(1_234),
                    unpriced: true,
                    ..Outcome::new(RunResult::Passed, String::new())
                },
            ),
            (8, Outcome::new(RunResult::TestsFailed, routines::TESTS_FAILED.to_string())),
        ]);
        let settled = settle(&home, NOON + 5_000, &outcomes).unwrap();
        assert_eq!(settled.len(), 2);
        let bots = load(&home);
        let run = &bots.find(ok).unwrap().history[0];
        assert_eq!(
            (run.result, run.ended, run.cost, run.unpriced),
            (RunResult::Passed, Some(NOON + 5_000), Some(1_234), true)
        );
        assert_eq!((run.summary.chars().count(), run.agent), (MAX_SUMMARY_CHARS, Some(7)));
        assert!(!run.pending_alert);
        assert!(bots.has_failures());
        let failures = take_failures(&home).unwrap();
        assert_eq!(failures.len(), 1);
        assert_eq!((failures[0].routine, failures[0].name.as_str()), (bad, "Bad"));
        assert_eq!(failures[0].run.note, routines::TESTS_FAILED);
        assert!(take_failures(&home).unwrap().is_empty(), "a failure is announced once");
        assert!(!load(&home).has_failures());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_run_that_never_started_or_never_ends_fails_and_a_start_error_is_kept_bounded() {
        let home = temp_home("limits");
        let (_, never) = edit(&home, |bots| bots.add(&draft("Never"), NOON, &utc)).unwrap();
        let (_, long) = edit(&home, |bots| bots.add(&draft("Long"), NOON, &utc)).unwrap();
        let (_, broken) = edit(&home, |bots| bots.add(&draft("Broken"), NOON, &utc)).unwrap();
        claim_now(&home, never, NOON).unwrap();
        claim_now(&home, long, NOON).unwrap();
        attach(&home, long, NOON, 5, "").unwrap();
        claim_now(&home, broken, NOON).unwrap();
        edit(&home, |bots| {
            bots.fail(broken, NOON, &"x".repeat(routines::MAX_NOTE_CHARS + 20), NOON + 7);
            Ok(())
        })
        .unwrap();
        assert!(settle(&home, NOON + 60_000, &HashMap::new()).unwrap().is_empty(), "too early to give up");
        let settled = settle(&home, NOON + 3 * 24 * HOUR, &HashMap::new()).unwrap();
        assert_eq!(settled.len(), 2);
        let bots = load(&home);
        assert_eq!(bots.find(never).unwrap().history[0].note, routines::NEVER_STARTED);
        assert_eq!(bots.find(long).unwrap().history[0].note, "still running after 48h");
        let run = &bots.find(broken).unwrap().history[0];
        assert_eq!(
            (run.result, run.ended, run.note.chars().count()),
            (RunResult::Failed, Some(NOON + 7), routines::MAX_NOTE_CHARS)
        );
        assert!(run.pending_alert);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_history_of_a_bot_keeps_the_latest_runs_only() {
        let home = temp_home("history");
        let (_, id) = edit(&home, |bots| bots.add(&draft("Busy"), NOON, &utc)).unwrap();
        for step in 0..routines::MAX_HISTORY as u64 + 5 {
            claim_now(&home, id, NOON + step).unwrap();
            edit(&home, |bots| {
                bots.fail(id, NOON + step, "boom", NOON + step);
                Ok(())
            })
            .unwrap();
        }
        let bot = load(&home).find(id).unwrap().clone();
        assert_eq!(bot.history.len(), routines::MAX_HISTORY);
        assert_eq!(bot.history[0].at, NOON + routines::MAX_HISTORY as u64 + 4);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_notes_of_the_bot_go_into_the_next_run_bounded_to_the_latest_ones() {
        let home = temp_home("memory");
        let (_, id) = edit(&home, |bots| bots.add(&draft("Rememberer"), NOON, &utc)).unwrap();
        let bot = load(&home).find(id).unwrap().clone();
        let fresh = task(&home, &bot);
        let file = bot.memory_dir(&home).join(MEMORY_FILE);
        assert!(fresh.starts_with("summarize the open pull requests\n\n## Memory of this bot"), "{fresh}");
        assert!(fresh.contains(NO_NOTES) && fresh.contains(&file.display().to_string()));
        assert!(bot.memory_dir(&home).is_dir(), "the folder is ready for the agent to write in");
        let notes: String = (0..5_000).map(|number| format!("note {number:05}\n")).collect();
        std::fs::write(&file, &notes).unwrap();
        let with_notes = task(&home, &bot);
        let kept = memory_notes(&home, &bot);
        assert!(kept.len() <= MAX_MEMORY_BYTES, "{}", kept.len());
        assert!(kept.starts_with("note ") && kept.ends_with("note 04999"), "a whole line first, the newest last");
        assert!(!with_notes.contains("note 00000") && with_notes.contains("note 04999"));
        assert!(with_notes.len() < MAX_MEMORY_BYTES + bot.instructions.len() + 1_000);
        std::fs::write(&file, "é".repeat(MAX_MEMORY_BYTES + 3)).unwrap();
        assert!(!memory_notes(&home, &bot).contains('\u{FFFD}'));
        assert_eq!(visible_task(&fresh), "summarize the open pull requests");
        assert_eq!(visible_task(&with_notes), "summarize the open pull requests");
        assert_eq!(visible_task("plain task"), "plain task");
        let chat = format!("{fresh}\n\n## Chat\n\nhello");
        assert_eq!(visible_task(&chat), "summarize the open pull requests\n\n## Chat\n\nhello");
        let forgetful = Bot { memory: false, ..bot.clone() };
        assert_eq!(task(&home, &forgetful), "summarize the open pull requests");
        forget(&home, id).unwrap();
        assert!(!bot.memory_dir(&home).exists() && !home.root().join("bots").join(id.to_string()).exists());
        forget(&home, id).unwrap();
        assert!(task(&home, &bot).contains(NO_NOTES), "a bot without a folder starts clean");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_routine_edit_changes_what_a_routine_has_and_keeps_the_rest_of_the_bot() {
        let home = temp_home("alias");
        let rich = with("Rich", |draft| {
            draft.triggers.schedules = vec![Schedule::Daily { at: 60 }, Schedule::Every { hours: 6 }];
            draft.connectors = vec!["github".into()];
            draft.autonomy = Autonomy::AskBefore;
        });
        let (_, id) = edit(&home, |bots| bots.add(&rich, NOON, &utc)).unwrap();
        let routine = routines::Draft {
            name: "Rich".into(),
            folder: "/work/other".into(),
            agent: AgentKind::Claude,
            instruction: "do the other thing".into(),
            schedule: Schedule::Weekdays { days: vec![1], at: 30 },
            missed: Missed::RunOnOpen,
        };
        edit(&home, |bots| {
            let merged = Draft::over(bots.find(id).unwrap(), &routine);
            bots.update(id, &merged, NOON + 1, &utc)
        })
        .unwrap();
        let bot = load(&home).find(id).unwrap().clone();
        assert_eq!(
            (bot.folder.as_str(), bot.instructions.as_str(), bot.missed),
            ("/work/other", "do the other thing", Missed::RunOnOpen)
        );
        assert_eq!(
            bot.triggers.schedules,
            [Schedule::Weekdays { days: vec![1], at: 30 }, Schedule::Every { hours: 6 }]
        );
        assert_eq!((bot.model.as_deref(), bot.effort.as_deref()), (Some("claude-opus-5-5"), Some("high")));
        assert_eq!((bot.autonomy, bot.connectors.clone()), (Autonomy::AskBefore, vec!["github".to_string()]));
        let switched = routines::Draft { agent: AgentKind::Codex, ..routine.clone() };
        let merged = Draft::over(&bot, &switched);
        assert_eq!(
            (merged.agent, merged.model, merged.effort),
            (AgentKind::Codex, None, None),
            "a model of another agent is dropped"
        );
        let created = Draft::from_routine(&routine);
        assert_eq!((created.triggers.manual, created.triggers.schedules.len(), created.memory), (true, 1, true));
        let view = bot.as_routine();
        assert_eq!(
            (view.schedule.clone(), view.instruction.as_str(), view.history.len()),
            (Schedule::Weekdays { days: vec![1], at: 30 }, "do the other thing", 0)
        );
        let by_hand = Bot { triggers: Triggers { manual: true, schedules: Vec::new() }, ..bot };
        assert_eq!(by_hand.summary().schedule, Schedule::Every { hours: routines::MAX_EVERY_HOURS });
        assert!(by_hand.summary().manual_only);
        let same = routines::Draft { schedule: by_hand.legacy_schedule(), ..routine.clone() };
        let untouched = Draft::over(&by_hand, &same);
        assert!(untouched.triggers.schedules.is_empty(), "editing a manual bot does not schedule it");
        let chosen = routines::Draft { schedule: Schedule::Daily { at: 30 }, ..same };
        assert_eq!(Draft::over(&by_hand, &chosen).triggers.schedules, [Schedule::Daily { at: 30 }]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    fn spend_for(home: &Home, bot: u64, at: u64, key: &str, input: u64) -> u64 {
        spend_with(home, bot, at, key, "claude-opus-4-7", input);
        let counts = crate::tokens::Counts { input, output: 0, cache_read: 0, cache_write: 0 };
        Prices::builtin().cost("claude-opus-4-7", &counts).unwrap().total()
    }

    fn spend_with(home: &Home, bot: u64, at: u64, key: &str, model: &str, input: u64) {
        let counts = crate::tokens::Counts { input, output: 0, cache_read: 0, cache_write: 0 };
        let who = spend::Who {
            agent: 9,
            name: "agent".into(),
            kind: AgentKind::Claude,
            bot: Some(bot.to_string()),
            routine: None,
            project: "app".into(),
            device: "pc".into(),
        };
        let usage = crate::tokens::Spent { at, model: model.into(), counts, key: key.into() };
        spend::record(home, &who, &[usage]).unwrap();
    }

    fn capped(cap: u64) -> Draft {
        with("Capped", |draft| draft.daily_cap = Some(cap))
    }

    #[test]
    fn a_bot_over_its_daily_cap_does_not_start_records_a_skipped_run_alerts_and_resumes_the_next_day() {
        let home = temp_home("cap");
        let id = bot_due_at(&home, &capped(1), NOON);
        let paid = spend_for(&home, id, NOON - HOUR, "a", 1_000_000);
        assert!(paid > 1);
        edit(&home, |bots| {
            bots.bots.iter_mut().find(|bot| bot.id == id).unwrap().daily_cap = Some(paid);
            Ok(())
        })
        .unwrap();
        assert!(claim_due(&home, NOON, &utc, 2).unwrap().is_empty(), "over the cap nothing starts");
        let bot = load(&home).find(id).unwrap().clone();
        let tomorrow = (NOON / DAY_MS + 1) * DAY_MS;
        assert_eq!(bot.history.len(), 1);
        assert_eq!((bot.history[0].result, bot.history[0].note.as_str()), (RunResult::SkippedCap, OVER_CAP));
        assert_eq!((bot.paused_until, bot.running(), bot.enabled), (Some(tomorrow), false, true));
        let alerts = take_failures(&home).unwrap();
        assert_eq!((alerts.len(), alerts[0].routine, alerts[0].run.result), (1, id, RunResult::SkippedCap));
        assert!(take_failures(&home).unwrap().is_empty());
        edit(&home, |bots| {
            bots.bots.iter_mut().find(|bot| bot.id == id).unwrap().next_due = Some(NOON + HOUR);
            Ok(())
        })
        .unwrap();
        assert!(claim_due(&home, NOON + HOUR, &utc, 2).unwrap().is_empty());
        assert_eq!(load(&home).find(id).unwrap().history.len(), 1, "a paused bot adds no more runs or alerts");
        assert_eq!(claim_now(&home, id, NOON + HOUR).unwrap_err(), OVER_CAP_TODAY);
        edit(&home, |bots| {
            bots.bots.iter_mut().find(|bot| bot.id == id).unwrap().next_due = Some(tomorrow + HOUR);
            Ok(())
        })
        .unwrap();
        let claimed = claim_due(&home, tomorrow + HOUR, &utc, 2).unwrap();
        assert_eq!(ids(&claimed), [id], "yesterday's spending does not count today");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_bot_under_its_cap_or_without_one_starts_and_only_its_own_spending_today_counts() {
        let home = temp_home("under");
        let id = bot_due_at(&home, &capped(1), NOON);
        let other = bot_due_at(&home, &draft("Other"), NOON);
        let paid = spend_for(&home, id, NOON - HOUR, "a", 1_000_000);
        spend_for(&home, other, NOON - HOUR, "b", 9_000_000);
        spend_for(&home, id, NOON - DAY_MS, "c", 9_000_000);
        edit(&home, |bots| {
            bots.bots.iter_mut().find(|bot| bot.id == id).unwrap().daily_cap = Some(paid + 1);
            Ok(())
        })
        .unwrap();
        let spent = spent_today(&home, &[id, other], NOON, &utc);
        assert_eq!(
            spent.get(&id),
            Some(&DaySpend { cost: paid, unpriced: false }),
            "yesterday and other bots are not counted"
        );
        let claimed = claim_due(&home, NOON, &utc, 5).unwrap();
        assert_eq!(ids(&claimed), [id, other]);
        assert!(load(&home).find(id).unwrap().paused_until.is_none());
        assert!(spent_today(&home, &[], NOON, &utc).is_empty());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn usage_without_a_known_price_counts_as_unknown_and_stops_a_capped_bot_for_the_day() {
        let home = temp_home("unpriced");
        let id = bot_due_at(&home, &capped(5_000_000), NOON);
        let uncapped = bot_due_at(&home, &draft("Free"), NOON);
        spend_with(&home, id, NOON - HOUR, "a", "model-nobody-prices", 1_000);
        spend_with(&home, uncapped, NOON - HOUR, "b", "model-nobody-prices", 1_000);
        let spent = spent_today(&home, &[id, uncapped], NOON, &utc);
        assert_eq!(spent.get(&id), Some(&DaySpend { cost: 0, unpriced: true }));
        let (_, refused) = edit(&home, |bots| Ok(bots.claim_now(id, NOON, &spent))).unwrap();
        assert_eq!(refused.unwrap_err(), UNPRICED_TODAY);
        let claimed = claim_due(&home, NOON, &utc, 5).unwrap();
        assert_eq!(ids(&claimed), [uncapped], "a bot without a cap keeps running");
        let skipped = load(&home).find(id).unwrap().history[0].clone();
        assert_eq!((skipped.result, skipped.note.as_str()), (RunResult::SkippedCap, UNPRICED));
        assert!(load(&home).find(id).unwrap().paused(NOON));
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_spending_of_today_is_read_again_only_when_the_ledger_changes() {
        let home = temp_home("stamp");
        let id = bot_due_at(&home, &draft("Watched"), NOON);
        let first = spend_for(&home, id, NOON - HOUR, "a", 1_000_000);
        let cost = |home: &Home| spent_today(home, &[id], NOON, &utc).get(&id).map(|spent| spent.cost);
        assert_eq!(cost(&home), Some(first));
        assert_eq!(cost(&home), Some(first), "the same file gives the same answer");
        let second = spend_for(&home, id, NOON - HOUR, "b", 2_000_000);
        assert_eq!(cost(&home), Some(first + second), "an appended line is seen");
        spend_for(&home, id, NOON - DAY_MS, "c", 3_000_000);
        assert_eq!(cost(&home), Some(first + second), "other days are never counted");
        assert_eq!(spent_today(&home, &[id], NOON + DAY_MS, &utc).get(&id), None, "a new day starts clean");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn raising_the_cap_lifts_the_pause_and_a_manual_run_over_the_cap_is_refused() {
        let home = temp_home("raise");
        let id = bot_due_at(&home, &capped(1), NOON);
        let paid = spend_for(&home, id, NOON - HOUR, "a", 1_000_000);
        let capped_at = |cap: u64| Draft { daily_cap: Some(cap), ..capped(1) };
        edit(&home, |bots| bots.update(id, &capped_at(paid), NOON, &utc)).unwrap();
        let mut spent = HashMap::new();
        spent.insert(id, DaySpend { cost: paid, unpriced: false });
        let (_, refused) = edit(&home, |bots| Ok(bots.claim_now(id, NOON, &spent))).unwrap();
        assert_eq!(refused.unwrap_err(), OVER_CAP_TODAY);
        claim_due(&home, NOON, &utc, 2).unwrap();
        assert!(load(&home).find(id).unwrap().paused(NOON));
        edit(&home, |bots| bots.update(id, &capped_at(paid * 2), NOON, &utc)).unwrap();
        assert!(!load(&home).find(id).unwrap().paused(NOON));
        assert!(claim_now(&home, id, NOON).is_ok());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_level_a_kind_cannot_enforce_falls_back_to_asking_and_the_others_keep_their_level() {
        let kinds = [AgentKind::Claude, AgentKind::Codex, AgentKind::Antigravity];
        let mut bots = Bots::default();
        let id = bots.add(&draft("Base"), NOON, &utc).unwrap();
        let base = bots.find(id).unwrap().clone();
        for kind in AgentKind::ALL.into_iter().filter(|kind| kind.is_ai()) {
            for level in [Autonomy::FolderOnly, Autonomy::AskBefore, Autonomy::FullAccess] {
                let bot = Bot { agent: kind, autonomy: level, ..base.clone() };
                let wanted = match level {
                    Autonomy::FolderOnly if !kinds.contains(&kind) => Autonomy::AskBefore,
                    level => level,
                };
                assert_eq!(bot.effective_autonomy(), wanted, "{kind:?} {level:?}");
            }
        }
    }

    fn with_webhook(bots: &mut Bots, id: u64, hook: &str) {
        bots.set_webhook(id, Some(Webhook { hook_id: hook.into() }), NOON).unwrap();
    }

    #[test]
    fn a_webhook_run_is_recorded_with_its_trigger_next_to_manual_and_scheduled_ones() {
        let mut bots = Bots::default();
        let id = bots.add(&with("Hooked", |d| d.triggers.schedules.clear()), NOON, &utc).unwrap();
        with_webhook(&mut bots, id, "aa");
        let none = HashMap::new();
        let claimed = bots.claim_hook("aa", NOON, &none).unwrap();
        assert_eq!(claimed.history[0].trigger, Some(RunTrigger::Webhook));
        assert_eq!(claimed.last_run, Some(NOON));
        assert_eq!(bots.claim_hook("aa", NOON + 1, &none).unwrap_err(), BUSY, "a running bot is not started twice");
        let mut other = Bots::default();
        let manual = other.add(&draft("Manual"), NOON, &utc).unwrap();
        assert_eq!(other.claim_now(manual, NOON, &none).unwrap().history[0].trigger, Some(RunTrigger::Manual));
        let mut timed = Bots::default();
        timed.add(&with("Timed", |d| d.triggers.schedules = vec![Schedule::Every { hours: 1 }]), NOON, &utc).unwrap();
        let due = timed.bots()[0].next_due.unwrap();
        let started = timed.claim_due(due, &utc, 2, &none);
        assert_eq!(started[0].history[0].trigger, Some(RunTrigger::Schedule));
    }

    #[test]
    fn a_run_asked_for_in_telegram_is_recorded_with_its_trigger_and_keeps_the_limits_of_a_manual_run() {
        let mut bots = Bots::default();
        let id = bots.add(&with("Chatty", |d| d.daily_cap = Some(100)), NOON, &utc).unwrap();
        let none = HashMap::new();
        let claimed = bots.claim_telegram(id, NOON, &none).unwrap();
        assert_eq!(claimed.history[0].trigger, Some(RunTrigger::Telegram));
        assert_eq!(bots.claim_telegram(id, NOON + 1, &none).unwrap_err(), BUSY);
        assert_eq!(bots.claim_telegram(99, NOON, &none).unwrap_err(), UNKNOWN);
        let over = HashMap::from([(id, DaySpend { cost: 100, unpriced: false })]);
        let mut capped = Bots::default();
        let id = capped.add(&with("Capped", |d| d.daily_cap = Some(100)), NOON, &utc).unwrap();
        assert!(capped.claim_telegram(id, NOON, &over).is_err());
        assert!(capped.find(id).unwrap().history.is_empty());
        let wire = serde_json::to_string(&RunTrigger::Telegram).unwrap();
        assert_eq!(wire, "\"telegram\"");
    }

    #[test]
    fn a_webhook_finds_its_bot_by_the_hook_id_only_and_refuses_a_paused_or_capped_bot() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Hooked"), NOON, &utc).unwrap();
        assert!(bots.find_hook("aa").is_none(), "a bot without a webhook has no address");
        with_webhook(&mut bots, id, "aa");
        assert_eq!(bots.find_hook("aa").unwrap().id, id);
        assert!(bots.find_hook("ab").is_none());
        assert_eq!(bots.claim_hook("ab", NOON, &HashMap::new()).unwrap_err(), UNKNOWN);
        bots.set_enabled(id, false, NOON, &utc).unwrap();
        assert_eq!(bots.claim_hook("aa", NOON, &HashMap::new()).unwrap_err(), HOOK_PAUSED);
        assert!(bots.find(id).unwrap().history.is_empty(), "a refused call leaves no run");
        bots.set_enabled(id, true, NOON, &utc).unwrap();
        bots.update(id, &with("Hooked", |d| d.daily_cap = Some(1)), NOON, &utc).unwrap();
        let mut spent = HashMap::new();
        spent.insert(id, DaySpend { cost: 5, unpriced: false });
        assert_eq!(bots.claim_hook("aa", NOON, &spent).unwrap_err(), OVER_CAP_TODAY);
        bots.set_webhook(id, None, NOON).unwrap();
        assert!(bots.find_hook("aa").is_none(), "turning it off closes the address");
    }

    #[test]
    fn a_webhook_survives_an_edit_of_the_bot_and_never_writes_a_secret_to_the_file() {
        let mut bots = Bots::default();
        let id = bots.add(&draft("Hooked"), NOON, &utc).unwrap();
        with_webhook(&mut bots, id, "aa");
        bots.update(id, &with("Hooked", |d| d.instructions = "new".into()), NOON + 1, &utc).unwrap();
        assert_eq!(bots.find(id).unwrap().webhook, Some(Webhook { hook_id: "aa".into() }));
        let text = serde_json::to_string(&bots).unwrap();
        assert!(text.contains(r#""webhook":{"hookId":"aa"}"#), "{text}");
        let mut without = Bots::default();
        without.add(&draft("Plain"), NOON, &utc).unwrap();
        assert!(!serde_json::to_string(&without).unwrap().contains("webhook"));
    }
}
