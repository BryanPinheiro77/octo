use std::io;
use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::bot::{AvatarChange, BotChange};
use super::{Place, Request, agent_kind, text_file};
use crate::cli::print_json;
use crate::model::{AgentId, AgentKind};
use crate::mute::{Channel, FocusOn, Rule, Target};
use crate::profiles::{self, Profile};
use crate::pwa::hub::Hub;
use crate::pwa::protocol::{BotView, Overview, PhoneMsg};
use crate::routines::{self, Missed, Routine, Schedule};
use crate::util::now_ms;
use crate::views::{self, SavedView};

const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const MINUTES_PER_HOUR: u16 = 60;
const HOURS_PER_DAY: u16 = 24;
const MS_PER_MINUTE: u64 = 60_000;
const MS_PER_HOUR: u64 = 60 * MS_PER_MINUTE;
const MS_PER_DAY: u64 = 24 * MS_PER_HOUR;
const NO_SCHEDULE: &str = "give a schedule: --daily HH:MM, --weekdays mon,tue --at HH:MM or --every HOURS";
const NO_FOCUS: &str = "no focus";

pub(crate) fn time_of_day(text: &str) -> Result<u16, String> {
    let invalid = || format!("{text} is not a time; use HH:MM, for example 09:30");
    let (hour, minute) = text.split_once(':').ok_or_else(invalid)?;
    let (hour, minute) = (hour.parse::<u16>().map_err(|_| invalid())?, minute.parse::<u16>().map_err(|_| invalid())?);
    if hour >= HOURS_PER_DAY || minute >= MINUTES_PER_HOUR {
        return Err(invalid());
    }
    Ok(hour * MINUTES_PER_HOUR + minute)
}

pub(crate) fn weekday(text: &str) -> Result<u8, String> {
    let lower = text.to_ascii_lowercase();
    WEEKDAYS
        .iter()
        .position(|day| lower.starts_with(day))
        .and_then(|index| u8::try_from(index).ok())
        .ok_or_else(|| format!("{text} is not a weekday; use {}", WEEKDAYS.join(", ")))
}

pub(super) fn missed(text: &str) -> Result<Missed, String> {
    match text {
        "run" => Ok(Missed::RunOnOpen),
        "skip" => Ok(Missed::Skip),
        _ => Err("use run or skip".to_string()),
    }
}

fn span_ms(text: &str) -> Result<u64, String> {
    let invalid = || format!("{text} is not a duration; use a number and m, h or d, for example 2h");
    let unit = text.chars().last().ok_or_else(invalid)?;
    let unit_ms = match unit {
        'm' => MS_PER_MINUTE,
        'h' => MS_PER_HOUR,
        'd' => MS_PER_DAY,
        _ => return Err(invalid()),
    };
    let count = text[..text.len() - 1].parse::<u64>().map_err(|_| invalid())?;
    Ok(count.saturating_mul(unit_ms))
}

fn until(span: Option<u64>) -> Option<u64> {
    span.map(|span| now_ms().saturating_add(span))
}

fn channel(text: &str) -> Result<Channel, String> {
    match text {
        "desktop" => Ok(Channel::Desktop),
        "phone" => Ok(Channel::Phone),
        _ => Err("channel must be desktop or phone".to_string()),
    }
}

fn target(text: &str) -> Result<Target, String> {
    let invalid = || format!("{text} is not a target; use agent:ID, project:PATH or channel:desktop|phone");
    match text.split_once(':').ok_or_else(invalid)? {
        ("agent", id) => id.parse::<AgentId>().map(Target::Agent).map_err(|_| invalid()),
        ("project", path) if !path.is_empty() => Ok(Target::Project(path.to_string())),
        ("channel", name) => channel(name).map(Target::Channel),
        _ => Err(invalid()),
    }
}

fn clock(at: u16) -> String {
    format!("{:02}:{:02}", at / MINUTES_PER_HOUR, at % MINUTES_PER_HOUR)
}

pub(crate) fn describe(schedule: &Schedule) -> String {
    match schedule {
        Schedule::Daily { at } => format!("daily at {}", clock(*at)),
        Schedule::Weekdays { days, at } => {
            let names: Vec<&str> = days.iter().filter_map(|day| WEEKDAYS.get(usize::from(*day)).copied()).collect();
            format!("{} at {}", names.join(","), clock(*at))
        }
        Schedule::Every { hours } => format!("every {hours} h"),
    }
}

fn describe_target(target: &Target) -> String {
    match target {
        Target::Agent(id) => format!("agent {id}"),
        Target::Project(path) => format!("project {path}"),
        Target::Channel(Channel::Desktop) => "channel desktop".to_string(),
        Target::Channel(Channel::Phone) => "channel phone".to_string(),
    }
}

fn describe_until(until: Option<u64>) -> String {
    until.map(|at| format!(" until {at}")).unwrap_or_default()
}

#[derive(Args, Debug, Default, PartialEq, Eq)]
pub struct ScheduleArgs {
    #[arg(long, value_name = "HH:MM", value_parser = time_of_day, conflicts_with_all = ["weekdays", "every"], help = "Run every day at this time")]
    daily: Option<u16>,
    #[arg(
        long,
        value_delimiter = ',',
        value_parser = weekday,
        requires = "at",
        conflicts_with = "every",
        help = "Run on these days (sun,mon,tue,wed,thu,fri,sat), at --at"
    )]
    weekdays: Option<Vec<u8>>,
    #[arg(long, value_name = "HH:MM", value_parser = time_of_day, requires = "weekdays", help = "Time of day for --weekdays")]
    at: Option<u16>,
    #[arg(long, value_name = "HOURS", help = "Run every this many hours")]
    every: Option<u8>,
}

impl ScheduleArgs {
    fn schedule(&self) -> Option<Schedule> {
        match (self.daily, &self.weekdays, self.at, self.every) {
            (Some(at), ..) => Some(Schedule::Daily { at }),
            (None, Some(days), Some(at), _) => Some(Schedule::Weekdays { days: days.clone(), at }),
            (None, _, _, Some(hours)) => Some(Schedule::Every { hours }),
            _ => None,
        }
    }
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct RoutineAdd {
    name: String,
    #[arg(
        short = 'C',
        long = "cwd",
        alias = "folder",
        help = "Folder the agent runs in (defaults to the current one)"
    )]
    folder: Option<PathBuf>,
    #[arg(short, long, default_value = "claude", value_parser = agent_kind)]
    agent: AgentKind,
    #[arg(
        short,
        long = "instructions",
        alias = "instruction",
        default_value = "",
        help = "What the agent is told on every run"
    )]
    instruction: String,
    #[command(flatten)]
    schedule: ScheduleArgs,
    #[arg(long, default_value = "skip", value_parser = missed, help = "When a run was missed: run it on open or skip it")]
    missed: Missed,
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct RoutineEdit {
    id: u64,
    #[arg(long)]
    name: Option<String>,
    #[arg(short = 'C', long = "cwd", alias = "folder")]
    folder: Option<PathBuf>,
    #[arg(short, long, value_parser = agent_kind)]
    agent: Option<AgentKind>,
    #[arg(short, long = "instructions", alias = "instruction")]
    instruction: Option<String>,
    #[command(flatten)]
    schedule: ScheduleArgs,
    #[arg(long, value_parser = missed, help = "When a run was missed: run it on open or skip it")]
    missed: Option<Missed>,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum RoutineCommand {
    #[command(about = "List the routines")]
    List,
    #[command(about = "Show a routine with its history")]
    Show { id: u64 },
    #[command(about = "Create a routine")]
    Add(RoutineAdd),
    #[command(about = "Change a routine, keeping what is not given")]
    Edit(RoutineEdit),
    #[command(about = "Delete a routine")]
    Rm { id: u64 },
    #[command(about = "Turn a routine on")]
    Enable { id: u64 },
    #[command(about = "Turn a routine off")]
    Disable { id: u64 },
    #[command(about = "Run a routine right now")]
    Run { id: u64 },
}

impl RoutineCommand {
    pub(super) fn request(self, place: Place) -> io::Result<Request> {
        Ok(match self {
            RoutineCommand::List => Request::List(Listing::Routines),
            RoutineCommand::Show { id } => Request::Message(PhoneMsg::Routine { id }),
            RoutineCommand::Add(add) => {
                let schedule =
                    add.schedule.schedule().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, NO_SCHEDULE))?;
                Request::Message(PhoneMsg::SaveRoutine {
                    routine: routines::Draft {
                        name: add.name,
                        folder: place.folder(&add.folder)?,
                        agent: add.agent,
                        instruction: add.instruction,
                        schedule,
                        missed: add.missed,
                    },
                })
            }
            RoutineCommand::Edit(edit) => Request::Patch(Patch::Routine {
                id: edit.id,
                change: RoutineChange {
                    name: edit.name,
                    folder: edit.folder.map(|path| place.absolute(&path)).transpose()?,
                    agent: edit.agent,
                    instruction: edit.instruction,
                    schedule: edit.schedule.schedule(),
                    missed: edit.missed,
                },
            }),
            RoutineCommand::Rm { id } => Request::Message(PhoneMsg::DeleteRoutine { id }),
            RoutineCommand::Enable { id } => Request::Message(PhoneMsg::ToggleRoutine { id, enabled: true }),
            RoutineCommand::Disable { id } => Request::Message(PhoneMsg::ToggleRoutine { id, enabled: false }),
            RoutineCommand::Run { id } => Request::Message(PhoneMsg::RunRoutine { id }),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RoutineChange {
    name: Option<String>,
    folder: Option<String>,
    agent: Option<AgentKind>,
    instruction: Option<String>,
    schedule: Option<Schedule>,
    missed: Option<Missed>,
}

impl RoutineChange {
    pub(super) fn apply(self, routine: Routine) -> routines::Draft {
        routines::Draft {
            name: self.name.unwrap_or(routine.name),
            folder: self.folder.unwrap_or(routine.folder),
            agent: self.agent.unwrap_or(routine.agent),
            instruction: self.instruction.unwrap_or(routine.instruction),
            schedule: self.schedule.unwrap_or(routine.schedule),
            missed: self.missed.unwrap_or(routine.missed),
        }
    }
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct ProfileAdd {
    name: String,
    #[arg(short, long, default_value = "claude", value_parser = agent_kind)]
    agent: AgentKind,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(short, long, conflicts_with = "instructions_file", help = "Instructions the agent starts with")]
    instructions: Option<String>,
    #[arg(long, value_name = "PATH", help = "Read the instructions from a file")]
    instructions_file: Option<PathBuf>,
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct ProfileEdit {
    id: u64,
    #[arg(long)]
    name: Option<String>,
    #[arg(short, long, value_parser = agent_kind)]
    agent: Option<AgentKind>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(short, long, conflicts_with = "instructions_file")]
    instructions: Option<String>,
    #[arg(long, value_name = "PATH")]
    instructions_file: Option<PathBuf>,
}

pub(super) fn instructions(inline: Option<String>, file: Option<PathBuf>) -> io::Result<Option<String>> {
    match file {
        Some(path) => text_file(&path).map(Some),
        None => Ok(inline),
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum ProfileCommand {
    #[command(about = "List the profiles")]
    List,
    #[command(about = "Show a profile with its instructions")]
    Show { id: u64 },
    #[command(about = "Create a profile")]
    Add(ProfileAdd),
    #[command(about = "Change a profile, keeping what is not given")]
    Edit(ProfileEdit),
    #[command(about = "Delete a profile")]
    Rm { id: u64 },
}

impl ProfileCommand {
    pub(super) fn request(self) -> io::Result<Request> {
        Ok(match self {
            ProfileCommand::List => Request::List(Listing::Profiles),
            ProfileCommand::Show { id } => Request::Message(PhoneMsg::Profile { id }),
            ProfileCommand::Add(add) => Request::Message(PhoneMsg::SaveProfile {
                profile: profiles::Draft {
                    name: add.name,
                    agent: add.agent,
                    model: add.model,
                    effort: add.effort,
                    instructions: instructions(add.instructions, add.instructions_file)?.unwrap_or_default(),
                },
            }),
            ProfileCommand::Edit(edit) => Request::Patch(Patch::Profile {
                id: edit.id,
                change: ProfileChange {
                    name: edit.name,
                    agent: edit.agent,
                    model: edit.model,
                    effort: edit.effort,
                    instructions: instructions(edit.instructions, edit.instructions_file)?,
                },
            }),
            ProfileCommand::Rm { id } => Request::Message(PhoneMsg::DeleteProfile { id }),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProfileChange {
    name: Option<String>,
    agent: Option<AgentKind>,
    model: Option<String>,
    effort: Option<String>,
    instructions: Option<String>,
}

impl ProfileChange {
    fn apply(self, profile: Profile) -> profiles::Draft {
        profiles::Draft {
            name: self.name.unwrap_or(profile.name),
            agent: self.agent.unwrap_or(profile.agent),
            model: self.model.or(profile.model),
            effort: self.effort.or(profile.effort),
            instructions: self.instructions.unwrap_or(profile.instructions),
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum ViewCommand {
    #[command(about = "List the saved views")]
    List,
    #[command(about = "Save a view: a filter and a sort of the agent list")]
    Add {
        name: String,
        #[arg(long, default_value = "")]
        filter: String,
        #[arg(long, default_value = views::SORTS[0], help = "manual, waiting, activity, lines, name or usage")]
        sort: String,
    },
    #[command(about = "Change the filter or the sort of a view")]
    Edit {
        id: u64,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long)]
        sort: Option<String>,
    },
    #[command(about = "Rename a view")]
    Rename { id: u64, name: String },
    #[command(about = "Move a view up (negative) or down in the list")]
    Move {
        id: u64,
        #[arg(allow_negative_numbers = true)]
        by: i32,
    },
    #[command(about = "Delete a view")]
    Rm { id: u64 },
}

impl ViewCommand {
    pub(super) fn request(self) -> Request {
        match self {
            ViewCommand::List => Request::List(Listing::Views),
            ViewCommand::Add { name, filter, sort } => Request::Message(PhoneMsg::SaveView { name, filter, sort }),
            ViewCommand::Edit { id, filter, sort } => Request::Patch(Patch::View { id, filter, sort }),
            ViewCommand::Rename { id, name } => Request::Message(PhoneMsg::RenameView { id, name }),
            ViewCommand::Move { id, by } => Request::Message(PhoneMsg::MoveView { id, by }),
            ViewCommand::Rm { id } => Request::Message(PhoneMsg::DeleteView { id }),
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum MuteCommand {
    #[command(about = "List the muted agents, projects and channels")]
    List,
    #[command(about = "Silence alerts from an agent, a project or a channel")]
    Add {
        #[arg(value_parser = target, help = "agent:ID, project:PATH or channel:desktop|phone")]
        target: Target,
        #[arg(long = "for", value_name = "TIME", value_parser = span_ms, help = "How long, for example 30m, 2h or 1d (default: until unmuted)")]
        span: Option<u64>,
    },
    #[command(about = "Let a muted agent, project or channel alert again")]
    Rm {
        #[arg(value_parser = target, help = "agent:ID, project:PATH or channel:desktop|phone")]
        target: Target,
    },
}

impl MuteCommand {
    pub(super) fn request(self) -> Request {
        match self {
            MuteCommand::List => Request::List(Listing::Mutes),
            MuteCommand::Add { target, span } => Request::Message(PhoneMsg::Mute { target, until: until(span) }),
            MuteCommand::Rm { target } => Request::Message(PhoneMsg::Unmute { target }),
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum FocusCommand {
    #[command(about = "Show what the focus is on")]
    Show,
    #[command(about = "Alert only for the agents a filter or a saved view matches")]
    Set {
        #[arg(
            long,
            conflicts_with = "view",
            required_unless_present = "view",
            help = "A filter, as typed in the search box"
        )]
        filter: Option<String>,
        #[arg(long, help = "Id of a saved view")]
        view: Option<u64>,
        #[arg(long = "for", value_name = "TIME", value_parser = span_ms, help = "How long, for example 30m, 2h or 1d (default: until cleared)")]
        span: Option<u64>,
    },
    #[command(about = "Turn the focus off")]
    Clear,
}

impl FocusCommand {
    pub(super) fn request(self) -> Request {
        match self {
            FocusCommand::Show => Request::List(Listing::Focus),
            FocusCommand::Set { filter, view, span } => {
                let on = view.map(FocusOn::View).unwrap_or_else(|| FocusOn::Filter(filter.unwrap_or_default()));
                Request::Message(PhoneMsg::SetFocus { on, until: until(span) })
            }
            FocusCommand::Clear => Request::Message(PhoneMsg::ClearFocus),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Listing {
    Routines,
    Profiles,
    Views,
    Mutes,
    Focus,
}

impl Listing {
    pub fn show(&self, overview: &Overview, json: bool) -> io::Result<()> {
        if json {
            return match self {
                Listing::Routines => print_json(&overview.routines),
                Listing::Profiles => print_json(&overview.profiles),
                Listing::Views => print_json(&overview.views),
                Listing::Mutes => print_json(&overview.mutes),
                Listing::Focus => print_json(&overview.focus),
            };
        }
        match self {
            Listing::Routines => overview.routines.iter().for_each(|routine| {
                println!(
                    "#{} {} ({}, {}): {}",
                    routine.id,
                    routine.name,
                    routine.agent.label(),
                    if routine.enabled { "on" } else { "off" },
                    if routine.manual_only { "manual".to_string() } else { describe(&routine.schedule) }
                )
            }),
            Listing::Profiles => overview
                .profiles
                .iter()
                .for_each(|profile| println!("#{} {} ({})", profile.id, profile.name, profile.agent.label())),
            Listing::Views => overview.views.iter().for_each(print_view),
            Listing::Mutes => overview.mutes.iter().for_each(print_mute),
            Listing::Focus => match &overview.focus {
                Some(focus) => println!(
                    "focus on {}{}",
                    match &focus.on {
                        FocusOn::Filter(text) => format!("filter \"{text}\""),
                        FocusOn::View(id) => format!("view #{id}"),
                    },
                    describe_until(focus.until)
                ),
                None => println!("{NO_FOCUS}"),
            },
        }
        Ok(())
    }
}

fn print_view(view: &SavedView) {
    println!("#{} {}: filter \"{}\", sort {}", view.id, view.name, view.filter, view.sort);
}

fn print_mute(rule: &Rule) {
    println!("{}{}", describe_target(&rule.target), describe_until(rule.until));
}

#[derive(Debug, PartialEq, Eq)]
pub enum Patch {
    Bot { id: u64, change: BotChange },
    BotAvatar { id: u64, change: AvatarChange },
    Routine { id: u64, change: RoutineChange },
    Profile { id: u64, change: ProfileChange },
    View { id: u64, filter: Option<String>, sort: Option<String> },
}

impl Patch {
    pub fn resolve(self, hub: &Hub) -> PhoneMsg {
        self.resolve_with(
            |id| hub.bot_view(id),
            |id| hub.routine(id),
            |id| hub.profile(id),
            |id| hub.views().views().iter().find(|view| view.id == id).cloned(),
        )
    }

    pub fn resolve_with(
        self,
        bot: impl FnOnce(u64) -> Option<BotView>,
        routine: impl FnOnce(u64) -> Option<Routine>,
        profile: impl FnOnce(u64) -> Option<Profile>,
        view: impl FnOnce(u64) -> Option<SavedView>,
    ) -> PhoneMsg {
        match self {
            Patch::Bot { id, change } => match bot(id) {
                Some(bot) => PhoneMsg::UpdateBot { id, bot: change.apply(bot) },
                None => PhoneMsg::Bot { id },
            },
            Patch::BotAvatar { id, change } => match bot(id) {
                Some(bot) => change.apply(id, bot),
                None => PhoneMsg::Bot { id },
            },
            Patch::Routine { id, change } => match routine(id) {
                Some(routine) => PhoneMsg::UpdateRoutine { id, routine: change.apply(routine) },
                None => PhoneMsg::Routine { id },
            },
            Patch::Profile { id, change } => match profile(id) {
                Some(profile) => PhoneMsg::UpdateProfile { id, profile: change.apply(profile) },
                None => PhoneMsg::Profile { id },
            },
            Patch::View { id, filter, sort } => {
                let current = view(id).unwrap_or_default();
                PhoneMsg::UpdateView {
                    id,
                    filter: filter.unwrap_or(current.filter),
                    sort: sort.unwrap_or(current.sort),
                }
            }
        }
    }
}
