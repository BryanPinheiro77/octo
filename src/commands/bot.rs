use std::io;
use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::draft::{Drafting, Save};
use super::manage::{instructions, missed, time_of_day, weekday};
use super::{Place, Request, agent_kind};
use crate::botcheck::Check;
use crate::bots::{self, Autonomy, AvatarStyle, Triggers};
use crate::model::AgentKind;
use crate::pwa::protocol::{BotView, PhoneMsg, WebhookAction};
use crate::routines::{Missed, Schedule};
use crate::templates;

const MICROS_PER_USD: u64 = 1_000_000;
const MICRO_DIGITS: usize = 6;

fn on_off(text: &str) -> Result<bool, String> {
    match text {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("use on or off".to_string()),
    }
}

fn autonomy(text: &str) -> Result<Autonomy, String> {
    match text {
        "folder" => Ok(Autonomy::FolderOnly),
        "ask" => Ok(Autonomy::AskBefore),
        "full" => Ok(Autonomy::FullAccess),
        _ => Err("use folder, ask or full".to_string()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookStep {
    Show,
    Change(WebhookAction),
}

fn webhook_step(text: &str) -> Result<WebhookStep, String> {
    match text {
        "on" => Ok(WebhookStep::Change(WebhookAction::On)),
        "off" => Ok(WebhookStep::Change(WebhookAction::Off)),
        "rotate" => Ok(WebhookStep::Change(WebhookAction::Rotate)),
        "show" => Ok(WebhookStep::Show),
        _ => Err("use on, off, rotate or show".to_string()),
    }
}

fn avatar_style(text: &str) -> Result<AvatarStyle, String> {
    match text {
        "flat" => Ok(AvatarStyle::Flat),
        "plush" => Ok(AvatarStyle::Plush),
        _ => Err("use flat or plush".to_string()),
    }
}

fn usd_micros(text: &str) -> Result<u64, String> {
    let invalid = || format!("{text} is not an amount; use dollars, for example 5 or 2.50");
    let amount = text.trim().trim_start_matches('$');
    let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty()) || !digits(whole) || !digits(fraction) || fraction.len() > MICRO_DIGITS
    {
        return Err(invalid());
    }
    let whole = if whole.is_empty() { 0 } else { whole.parse::<u64>().map_err(|_| invalid())? };
    let fraction = if fraction.is_empty() {
        0
    } else {
        format!("{fraction:0<MICRO_DIGITS$}").parse::<u64>().map_err(|_| invalid())?
    };
    whole.checked_mul(MICROS_PER_USD).and_then(|micros| micros.checked_add(fraction)).ok_or_else(invalid)
}

#[derive(Args, Debug, Default, PartialEq, Eq)]
pub struct BotSchedules {
    #[arg(long, value_name = "HH:MM", value_parser = time_of_day, help = "Run every day at this time (repeat for more)")]
    daily: Vec<u16>,
    #[arg(
        long,
        value_delimiter = ',',
        value_parser = weekday,
        requires = "at",
        help = "Run on these days (sun,mon,tue,wed,thu,fri,sat), at --at"
    )]
    weekdays: Option<Vec<u8>>,
    #[arg(long, value_name = "HH:MM", value_parser = time_of_day, requires = "weekdays", help = "Time of day for --weekdays")]
    at: Option<u16>,
    #[arg(long, value_name = "HOURS", help = "Run every this many hours (repeat for more)")]
    every: Vec<u8>,
}

impl BotSchedules {
    fn schedules(&self) -> Vec<Schedule> {
        let daily = self.daily.iter().map(|at| Schedule::Daily { at: *at });
        let weekdays =
            self.weekdays.iter().zip(self.at).map(|(days, at)| Schedule::Weekdays { days: days.clone(), at });
        let every = self.every.iter().map(|hours| Schedule::Every { hours: *hours });
        daily.chain(weekdays).chain(every).collect()
    }
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct BotAdd {
    #[arg(required_unless_present = "template", conflicts_with = "template")]
    name: Option<String>,
    #[arg(
        long,
        value_name = "ID",
        conflicts_with_all = ["instruction", "instructions_file", "connector", "daily", "weekdays", "every", "cap", "model", "effort"],
        help = "Start from a template (see bot templates): shows the bot to review, off until you turn it on"
    )]
    template: Option<String>,
    #[arg(long, help = "Create the bot from the template without asking, off until you turn it on")]
    yes: bool,
    #[arg(short = 'C', long = "cwd", alias = "folder", help = "Folder the bot runs in (defaults to the current one)")]
    folder: Option<PathBuf>,
    #[arg(short, long, alias = "agent", default_value = "claude", value_parser = agent_kind)]
    kind: AgentKind,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(
        short,
        long = "instructions",
        alias = "instruction",
        conflicts_with = "instructions_file",
        help = "What the bot is told on every run"
    )]
    instruction: Option<String>,
    #[arg(long, value_name = "PATH", help = "Read the instructions from a file")]
    instructions_file: Option<PathBuf>,
    #[arg(long, default_value = "on", value_parser = on_off, action = clap::ArgAction::Set, help = "Keep notes between runs: on or off")]
    memory: bool,
    #[arg(long, default_value = "folder", value_parser = autonomy, help = "folder (edits only in its folder, may ask before running commands), ask (ask before acting) or full")]
    autonomy: Autonomy,
    #[command(flatten)]
    schedules: BotSchedules,
    #[arg(long, default_value = "on", value_parser = on_off, action = clap::ArgAction::Set, help = "Let it be run by hand: on or off")]
    manual: bool,
    #[arg(long, value_name = "USD", value_parser = usd_micros, help = "Daily spending cap in dollars, for example 2.50")]
    cap: Option<u64>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Connectors the bot can use, by id (see connector list); repeat or separate with commas"
    )]
    connector: Vec<String>,
    #[arg(long, default_value = "skip", value_parser = missed, help = "When a run was missed: run it on open or skip it")]
    missed: Missed,
    #[command(flatten)]
    check: BotCheck,
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct BotDraft {
    #[arg(required = true, help = "What the bot should do, in a sentence")]
    sentence: Vec<String>,
    #[arg(short = 'C', long = "cwd", alias = "folder", help = "Folder the bot runs in (defaults to the current one)")]
    folder: Option<PathBuf>,
    #[arg(short, long, alias = "agent", default_value = "claude", value_parser = agent_kind)]
    kind: AgentKind,
    #[arg(long, help = "Create the proposed bot, off until you turn it on")]
    save: bool,
}

#[derive(Args, Debug, Default, PartialEq, Eq)]
pub struct BotCheck {
    #[arg(
        long = "check",
        value_name = "COMMAND",
        help = "A command run before each run: exit 0 runs the bot, exit 1 with no error output means nothing new and skips the run, anything else fails it"
    )]
    command: Option<String>,
    #[arg(
        long = "check-timeout",
        value_name = "SECONDS",
        requires = "command",
        help = "How long the check can take, up to 600 (default 60)"
    )]
    timeout: Option<u64>,
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct BotEdit {
    id: u64,
    #[arg(long)]
    name: Option<String>,
    #[arg(short = 'C', long = "cwd", alias = "folder")]
    folder: Option<PathBuf>,
    #[arg(short, long, alias = "agent", value_parser = agent_kind)]
    kind: Option<AgentKind>,
    #[arg(long, help = "A model id, or an empty text for the default")]
    model: Option<String>,
    #[arg(long, help = "An effort level, or an empty text for the default")]
    effort: Option<String>,
    #[arg(short, long = "instructions", alias = "instruction", conflicts_with = "instructions_file")]
    instruction: Option<String>,
    #[arg(long, value_name = "PATH")]
    instructions_file: Option<PathBuf>,
    #[arg(long, value_parser = on_off)]
    memory: Option<bool>,
    #[arg(long, value_parser = autonomy)]
    autonomy: Option<Autonomy>,
    #[command(flatten)]
    schedules: BotSchedules,
    #[arg(long, conflicts_with_all = ["daily", "weekdays", "every"], help = "Remove every schedule")]
    no_schedules: bool,
    #[arg(long, value_parser = on_off)]
    manual: Option<bool>,
    #[arg(long, value_name = "USD", value_parser = usd_micros, conflicts_with = "no_cap")]
    cap: Option<u64>,
    #[arg(long, help = "Remove the daily spending cap")]
    no_cap: bool,
    #[arg(
        long,
        value_delimiter = ',',
        conflicts_with = "no_connectors",
        help = "Connectors the bot can use, by id (see connector list)"
    )]
    connector: Vec<String>,
    #[arg(long, help = "Take every connector away from the bot")]
    no_connectors: bool,
    #[arg(long, value_parser = missed)]
    missed: Option<Missed>,
    #[arg(
        long = "check",
        value_name = "COMMAND",
        conflicts_with = "no_check",
        help = "Set the check run before each run"
    )]
    check: Option<String>,
    #[arg(
        long = "check-timeout",
        value_name = "SECONDS",
        conflicts_with = "no_check",
        help = "How long the check can take, up to 600"
    )]
    check_timeout: Option<u64>,
    #[arg(long, help = "Remove the check")]
    no_check: bool,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum BotCommand {
    #[command(about = "List the bots")]
    List,
    #[command(about = "Show a bot with its history")]
    Show { id: u64 },
    #[command(about = "List the bot templates")]
    Templates,
    #[command(about = "Create a bot, or start from a template with --template")]
    Add(Box<BotAdd>),
    #[command(about = "Propose a bot from one sentence, to review before it is created")]
    Draft(Box<BotDraft>),
    #[command(about = "Change a bot, keeping what is not given")]
    Edit(Box<BotEdit>),
    #[command(about = "Delete a bot and its memory")]
    Rm { id: u64 },
    #[command(about = "Run a bot right now")]
    Run {
        id: u64,
        #[arg(long, help = "Run even when the check finds nothing new, without running the check")]
        skip_check: bool,
    },
    #[command(about = "Stop a bot from running on its schedules")]
    Pause { id: u64 },
    #[command(about = "Let a bot run again, also when it was paused for the day by its cap")]
    Resume { id: u64 },
    #[command(about = "Approve what a bot waits to do (a bot that asks before acting)")]
    Approve { id: u64 },
    #[command(about = "Refuse what a bot waits to do")]
    Deny { id: u64 },
    #[command(about = "Talk to a bot: send a message and print its reply, or read or clear the conversation")]
    Chat {
        id: u64,
        #[arg(
            required_unless_present_any = ["history", "clear"],
            conflicts_with_all = ["history", "clear"],
            trailing_var_arg = true
        )]
        text: Vec<String>,
        #[arg(long, conflicts_with = "clear", help = "Show the conversation instead of sending a message")]
        history: bool,
        #[arg(long, requires = "history", value_name = "COUNT", help = "How many of the latest messages to show")]
        limit: Option<usize>,
        #[arg(long, help = "Forget the conversation and start a new one")]
        clear: bool,
    },
    #[command(
        about = "Let outside services start a bot with a webhook: on or rotate print the token once, show prints the address",
        long_about = "Let outside services start a bot with a webhook: on or rotate print the token once, show prints \
                      the address.\n\nWith Authorization: Bearer <token> the token travels through the relay inside TLS. \
                      With the GitHub secret the body is signed with HMAC and the token is never sent."
    )]
    Webhook {
        id: u64,
        #[arg(value_parser = webhook_step, value_name = "on|off|rotate|show")]
        step: WebhookStep,
    },
    #[command(about = "Change the mascot of a bot, keeping what is not given")]
    Avatar {
        id: u64,
        #[arg(long, help = "What the mascot is drawn from")]
        seed: Option<String>,
        #[arg(long, conflicts_with = "no_color", help = "A hex color like #3b93f0")]
        color: Option<String>,
        #[arg(long, help = "Go back to the color of the mascot's seed")]
        no_color: bool,
        #[arg(long, value_parser = avatar_style, help = "flat or plush")]
        style: Option<AvatarStyle>,
    },
}

impl BotCommand {
    pub(super) fn request(self, place: Place) -> io::Result<Request> {
        Ok(match self {
            BotCommand::List => Request::Message(PhoneMsg::Bots),
            BotCommand::Show { id } => Request::Message(PhoneMsg::Bot { id }),
            BotCommand::Add(add) if add.yes && add.template.is_none() => {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "--yes goes with --template"));
            }
            BotCommand::Templates => Request::Message(PhoneMsg::BotTemplates),
            BotCommand::Draft(draft) => Request::Draft(Drafting {
                ask: PhoneMsg::DraftFromSentence {
                    sentence: draft.sentence.join(" "),
                    folder: place.folder(&draft.folder)?,
                    agent: draft.kind,
                },
                save: if draft.save { Save::Always } else { Save::Never },
                avatar: None,
            }),
            BotCommand::Add(add) if add.template.is_some() => {
                let id = add.template.unwrap_or_default();
                let avatar = templates::find(&id).ok().map(|template| (template.avatar_seed, template.avatar_color));
                let save = if add.yes { Save::Always } else { Save::Ask };
                Request::Draft(Drafting {
                    ask: PhoneMsg::DraftFromTemplate {
                        template: id,
                        folder: place.folder(&add.folder)?,
                        agent: add.kind,
                    },
                    save,
                    avatar,
                })
            }
            BotCommand::Add(add) => Request::Message(PhoneMsg::SaveBot {
                bot: bots::Draft {
                    name: add.name.unwrap_or_default(),
                    instructions: instructions(add.instruction, add.instructions_file)?.unwrap_or_default(),
                    agent: add.kind,
                    model: add.model,
                    effort: add.effort,
                    folder: place.folder(&add.folder)?,
                    memory: add.memory,
                    autonomy: add.autonomy,
                    triggers: Triggers { manual: add.manual, schedules: add.schedules.schedules() },
                    connectors: add.connector,
                    daily_cap: add.cap,
                    missed: add.missed,
                    check: add.check.command.map(|command| Check::new(&command, add.check.timeout)),
                },
                off: false,
            }),
            BotCommand::Edit(edit) => {
                let schedules = edit.schedules.schedules();
                Request::Patch(super::Patch::Bot {
                    id: edit.id,
                    change: BotChange {
                        name: edit.name,
                        folder: edit.folder.map(|path| place.absolute(&path)).transpose()?,
                        kind: edit.kind,
                        model: edit.model,
                        effort: edit.effort,
                        instructions: instructions(edit.instruction, edit.instructions_file)?,
                        memory: edit.memory,
                        autonomy: edit.autonomy,
                        schedules: (edit.no_schedules || !schedules.is_empty()).then_some(schedules),
                        manual: edit.manual,
                        cap: if edit.no_cap { Some(None) } else { edit.cap.map(Some) },
                        connectors: (edit.no_connectors || !edit.connector.is_empty()).then_some(edit.connector),
                        missed: edit.missed,
                        check: if edit.no_check { Some(None) } else { edit.check.map(Some) },
                        check_timeout: edit.check_timeout,
                    },
                })
            }
            BotCommand::Rm { id } => Request::Message(PhoneMsg::DeleteBot { id }),
            BotCommand::Run { id, skip_check } => Request::Message(PhoneMsg::RunBot { id, skip_check }),
            BotCommand::Pause { id } => Request::Message(PhoneMsg::PauseBot { id }),
            BotCommand::Resume { id } => Request::Message(PhoneMsg::ResumeBot { id }),
            BotCommand::Approve { id } => Request::Message(PhoneMsg::ApproveBot { id }),
            BotCommand::Deny { id } => Request::Message(PhoneMsg::DenyBot { id }),
            BotCommand::Webhook { id, step } => Request::Message(match step {
                WebhookStep::Change(action) => PhoneMsg::SetBotWebhook { id, action },
                WebhookStep::Show => PhoneMsg::Bot { id },
            }),
            BotCommand::Chat { id, text, history, limit, clear } => Request::Message(match (clear, history) {
                (true, _) => PhoneMsg::BotChatClear { id },
                (_, true) => PhoneMsg::BotChat { id, limit },
                _ => PhoneMsg::BotSay { id, text: text.join(" ") },
            }),
            BotCommand::Avatar { id, seed, color, no_color, style } => Request::Patch(super::Patch::BotAvatar {
                id,
                change: AvatarChange { seed, color: if no_color { Some(None) } else { color.map(Some) }, style },
            }),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct AvatarChange {
    seed: Option<String>,
    color: Option<Option<String>>,
    style: Option<AvatarStyle>,
}

impl AvatarChange {
    pub(super) fn apply(self, id: u64, bot: BotView) -> PhoneMsg {
        PhoneMsg::SetBotAvatar {
            id,
            seed: self.seed,
            color: self.color.unwrap_or(bot.avatar_color),
            style: self.style.unwrap_or(bot.avatar_style),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct BotChange {
    name: Option<String>,
    folder: Option<String>,
    kind: Option<AgentKind>,
    model: Option<String>,
    effort: Option<String>,
    instructions: Option<String>,
    memory: Option<bool>,
    autonomy: Option<Autonomy>,
    schedules: Option<Vec<Schedule>>,
    manual: Option<bool>,
    cap: Option<Option<u64>>,
    connectors: Option<Vec<String>>,
    missed: Option<Missed>,
    check: Option<Option<String>>,
    check_timeout: Option<u64>,
}

impl BotChange {
    pub(super) fn apply(self, bot: BotView) -> bots::Draft {
        bots::Draft {
            name: self.name.unwrap_or(bot.name),
            instructions: self.instructions.unwrap_or(bot.instructions),
            agent: self.kind.unwrap_or(bot.agent),
            model: self.model.or(bot.model),
            effort: self.effort.or(bot.effort),
            folder: self.folder.unwrap_or(bot.folder),
            memory: self.memory.unwrap_or(bot.memory),
            autonomy: self.autonomy.unwrap_or(bot.autonomy),
            triggers: Triggers {
                manual: self.manual.unwrap_or(bot.triggers.manual),
                schedules: self.schedules.unwrap_or(bot.triggers.schedules),
            },
            connectors: self.connectors.unwrap_or(bot.connectors),
            daily_cap: self.cap.unwrap_or(bot.daily_cap),
            missed: self.missed.unwrap_or(bot.missed),
            check: match (self.check, self.check_timeout, bot.check) {
                (Some(command), timeout, current) => {
                    command.map(|command| Check::new(&command, timeout.or(current.map(|current| current.timeout_secs))))
                }
                (None, Some(timeout), Some(current)) => Some(Check { timeout_secs: timeout, ..current }),
                (None, _, current) => current,
            },
        }
    }
}
