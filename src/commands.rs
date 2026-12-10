use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};

use crate::call::{self, CALL_TIMEOUT};
use crate::cli::print_json;
use crate::model::{AgentId, AgentKind, DEFAULT_SESSION};
use crate::on_device::Device;
use crate::paths::{Home, expand_tilde};
use crate::pwa::hub::Hub;
use crate::pwa::protocol::{BridgeMsg, Overview, PhoneMsg, StartRequest, Tone};
use crate::search::Want;
use crate::spend::MAX_PERIOD_DAYS;

mod bot;
mod channel;
mod connector;
mod device;
mod draft;
mod group;
mod local;
pub(crate) mod manage;
mod orchestrate;
#[cfg(test)]
mod parity;

use bot::BotCommand;
use channel::ChannelCommand;
use connector::ConnectorCommand;
use device::DeviceCommand;
use draft::Drafting;
use group::GroupCommand;
use local::{AgentsCommand, DefenderCommand, Local, SettingsCommand};
use manage::{FocusCommand, Listing, MuteCommand, Patch, ProfileCommand, RoutineCommand, ViewCommand};
use orchestrate::OrchestratorCommand;

const DEFAULT_PEEK_ROWS: u16 = 8;
const NO_REPLY_ID: u64 = 0;
const NO_SEQUENCE: u64 = 0;
const STARTED_WAIT: Duration = Duration::from_secs(5);
const STARTED_POLL: Duration = Duration::from_millis(100);

fn agent_kind(text: &str) -> Result<AgentKind, String> {
    AgentKind::parse(text).ok_or_else(|| format!("kind must be one of {}", AgentKind::names()))
}

fn want(text: &str) -> Result<Want, String> {
    match text {
        "hits" => Ok(Want::Hits),
        "agents" => Ok(Want::Agents),
        _ => Err("use hits or agents".to_string()),
    }
}

fn absolute(path: &Path) -> io::Result<String> {
    let expanded = expand_tilde(&path.to_string_lossy());
    let full = if expanded.is_absolute() { expanded } else { std::env::current_dir()?.join(expanded) };
    Ok(full.components().collect::<PathBuf>().to_string_lossy().into_owned())
}

fn text_file(path: &Path) -> io::Result<String> {
    let full = absolute(path)?;
    std::fs::read_to_string(&full).map_err(|err| io::Error::new(err.kind(), format!("cannot read {full}: {err}")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Here,
    Device,
}

impl Place {
    fn absolute(self, path: &Path) -> io::Result<String> {
        match self {
            Place::Here => absolute(path),
            Place::Device => on_device_path(&path.to_string_lossy()),
        }
    }

    fn folder(self, path: &Option<PathBuf>) -> io::Result<String> {
        match (self, path) {
            (Place::Here, path) => absolute(path.as_deref().unwrap_or(Path::new("."))),
            (Place::Device, None) => Ok(String::new()),
            (Place::Device, Some(path)) => on_device_path(&path.to_string_lossy()),
        }
    }
}

fn on_device_path(text: &str) -> io::Result<String> {
    let full = text.starts_with(['/', '\\', '~']) || text.chars().nth(1) == Some(':');
    if !full {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{text} is not a full path; on a device give the folder as /path, ~/path or C:\\path"),
        ));
    }
    Ok(text.to_string())
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct StartArgs {
    #[arg(
        short,
        long,
        default_value = "claude",
        value_parser = agent_kind,
        help = "claude, codex, kilo, opencode, agy, grok, qwen, kimi, pi, cursor, kiro or terminal"
    )]
    kind: AgentKind,
    #[arg(short, long, default_value = DEFAULT_SESSION)]
    session: String,
    #[arg(short = 'C', long, help = "Working directory (defaults to the current one)")]
    cwd: Option<PathBuf>,
    #[arg(short, long, help = "Run the agent in its own git worktree and branch")]
    worktree: bool,
    #[arg(long, help = "Skip the agent's permission prompts")]
    bypass: bool,
    #[arg(long, help = "Turn the agent's remote control on")]
    remote_control: bool,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(short, long = "attach", help = "A file to attach to the task (repeat for more)")]
    attachments: Vec<PathBuf>,
    #[arg(long, help = "Id of the profile to start from")]
    profile: Option<u64>,
    #[arg(trailing_var_arg = true, help = "Task for the agent (or command for terminals)")]
    task: Vec<String>,
}

impl StartArgs {
    fn request(&self, place: Place) -> io::Result<StartRequest> {
        if place == Place::Device && !self.attachments.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "files cannot be attached to a task on a device yet",
            ));
        }
        Ok(StartRequest {
            kind: self.kind,
            session: self.session.clone(),
            cwd: place.folder(&self.cwd)?,
            task: self.task.join(" "),
            worktree: self.worktree,
            bypass: self.bypass,
            remote_control: self.remote_control,
            model: self.model.clone(),
            effort: self.effort.clone(),
            attachments: self.attachments.iter().map(|file| absolute(file)).collect::<io::Result<_>>()?,
            profile: self.profile,
        })
    }
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct RaceArgs {
    #[arg(short, long, default_value = DEFAULT_SESSION)]
    session: String,
    #[arg(short = 'C', long, help = "Working directory (defaults to the current one)")]
    cwd: Option<PathBuf>,
    #[arg(long, help = "Skip the agents' permission prompts")]
    bypass: bool,
    #[arg(long, help = "Turn the agents' remote control on")]
    remote_control: bool,
    #[arg(
        required = true,
        trailing_var_arg = true,
        help = "The racers (agent,agent or @profile…) followed by the task"
    )]
    line: Vec<String>,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum AgentCommand {
    #[command(about = "Stop a running agent")]
    Stop { id: AgentId },
    #[command(about = "Move an agent to the trash (erase deletes it for good)")]
    Remove { id: AgentId },
    #[command(about = "Relaunch an agent in its folder, resuming its conversation")]
    Restart { id: AgentId },
    #[command(about = "Continue an agent's work in a new agent, optionally of another kind")]
    Continue {
        id: AgentId,
        #[arg(short, long, value_parser = agent_kind)]
        kind: Option<AgentKind>,
    },
    #[command(about = "Rename an agent")]
    Rename { id: AgentId, name: String },
    #[command(about = "Move an agent to another session")]
    Move { id: AgentId, session: String },
    #[command(about = "Mark an agent's last turn as seen")]
    Seen { id: AgentId },
    #[command(about = "Erase a stopped agent and its recorded output for good")]
    Erase { id: AgentId },
    #[command(about = "Show the changes an agent made in its worktree")]
    Diff { id: AgentId },
    #[command(about = "Merge an agent's worktree branch back")]
    Merge { id: AgentId },
    #[command(about = "Send diff review notes as one task to an agent")]
    Review {
        id: AgentId,
        #[arg(long = "note", value_parser = validate_note)]
        notes: Vec<String>,
        #[arg(long)]
        summary: Option<String>,
    },
    #[command(about = "Show the last test run of an agent")]
    Tests { id: AgentId },
    #[command(about = "Show an agent's details: changes, commits, overlaps, subagents")]
    Details { id: AgentId },
    #[command(about = "Show an agent's conversation")]
    Chat {
        id: AgentId,
        #[arg(long, help = "Conversation id the previous page came from")]
        session: Option<String>,
        #[arg(long, default_value_t = 0, help = "Items already read")]
        from: u64,
    },
    #[command(about = "Show the last lines of several agents' screens")]
    Peek {
        #[arg(required = true)]
        ids: Vec<AgentId>,
        #[arg(short, long, default_value_t = DEFAULT_PEEK_ROWS)]
        rows: u16,
    },
    #[command(about = "Compare the agents of a race")]
    Compare { id: AgentId },
    #[command(about = "Pick the winner of a race and discard the others")]
    Pick { id: AgentId },
    #[command(about = "Open a pull request from an agent's worktree")]
    OpenPr {
        id: AgentId,
        #[arg(long, help = "Commit message for pending changes")]
        commit: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long = "file", help = "A pending file to commit (repeat for more)")]
        files: Option<Vec<String>>,
    },
    #[command(about = "Record that a pull request alert was shown")]
    PrAlerted { id: AgentId, signature: String },
    #[command(about = "Have another agent review an agent's work")]
    CrossReview {
        id: AgentId,
        #[arg(long, default_value = "", help = "Kind of the reviewer (default: the best available)")]
        reviewer: String,
    },
}

fn parse_note(value: &str) -> Result<crate::pwa::protocol::DiffNote, String> {
    let invalid = || "expected path:line=text (use path:-line=text for a removed line)".to_string();
    // The delimiter is the first '=' following a valid path:line location.
    // Earlier '=' characters can be part of the filename; later ones are text.
    let (path, number, text) = value
        .match_indices('=')
        .find_map(|(at, _)| {
            let (path, number) = value[..at].rsplit_once(':')?;
            let digits = number.strip_prefix('-').unwrap_or(number);
            (!digits.is_empty() && digits.bytes().all(|ch| ch.is_ascii_digit())).then_some((
                path,
                number,
                &value[at + 1..],
            ))
        })
        .ok_or_else(invalid)?;
    let old = number.starts_with('-');
    let digits = number.strip_prefix('-').unwrap_or(number);
    if path.trim().is_empty() || text.trim().is_empty() || !digits.bytes().all(|ch| ch.is_ascii_digit()) {
        return Err(invalid());
    }
    let line = digits.parse::<u32>().ok().filter(|line| *line > 0).ok_or_else(invalid)?;
    Ok(crate::pwa::protocol::DiffNote { path: path.into(), line, old, quote: String::new(), text: text.into() })
}

fn validate_note(value: &str) -> Result<String, String> {
    parse_note(value).map(|_| value.to_string())
}

impl AgentCommand {
    fn message(self) -> PhoneMsg {
        match self {
            AgentCommand::Stop { id } => PhoneMsg::Stop { agent: id },
            AgentCommand::Remove { id } => PhoneMsg::Remove { agent: id },
            AgentCommand::Restart { id } => PhoneMsg::Restart { agent: id },
            AgentCommand::Continue { id, kind } => PhoneMsg::Continue { agent: id, kind },
            AgentCommand::Rename { id, name } => PhoneMsg::Rename { agent: id, name },
            AgentCommand::Move { id, session } => PhoneMsg::MoveAgent { agent: id, session },
            AgentCommand::Seen { id } => PhoneMsg::Seen { agent: id },
            AgentCommand::Erase { id } => PhoneMsg::Erase { agent: id },
            AgentCommand::Diff { id } => PhoneMsg::Diff { agent: id },
            AgentCommand::Merge { id } => PhoneMsg::Merge { agent: id },
            AgentCommand::Review { id, notes, summary } => PhoneMsg::ReviewNotes {
                agent: id,
                notes: notes.iter().map(|note| parse_note(note).expect("clap validated the note")).collect(),
                summary: summary.unwrap_or_default(),
            },
            AgentCommand::Tests { id } => PhoneMsg::Tests { agent: id },
            AgentCommand::Details { id } => PhoneMsg::Details { agent: id },
            AgentCommand::Chat { id, session, from } => PhoneMsg::Chat { agent: id, session, from },
            AgentCommand::Peek { ids, rows } => PhoneMsg::Peek { agents: ids, rows },
            AgentCommand::Compare { id } => PhoneMsg::Compare { agent: id },
            AgentCommand::Pick { id } => PhoneMsg::Pick { agent: id },
            AgentCommand::OpenPr { id, commit, title, body, files } => {
                PhoneMsg::OpenPr { agent: id, commit, title, body, files }
            }
            AgentCommand::PrAlerted { id, signature } => PhoneMsg::PrAlerted { agent: id, signature },
            AgentCommand::CrossReview { id, reviewer } => PhoneMsg::CrossReview { agent: id, reviewer },
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum SessionCommand {
    #[command(about = "Create a session")]
    New { name: String },
    #[command(about = "Rename a session")]
    Rename { name: String, to: String },
    #[command(about = "Delete a session, moving its agents to the trash")]
    Delete { name: String },
    #[command(about = "Relaunch the interrupted agents of a session, resuming their conversations")]
    Recover { name: String },
}

impl SessionCommand {
    fn message(self) -> PhoneMsg {
        match self {
            SessionCommand::New { name } => PhoneMsg::Session { name },
            SessionCommand::Rename { name, to } => PhoneMsg::RenameSession { name, to },
            SessionCommand::Delete { name } => PhoneMsg::DeleteSession { name },
            SessionCommand::Recover { name } => PhoneMsg::Recover { session: name },
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum QueueCommand {
    #[command(about = "Queue a message for an agent, typed when its turn ends")]
    Add {
        id: AgentId,
        #[arg(long, help = "Send it as soon as the agent can take it")]
        now: bool,
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
    },
    #[command(about = "Change the text of a queued message")]
    Edit {
        id: AgentId,
        item: u64,
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
    },
    #[command(about = "Move a queued message up (negative) or down in the queue")]
    Move {
        id: AgentId,
        item: u64,
        #[arg(allow_negative_numbers = true)]
        by: i32,
    },
    #[command(about = "Remove a queued message")]
    Rm { id: AgentId, item: u64 },
    #[command(about = "Type a queued message into the agent right now")]
    SendNow { id: AgentId, item: u64 },
}

impl QueueCommand {
    fn message(self) -> PhoneMsg {
        match self {
            QueueCommand::Add { id, now, text } => PhoneMsg::Enqueue { agent: id, text: text.join(" "), now },
            QueueCommand::Edit { id, item, text } => PhoneMsg::QueueEdit { agent: id, id: item, text: text.join(" ") },
            QueueCommand::Move { id, item, by } => PhoneMsg::QueueMove { agent: id, id: item, by },
            QueueCommand::Rm { id, item } => PhoneMsg::QueueRemove { agent: id, id: item },
            QueueCommand::SendNow { id, item } => PhoneMsg::QueueSendNow { agent: id, id: item },
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum TrashCommand {
    #[command(about = "List what is in the trash")]
    List,
    #[command(about = "Put a trashed item back")]
    Restore { id: u64 },
    #[command(about = "Delete a trashed item for good")]
    Purge { id: u64 },
    #[command(about = "Delete everything in the trash for good")]
    Empty,
}

impl TrashCommand {
    fn message(self) -> PhoneMsg {
        match self {
            TrashCommand::List => PhoneMsg::Trash,
            TrashCommand::Restore { id } => PhoneMsg::RestoreTrash { id },
            TrashCommand::Purge { id } => PhoneMsg::PurgeTrash { id },
            TrashCommand::Empty => PhoneMsg::EmptyTrash,
        }
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum SkillCommand {
    #[command(about = "Start an agent that runs a skill or slash command")]
    Run {
        #[arg(value_parser = agent_kind)]
        kind: AgentKind,
        name: String,
        #[arg(short, long, default_value = DEFAULT_SESSION)]
        session: String,
        #[arg(short = 'C', long, help = "Working directory (defaults to the current one)")]
        cwd: Option<PathBuf>,
        #[arg(short, long, help = "Run the agent in its own git worktree and branch")]
        worktree: bool,
        #[arg(long, help = "Skip the agent's permission prompts")]
        bypass: bool,
        #[arg(long, help = "Turn the agent's remote control on")]
        remote_control: bool,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        effort: Option<String>,
        #[arg(trailing_var_arg = true, help = "Arguments of the skill")]
        args: Vec<String>,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum ProjectCommand {
    #[command(about = "Ask to trust a repository's test command, or confirm it with --command")]
    Trust {
        #[arg(short = 'C', long, help = "A folder inside the repository (defaults to the current one)")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "The test command shown by the first call, to confirm it")]
        command: Option<String>,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum Remote {
    #[command(about = "Run any request given as JSON (a PhoneMsg) and print the replies")]
    Call {
        #[arg(help = "The request, for example '{\"type\":\"trash\"}'")]
        message: String,
    },
    #[command(about = "Show the current overview: sessions, agents, routines, trash")]
    State,
    #[command(about = "Start an agent with every option of the app's new-agent form")]
    Start(StartArgs),
    #[command(about = "Act on one agent")]
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    #[command(about = "Create, rename, delete or recover sessions")]
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    #[command(about = "Manage the messages queued for an agent")]
    Queue {
        #[command(subcommand)]
        command: QueueCommand,
    },
    #[command(about = "List, restore or purge trashed items")]
    Trash {
        #[command(subcommand)]
        command: TrashCommand,
    },
    #[command(about = "Search agents' screens and conversations")]
    Search {
        #[arg(long, default_value = "hits", value_parser = want, help = "hits (matching lines) or agents (matching agents)")]
        want: Want,
        #[arg(required = true, trailing_var_arg = true)]
        query: Vec<String>,
    },
    #[command(about = "List the folders inside a path")]
    Folders {
        #[arg(default_value = "")]
        path: String,
        #[arg(long, help = "Include hidden folders")]
        hidden: bool,
        #[arg(long, help = "Include the usual places (home, desktop, recent projects)")]
        places: bool,
    },
    #[command(about = "Find folders by name under a root")]
    FolderSearch {
        root: String,
        query: String,
        #[arg(long, help = "Include hidden folders")]
        hidden: bool,
    },
    #[command(about = "Create a folder")]
    MakeFolder { parent: String, name: String },
    #[command(about = "List the skills and slash commands an agent kind offers in a folder")]
    Skills {
        #[arg(value_parser = agent_kind)]
        kind: AgentKind,
        #[arg(short = 'C', long, help = "Working directory (defaults to the current one)")]
        cwd: Option<PathBuf>,
    },
    #[command(about = "List the models an agent kind offers")]
    Models {
        #[arg(value_parser = agent_kind)]
        kind: AgentKind,
    },
    #[command(about = "Run a skill")]
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
    },
    #[command(about = "Start several agents on the same task to compare their results")]
    Race(RaceArgs),
    #[command(about = "Work with a repository's settings")]
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    #[command(about = "Manage bots: agents with memory that run by hand or on a schedule")]
    Bot {
        #[command(subcommand)]
        command: BotCommand,
    },
    #[command(about = "Connect apps and MCP servers for bots (delivered to claude, codex, opencode and kilo agents)")]
    Connector {
        #[command(subcommand)]
        command: ConnectorCommand,
    },
    #[command(about = "Talk to bots from a chat app: link a Telegram bot, choose who may write and what it reaches")]
    Channel {
        #[command(subcommand)]
        command: ChannelCommand,
    },
    #[command(about = "Manage groups of bots that answer together")]
    Group {
        #[command(subcommand)]
        command: GroupCommand,
    },
    #[command(about = "Manage scheduled routines")]
    Routine {
        #[command(subcommand)]
        command: RoutineCommand,
    },
    #[command(about = "Manage agent profiles")]
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    #[command(about = "Manage saved views of the agent list")]
    View {
        #[command(subcommand)]
        command: ViewCommand,
    },
    #[command(about = "Silence alerts from agents, projects or channels")]
    Mute {
        #[command(subcommand)]
        command: MuteCommand,
    },
    #[command(about = "Alert only for what a filter or a view matches")]
    Focus {
        #[command(subcommand)]
        command: FocusCommand,
    },
    #[command(
        about = "Work with Octo, the orchestrator (held by the desktop app or, with no app open, by `octo serve`)"
    )]
    Orchestrator {
        #[command(subcommand)]
        command: OrchestratorCommand,
    },
    #[command(about = "Show or change the settings of Octo")]
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
    #[command(about = "List, install, check and update the agents Octo can run")]
    Agents {
        #[command(subcommand)]
        command: AgentsCommand,
    },
    #[command(about = "Windows Defender exclusions for Octo")]
    Defender {
        #[command(subcommand)]
        command: DefenderCommand,
    },
    #[command(about = "List, add, rename, forget and test the other Octos and the servers Octo reaches")]
    Device {
        #[command(subcommand)]
        command: DeviceCommand,
    },
    #[command(about = "List the files a commit of an agent changed")]
    Commit { id: AgentId, hash: String },
    #[command(about = "Show token consumption per agent, project and kind")]
    Consumption,
    #[command(about = "Show what the agents spent, priced at API rates (the last 30 days unless told otherwise)")]
    Spend {
        #[arg(long, help = "only today")]
        today: bool,
        #[arg(long, help = "the last N days, today included")]
        days: Option<u32>,
        #[arg(long, value_name = "YYYY-MM-DD", help = "first day of the period")]
        from: Option<String>,
        #[arg(long, value_name = "YYYY-MM-DD", help = "last day of the period (default today)")]
        to: Option<String>,
        #[arg(long, help = "the longest period kept, the last 400 days")]
        all: bool,
    },
    #[command(about = "Show the plan usage of each signed-in provider")]
    Usage,
}

#[derive(Debug, PartialEq)]
pub enum Request {
    Message(PhoneMsg),
    State,
    Usage,
    List(Listing),
    Patch(Patch),
    Draft(Drafting),
    Local(Local),
}

impl Remote {
    pub fn request(self) -> io::Result<Request> {
        self.request_at(Place::Here)
    }

    pub fn request_at(self, place: Place) -> io::Result<Request> {
        let message = match self {
            Remote::Call { message } => serde_json::from_str(&message)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid request: {err}")))?,
            Remote::State => return Ok(Request::State),
            Remote::Usage => return Ok(Request::Usage),
            Remote::Start(args) => PhoneMsg::Start(args.request(place)?),
            Remote::Agent { command } => command.message(),
            Remote::Session { command } => command.message(),
            Remote::Queue { command } => command.message(),
            Remote::Trash { command } => command.message(),
            Remote::Search { want, query } => PhoneMsg::Search { id: NO_REPLY_ID, query: query.join(" "), want },
            Remote::Folders { path, hidden, places } => PhoneMsg::Folders { path, hidden, places, seq: NO_SEQUENCE },
            Remote::FolderSearch { root, query, hidden } => {
                PhoneMsg::FolderSearch { root, query, hidden, seq: NO_SEQUENCE }
            }
            Remote::MakeFolder { parent, name } => PhoneMsg::MakeFolder { parent, name, seq: NO_SEQUENCE },
            Remote::Skills { kind, cwd } => PhoneMsg::Skills { kind, cwd: place.folder(&cwd)? },
            Remote::Models { kind } => PhoneMsg::Models { kind },
            Remote::Skill {
                command:
                    SkillCommand::Run { kind, name, session, cwd, worktree, bypass, remote_control, model, effort, args },
            } => PhoneMsg::Skill {
                kind,
                session,
                cwd: place.folder(&cwd)?,
                name,
                args: args.join(" "),
                worktree,
                bypass,
                remote_control,
                model,
                effort,
            },
            Remote::Race(args) => PhoneMsg::Race {
                session: args.session,
                cwd: place.folder(&args.cwd)?,
                race: args.line.join(" "),
                bypass: args.bypass,
                remote_control: args.remote_control,
            },
            Remote::Project { command: ProjectCommand::Trust { cwd, command } } => {
                PhoneMsg::Trust { cwd: place.folder(&cwd)?, command }
            }
            Remote::Bot { command } => return command.request(place),
            Remote::Connector { command } => return command.request(),
            Remote::Channel { command } => return command.request(),
            Remote::Group { command } => return command.request(),
            Remote::Routine { command } => return command.request(place),
            Remote::Profile { command } => return command.request(),
            Remote::View { command } => return Ok(command.request()),
            Remote::Mute { command } => return Ok(command.request()),
            Remote::Focus { command } => return Ok(command.request()),
            Remote::Orchestrator { command } => return command.request(),
            Remote::Settings { command } => return Ok(Request::Local(command.local())),
            Remote::Agents { command } => return Ok(Request::Local(command.local())),
            Remote::Defender { command } => return Ok(Request::Local(command.local())),
            Remote::Device { command } => return Ok(Request::Local(Local::Device(command))),
            Remote::Commit { id, hash } => return Ok(Request::Local(Local::CommitInfo { agent: id, hash })),
            Remote::Consumption => PhoneMsg::Consumption,
            Remote::Spend { today, days, from, to, all } => {
                let days = if today {
                    Some(1)
                } else if all {
                    Some(u32::try_from(MAX_PERIOD_DAYS).unwrap_or(u32::MAX))
                } else {
                    days
                };
                PhoneMsg::Spend { from, to, days }
            }
        };
        Ok(Request::Message(message))
    }

    pub fn run(self, home: &Home, json: bool) -> io::Result<()> {
        let report = if matches!(self, Remote::Call { .. }) { call::report_raw } else { call::report };
        let request = self.request()?;
        let hub = Hub::open(home)?;
        match request {
            Request::State if json => print_json(&hub.snapshot()),
            Request::State => {
                print_overview(&hub.snapshot());
                Ok(())
            }
            Request::Usage => call::report(&[BridgeMsg::Usage { entries: hub.fetch_usage() }], json),
            Request::List(listing) => listing.show(&hub.snapshot(), json),
            Request::Local(local) => local.run(&hub, json),
            Request::Patch(patch) => report(&call::call(&hub, patch.resolve(&hub), CALL_TIMEOUT)?, json),
            Request::Draft(drafting) => drafting.run(|message| call::call(&hub, message, CALL_TIMEOUT), json),
            Request::Message(message) => {
                let before = newest_agent(&message, || Ok(hub.snapshot()));
                let mut replies = call::call(&hub, message.clone(), CALL_TIMEOUT)?;
                if let Some(before) = before {
                    note_started(&mut replies, before, || Ok(hub.snapshot()));
                }
                only_added(&message, &mut replies);
                report(&replies, json)
            }
        }
    }
}

impl Remote {
    pub fn run_on(self, home: &Home, device: &str, wait: u64, json: bool) -> io::Result<()> {
        let report = if matches!(self, Remote::Call { .. }) { call::report_raw } else { call::report };
        let request = self.request_at(Place::Device)?;
        if let Request::Local(local) = request {
            return Err(local.unavailable_on_device());
        }
        let device = Device::open(home, device, wait)?;
        match request {
            Request::State if json => print_json(&device.overview()?),
            Request::State => {
                print_overview(&device.overview()?);
                Ok(())
            }
            Request::Usage => call::report(&[BridgeMsg::Usage { entries: device.usage()? }], json),
            Request::List(listing) => listing.show(&device.overview()?, json),
            Request::Patch(patch) => {
                let message = patch.resolve_with(
                    |id| device.bot(id),
                    |id| device.routine(id),
                    |id| device.profile(id),
                    |id| device.view(id),
                );
                report(&device.call(message, CALL_TIMEOUT)?, json)
            }
            Request::Draft(drafting) => drafting.run(|message| device.call(message, CALL_TIMEOUT), json),
            Request::Message(message) => {
                let before = newest_agent(&message, || device.overview());
                let mut replies = device.call(message.clone(), CALL_TIMEOUT)?;
                if let Some(before) = before {
                    note_started(&mut replies, before, || device.overview());
                }
                only_added(&message, &mut replies);
                report(&replies, json)
            }
            Request::Local(local) => Err(local.unavailable_on_device()),
        }
    }
}

fn only_added(message: &PhoneMsg, replies: &mut [BridgeMsg]) {
    let PhoneMsg::ConnectConnector { id, url, .. } = message else { return };
    for reply in replies {
        if let BridgeMsg::Connectors { catalog, connections } = reply {
            catalog.clear();
            connections.retain(|connection| {
                id.as_deref().is_some_and(|id| connection.id == id)
                    || url.as_deref().is_some_and(|url| connection.url.eq_ignore_ascii_case(url.trim()))
            });
        }
    }
}

fn newest_agent(message: &PhoneMsg, overview: impl Fn() -> io::Result<Overview>) -> Option<AgentId> {
    if !matches!(message, PhoneMsg::Start(_)) {
        return None;
    }
    Some(overview().ok()?.agents.iter().map(|agent| agent.id).max().unwrap_or(0))
}

fn note_started(replies: &mut Vec<BridgeMsg>, before: AgentId, overview: impl Fn() -> io::Result<Overview>) {
    let failed = replies.iter().any(|reply| matches!(reply, BridgeMsg::Notice { tone: Tone::Error | Tone::Warn, .. }));
    if failed {
        return;
    }
    let until = Instant::now() + STARTED_WAIT;
    loop {
        let found = overview().ok().and_then(|o| o.agents.iter().map(|agent| agent.id).filter(|id| *id > before).min());
        if let Some(agent) = found {
            replies.push(BridgeMsg::Started { agent });
            return;
        }
        if Instant::now() >= until {
            return;
        }
        thread::sleep(STARTED_POLL);
    }
}

fn print_overview(overview: &Overview) {
    println!("host {}, session {}", overview.host, overview.session);
    for session in &overview.sessions {
        println!("session {}: {} running", session.name, session.agents);
    }
    if overview.agents.is_empty() {
        println!("no agents");
    }
    for agent in &overview.agents {
        println!(
            "#{} {} {} {} ({}): {}",
            agent.id,
            agent.session,
            agent.kind.label(),
            agent.name,
            agent.state.label(),
            agent.activity
        );
    }
    println!(
        "{} routines, {} profiles, {} in the trash",
        overview.routines.len(),
        overview.profiles.len(),
        overview.trash
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::Autonomy;
    use crate::mute::{Channel, FocusOn, Target};
    use crate::orchestrator::settings::{ProjectChange, SettingsChange};
    use crate::orchestrator::{How, Mode, UserAnswer};
    use crate::pwa::protocol::BotView;
    use crate::routines::{Missed, Routine, Schedule};
    use crate::util::now_ms;
    use clap::Parser;

    #[derive(Parser)]
    struct Probe {
        #[command(subcommand)]
        remote: Remote,
    }

    fn parsed(args: &[&str]) -> Result<Request, clap::Error> {
        let mut all = vec!["octo"];
        all.extend_from_slice(args);
        Ok(Probe::try_parse_from(all)?.remote.request().unwrap())
    }

    fn message(args: &[&str]) -> PhoneMsg {
        match parsed(args).unwrap() {
            Request::Message(message) => message,
            other => panic!("{other:?} is not a message"),
        }
    }

    #[test]
    fn review_command_parses_notes_and_summary() {
        use crate::pwa::protocol::DiffNote;
        assert_eq!(
            message(&[
                "agent",
                "review",
                "3",
                "--note",
                "src/a.rs:42=fix=it",
                "--note",
                "C:/b.rs:-10=restore",
                "--summary",
                "overall"
            ]),
            PhoneMsg::ReviewNotes {
                agent: 3,
                notes: vec![
                    DiffNote {
                        path: "src/a.rs".into(),
                        line: 42,
                        old: false,
                        quote: String::new(),
                        text: "fix=it".into()
                    },
                    DiffNote {
                        path: "C:/b.rs".into(),
                        line: 10,
                        old: true,
                        quote: String::new(),
                        text: "restore".into()
                    },
                ],
                summary: "overall".into()
            }
        );
        assert_eq!(
            message(&["agent", "review", "3", "--summary", "overall"]),
            PhoneMsg::ReviewNotes { agent: 3, notes: vec![], summary: "overall".into() }
        );
        assert_eq!(
            message(&["agent", "review", "3", "--note", "dir/a=b.rs:-10=fix=x:y"]),
            PhoneMsg::ReviewNotes {
                agent: 3,
                notes: vec![DiffNote {
                    path: "dir/a=b.rs".into(),
                    line: 10,
                    old: true,
                    quote: String::new(),
                    text: "fix=x:y".into()
                }],
                summary: String::new(),
            }
        );
        for invalid in ["oops", "a:0=x", "a:+1=x", "a:4294967296=x", ":1=x", "a:1=", "a:-=x"] {
            let error = parsed(&["agent", "review", "3", "--note", invalid]).unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
            assert!(error.to_string().contains("expected path:line=text"));
        }
    }

    #[test]
    fn agent_commands_build_the_request_of_the_app() {
        assert_eq!(message(&["agent", "stop", "3"]), PhoneMsg::Stop { agent: 3 });
        assert_eq!(message(&["agent", "rename", "3", "lead"]), PhoneMsg::Rename { agent: 3, name: "lead".into() });
        assert_eq!(message(&["agent", "move", "3", "team"]), PhoneMsg::MoveAgent { agent: 3, session: "team".into() });
        assert_eq!(
            message(&["agent", "continue", "3", "--kind", "codex"]),
            PhoneMsg::Continue { agent: 3, kind: Some(AgentKind::Codex) }
        );
        assert_eq!(
            message(&["agent", "chat", "3", "--from", "7"]),
            PhoneMsg::Chat { agent: 3, session: None, from: 7 }
        );
        assert_eq!(
            message(&["agent", "peek", "1", "2", "--rows", "5"]),
            PhoneMsg::Peek { agents: vec![1, 2], rows: 5 }
        );
        assert_eq!(
            message(&["agent", "open-pr", "3", "--title", "t", "--file", "a.rs", "--file", "b.rs"]),
            PhoneMsg::OpenPr {
                agent: 3,
                commit: None,
                title: Some("t".into()),
                body: None,
                files: Some(vec!["a.rs".into(), "b.rs".into()])
            }
        );
        assert_eq!(
            message(&["agent", "cross-review", "3"]),
            PhoneMsg::CrossReview { agent: 3, reviewer: String::new() }
        );
    }

    #[test]
    fn settings_agents_defender_and_commit_commands_are_answered_by_the_core() {
        let local = |args: &[&str]| match parsed(args).unwrap() {
            Request::Local(local) => local,
            other => panic!("{other:?} is not a local request"),
        };
        assert_eq!(local(&["settings", "show"]), Local::ShowSettings);
        assert_eq!(
            local(&["settings", "set", "notify_sound", "false"]),
            Local::SetSetting { key: "notify_sound".into(), value: "false".into() }
        );
        assert_eq!(local(&["agents", "list"]), Local::ListAgents);
        assert_eq!(
            local(&["agents", "install", "kiro"]),
            Local::InstallAgent { kind: AgentKind::Kiro, session: DEFAULT_SESSION.into() }
        );
        assert_eq!(
            local(&["agents", "update", "codex", "--session", "team"]),
            Local::UpdateAgent { kind: AgentKind::Codex, session: "team".into() }
        );
        assert_eq!(local(&["agents", "recheck"]), Local::RecheckAgents);
        assert_eq!(local(&["agents", "version", "pi"]), Local::AgentVersion(AgentKind::Pi));
        assert_eq!(local(&["agents", "updates"]), Local::AgentUpdates);
        assert_eq!(local(&["defender", "status"]), Local::DefenderStatus);
        assert_eq!(local(&["defender", "exclude"]), Local::DefenderExclude);
        assert_eq!(local(&["defender", "skip"]), Local::DefenderSkip);
        assert_eq!(local(&["commit", "3", "abc1234"]), Local::CommitInfo { agent: 3, hash: "abc1234".into() });
        assert_eq!(local(&["device", "list"]), Local::Device(DeviceCommand::List { wait: 8 }));
        assert_eq!(
            local(&["device", "add-server", "build.example", "--user", "deploy", "--password-stdin"]),
            Local::Device(DeviceCommand::AddServer {
                host: "build.example".into(),
                user: "deploy".into(),
                port: 22,
                password_stdin: true,
                wait: 90,
            })
        );
        assert_eq!(
            local(&["device", "rename", "abc", "Studio"]),
            Local::Device(DeviceCommand::Rename { id: "abc".into(), name: "Studio".into() })
        );
        assert_eq!(local(&["device", "forget", "abc"]), Local::Device(DeviceCommand::Forget { id: "abc".into() }));
        assert!(parsed(&["agents", "install", "emacs"]).is_err(), "only a known kind can be installed");
        assert!(parsed(&["settings", "set", "notify"]).is_err(), "a value is needed");
    }

    #[test]
    fn queue_commands_take_free_text_and_signed_offsets() {
        assert_eq!(
            message(&["queue", "add", "3", "--now", "run", "the", "tests"]),
            PhoneMsg::Enqueue { agent: 3, text: "run the tests".into(), now: true }
        );
        assert_eq!(message(&["queue", "move", "3", "9", "-2"]), PhoneMsg::QueueMove { agent: 3, id: 9, by: -2 });
        assert_eq!(message(&["queue", "send-now", "3", "9"]), PhoneMsg::QueueSendNow { agent: 3, id: 9 });
    }

    #[test]
    fn session_trash_and_search_commands_map_to_their_requests() {
        assert_eq!(message(&["session", "recover", "team"]), PhoneMsg::Recover { session: "team".into() });
        assert_eq!(
            message(&["session", "rename", "a", "b"]),
            PhoneMsg::RenameSession { name: "a".into(), to: "b".into() }
        );
        assert_eq!(message(&["trash", "list"]), PhoneMsg::Trash);
        assert_eq!(message(&["trash", "empty"]), PhoneMsg::EmptyTrash);
        assert_eq!(
            message(&["search", "--want", "agents", "build", "failed"]),
            PhoneMsg::Search { id: 0, query: "build failed".into(), want: Want::Agents }
        );
        assert_eq!(
            message(&["folders", "--hidden"]),
            PhoneMsg::Folders { path: String::new(), hidden: true, places: false, seq: 0 }
        );
        assert_eq!(message(&["consumption"]), PhoneMsg::Consumption);
    }

    #[test]
    fn spend_maps_its_period_flags_to_the_request() {
        assert_eq!(message(&["spend"]), PhoneMsg::Spend { from: None, to: None, days: None });
        assert_eq!(message(&["spend", "--today"]), PhoneMsg::Spend { from: None, to: None, days: Some(1) });
        assert_eq!(message(&["spend", "--days", "7"]), PhoneMsg::Spend { from: None, to: None, days: Some(7) });
        assert_eq!(message(&["spend", "--all"]), PhoneMsg::Spend { from: None, to: None, days: Some(400) });
        assert_eq!(
            message(&["spend", "--from", "2026-03-01", "--to", "2026-03-05"]),
            PhoneMsg::Spend { from: Some("2026-03-01".into()), to: Some("2026-03-05".into()), days: None }
        );
    }

    #[test]
    fn start_carries_every_field_of_the_form_with_absolute_paths() {
        let PhoneMsg::Start(request) = message(&[
            "start",
            "--kind",
            "codex",
            "--session",
            "team",
            "-C",
            "/work",
            "--worktree",
            "--bypass",
            "--remote-control",
            "--model",
            "m",
            "--effort",
            "high",
            "--profile",
            "4",
            "--attach",
            "/tmp/a.txt",
            "fix",
            "the",
            "bug",
        ]) else {
            panic!("not a start request");
        };
        assert_eq!(request.kind, AgentKind::Codex);
        assert_eq!(request.session, "team");
        assert_eq!(request.task, "fix the bug");
        assert!(request.worktree && request.bypass && request.remote_control);
        assert_eq!(request.model.as_deref(), Some("m"));
        assert_eq!(request.effort.as_deref(), Some("high"));
        assert_eq!(request.profile, Some(4));
        assert_eq!(request.attachments.len(), 1);
        assert!(Path::new(&request.cwd).is_absolute());
    }

    #[test]
    fn a_relative_folder_is_made_absolute_before_it_reaches_the_hub() {
        let PhoneMsg::Skills { cwd, .. } = message(&["skills", "claude", "-C", "sub"]) else { panic!("not skills") };
        assert!(Path::new(&cwd).is_absolute());
        assert!(cwd.ends_with("sub"));
    }

    #[test]
    fn project_trust_keeps_the_confirmation_command() {
        let PhoneMsg::Trust { command, .. } = message(&["project", "trust", "--command", "cargo test"]) else {
            panic!("not trust")
        };
        assert_eq!(command.as_deref(), Some("cargo test"));
    }

    #[test]
    fn call_parses_any_request_and_refuses_what_is_not_one() {
        assert_eq!(message(&["call", r#"{"type":"trash"}"#]), PhoneMsg::Trash);
        assert_eq!(message(&["call", r#"{"type":"stop","agent":4}"#]), PhoneMsg::Stop { agent: 4 });
        let err = Probe::try_parse_from(["octo", "call", "{nope"]).unwrap().remote.request().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().starts_with("invalid request: "));
        let unknown = Probe::try_parse_from(["octo", "call", r#"{"type":"nothing"}"#]).unwrap().remote.request();
        assert!(unknown.is_err());
    }

    #[test]
    fn a_folder_is_always_cwd_and_instructions_are_plural_with_the_old_spellings_still_accepted() {
        let routine = |args: &[&str]| {
            let PhoneMsg::SaveRoutine { routine } = message(args) else { panic!("not a save") };
            (routine.folder, routine.instruction)
        };
        let new = routine(&["routine", "add", "n", "--cwd", "/work", "--instructions", "keep", "--every", "2"]);
        let old = routine(&["routine", "add", "n", "--folder", "/work", "--instruction", "keep", "--every", "2"]);
        assert_eq!(new, old);
        assert!(Path::new(&new.0).is_absolute() && new.0.ends_with("work") && new.1 == "keep", "{new:?}");
        let shown = |args: &[&str]| message(&["orchestrator", "instructions", "show", args[0], "/work"]);
        assert_eq!(shown(&["--cwd"]), shown(&["--project"]));
        assert_eq!(shown(&["-C"]), PhoneMsg::OrchestratorInstructions { project: Some("/work".into()) });
        let help = Probe::try_parse_from(["octo", "routine", "add", "--help"]).err().unwrap().to_string();
        assert!(help.contains("--cwd") && help.contains("--instructions"), "{help}");
        assert!(!help.contains("--folder") && !help.contains("--instruction "), "{help}");
    }

    #[test]
    fn a_device_is_added_by_a_link_given_or_read_from_stdin_never_both() {
        let local = |args: &[&str]| match parsed(args).unwrap() {
            Request::Local(local) => local,
            other => panic!("{other:?} is not a local request"),
        };
        assert_eq!(
            local(&["device", "add", "octo://x"]),
            Local::Device(DeviceCommand::Add { link: Some("octo://x".into()), link_stdin: false, wait: 8 })
        );
        assert_eq!(
            local(&["device", "add", "--link-stdin"]),
            Local::Device(DeviceCommand::Add { link: None, link_stdin: true, wait: 8 })
        );
        assert!(parsed(&["device", "add"]).is_err(), "a link is needed");
        assert!(parsed(&["device", "add", "octo://x", "--link-stdin"]).is_err(), "not both");
    }

    #[test]
    fn state_and_usage_are_not_messages() {
        assert_eq!(parsed(&["state"]).unwrap(), Request::State);
        assert_eq!(parsed(&["usage"]).unwrap(), Request::Usage);
    }

    #[test]
    fn routine_flags_read_naturally_and_build_the_draft_of_the_app() {
        let PhoneMsg::SaveRoutine { routine } = message(&[
            "routine",
            "add",
            "nightly",
            "-C",
            "/work",
            "--weekdays",
            "mon,Friday",
            "--at",
            "09:30",
            "--missed",
            "run",
            "-i",
            "update deps",
        ]) else {
            panic!("not a save")
        };
        assert_eq!(routine.name, "nightly");
        assert_eq!(routine.agent, AgentKind::Claude);
        assert_eq!(routine.instruction, "update deps");
        assert_eq!(routine.schedule, Schedule::Weekdays { days: vec![1, 5], at: 570 });
        assert_eq!(routine.missed, Missed::RunOnOpen);
        assert!(Path::new(&routine.folder).is_absolute());
        let PhoneMsg::SaveRoutine { routine } = message(&["routine", "add", "a", "--daily", "00:05"]) else {
            panic!("not a save")
        };
        assert_eq!(routine.schedule, Schedule::Daily { at: 5 });
        assert_eq!(routine.missed, Missed::Skip);
        let PhoneMsg::SaveRoutine { routine } = message(&["routine", "add", "a", "--every", "6"]) else {
            panic!("not a save")
        };
        assert_eq!(routine.schedule, Schedule::Every { hours: 6 });
    }

    #[test]
    fn routine_commands_map_to_their_requests() {
        assert_eq!(message(&["routine", "show", "2"]), PhoneMsg::Routine { id: 2 });
        assert_eq!(message(&["routine", "rm", "2"]), PhoneMsg::DeleteRoutine { id: 2 });
        assert_eq!(message(&["routine", "enable", "2"]), PhoneMsg::ToggleRoutine { id: 2, enabled: true });
        assert_eq!(message(&["routine", "disable", "2"]), PhoneMsg::ToggleRoutine { id: 2, enabled: false });
        assert_eq!(message(&["routine", "run", "2"]), PhoneMsg::RunRoutine { id: 2 });
        assert_eq!(parsed(&["routine", "list"]).unwrap(), Request::List(Listing::Routines));
    }

    #[test]
    fn a_routine_without_a_schedule_or_with_a_malformed_one_is_refused_before_anything_runs() {
        let missing = Probe::try_parse_from(["octo", "routine", "add", "a"]).unwrap().remote.request().unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::InvalidInput);
        for args in [
            &["routine", "add", "a", "--daily", "25:00"][..],
            &["routine", "add", "a", "--daily", "09:75"],
            &["routine", "add", "a", "--daily", "nine"],
            &["routine", "add", "a", "--weekdays", "mon"],
            &["routine", "add", "a", "--weekdays", "funday", "--at", "09:00"],
            &["routine", "add", "a", "--at", "09:00"],
            &["routine", "add", "a", "--daily", "09:00", "--every", "2"],
            &["routine", "add", "a", "--every", "2", "--missed", "later"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn editing_a_routine_changes_only_what_is_given() {
        let Request::Patch(Patch::Routine { id, change }) =
            parsed(&["routine", "edit", "4", "--every", "3", "--name", "tidy"]).unwrap()
        else {
            panic!("not a routine patch")
        };
        assert_eq!(id, 4);
        let current = Routine {
            id: 4,
            name: "old".into(),
            folder: "/work".into(),
            agent: AgentKind::Codex,
            instruction: "keep".into(),
            schedule: Schedule::Daily { at: 60 },
            enabled: true,
            missed: Missed::RunOnOpen,
            next_due: None,
            last_run: None,
            seen_due: None,
            history: Vec::new(),
        };
        let draft = change.apply(current);
        assert_eq!(draft.name, "tidy");
        assert_eq!(draft.schedule, Schedule::Every { hours: 3 });
        assert_eq!(
            (draft.folder.as_str(), draft.agent, draft.instruction.as_str()),
            ("/work", AgentKind::Codex, "keep")
        );
        assert_eq!(draft.missed, Missed::RunOnOpen);
    }

    #[test]
    fn profile_instructions_come_inline_or_from_a_file_and_never_both() {
        let file = std::env::temp_dir().join(format!("octo-profile-text-{}.md", std::process::id()));
        std::fs::write(&file, "line one\nline two").unwrap();
        let path = file.to_string_lossy().into_owned();
        let PhoneMsg::SaveProfile { profile } =
            message(&["profile", "add", "reviewer", "--agent", "codex", "--model", "m", "--instructions-file", &path])
        else {
            panic!("not a save")
        };
        assert_eq!(profile.instructions, "line one\nline two");
        assert_eq!((profile.agent, profile.model.as_deref()), (AgentKind::Codex, Some("m")));
        let PhoneMsg::SaveProfile { profile } = message(&["profile", "add", "p", "-i", "be brief"]) else {
            panic!("not a save")
        };
        assert_eq!(profile.instructions, "be brief");
        assert!(parsed(&["profile", "add", "p", "-i", "x", "--instructions-file", &path]).is_err());
        let _ = std::fs::remove_file(file);
        let missing = Probe::try_parse_from(["octo", "profile", "add", "p", "--instructions-file", &path])
            .unwrap()
            .remote
            .request()
            .unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(missing.to_string().starts_with("cannot read "));
        assert_eq!(message(&["profile", "rm", "2"]), PhoneMsg::DeleteProfile { id: 2 });
        assert_eq!(message(&["profile", "show", "2"]), PhoneMsg::Profile { id: 2 });
        assert_eq!(parsed(&["profile", "list"]).unwrap(), Request::List(Listing::Profiles));
    }

    #[test]
    fn bot_flags_build_the_whole_draft_of_the_core() {
        let PhoneMsg::SaveBot { bot, .. } = message(&[
            "bot",
            "add",
            "nightly",
            "-C",
            "/work",
            "-k",
            "codex",
            "--model",
            "gpt-5",
            "--effort",
            "high",
            "-i",
            "update deps",
            "--memory",
            "off",
            "--autonomy",
            "ask",
            "--daily",
            "09:00",
            "--daily",
            "18:30",
            "--weekdays",
            "mon,fri",
            "--at",
            "07:15",
            "--every",
            "6",
            "--manual",
            "off",
            "--cap",
            "2.50",
            "--connector",
            "slack,github",
            "--missed",
            "run",
        ]) else {
            panic!("not a save")
        };
        assert_eq!((bot.name.as_str(), bot.agent), ("nightly", AgentKind::Codex));
        assert!(Path::new(&bot.folder).is_absolute() && bot.folder.ends_with("work"));
        assert_eq!(
            (bot.model.as_deref(), bot.effort.as_deref(), bot.instructions.as_str()),
            (Some("gpt-5"), Some("high"), "update deps")
        );
        assert_eq!(
            (bot.memory, bot.autonomy, bot.missed, bot.daily_cap),
            (false, Autonomy::AskBefore, Missed::RunOnOpen, Some(2_500_000))
        );
        assert!(!bot.triggers.manual);
        assert_eq!(
            bot.triggers.schedules,
            [
                Schedule::Daily { at: 540 },
                Schedule::Daily { at: 1110 },
                Schedule::Weekdays { days: vec![1, 5], at: 435 },
                Schedule::Every { hours: 6 },
            ]
        );
        assert_eq!(bot.connectors, ["slack", "github"]);
        let PhoneMsg::SaveBot { bot, .. } = message(&["bot", "add", "plain"]) else { panic!("not a save") };
        assert!(bot.memory && bot.triggers.manual && bot.triggers.schedules.is_empty());
        assert_eq!(
            (bot.agent, bot.autonomy, bot.daily_cap, bot.missed),
            (AgentKind::Claude, Autonomy::FolderOnly, None, Missed::Skip)
        );
        assert!(Path::new(&bot.folder).is_absolute());
    }

    #[test]
    fn a_spending_cap_in_dollars_becomes_exact_micro_dollars_and_anything_else_is_refused() {
        for (given, micros) in [
            ("5", 5_000_000),
            ("2.50", 2_500_000),
            ("$0.000001", 1),
            ("0.1", 100_000),
            (".5", 500_000),
            ("12.345678", 12_345_678),
        ] {
            let PhoneMsg::SaveBot { bot, .. } = message(&["bot", "add", "a", "--cap", given]) else {
                panic!("not a save")
            };
            assert_eq!(bot.daily_cap, Some(micros), "{given}");
        }
        for given in ["", ".", "-1", "1.2.3", "1,5", "ten", "0.0000001", "99999999999999999999", "1e3"] {
            assert!(Probe::try_parse_from(["octo", "bot", "add", "a", "--cap", given]).is_err(), "{given:?}");
        }
    }

    #[test]
    fn a_bot_webhook_is_turned_on_off_rotated_or_shown_and_nothing_else() {
        use crate::pwa::protocol::WebhookAction;
        for (step, action) in
            [("on", WebhookAction::On), ("off", WebhookAction::Off), ("rotate", WebhookAction::Rotate)]
        {
            assert_eq!(message(&["bot", "webhook", "2", step]), PhoneMsg::SetBotWebhook { id: 2, action });
        }
        assert_eq!(message(&["bot", "webhook", "2", "show"]), PhoneMsg::Bot { id: 2 });
        for args in [&["bot", "webhook", "2", "maybe"][..], &["bot", "webhook", "2"], &["bot", "webhook", "on"]] {
            assert!(Probe::try_parse_from(["octo"].into_iter().chain(args.iter().copied())).is_err(), "{args:?}");
        }
    }

    #[test]
    fn bot_templates_and_sentences_become_drafts_saved_only_when_asked() {
        use super::draft::Save;
        let folder = absolute(Path::new("/w")).unwrap();
        assert_eq!(message(&["bot", "templates"]), PhoneMsg::BotTemplates);
        let Request::Draft(drafting) =
            parsed(&["bot", "add", "--template", "standup-summary", "-C", "/w", "-k", "codex"]).unwrap()
        else {
            panic!("not a draft")
        };
        let ask = PhoneMsg::DraftFromTemplate {
            template: "standup-summary".into(),
            folder: folder.clone(),
            agent: AgentKind::Codex,
        };
        assert_eq!((drafting.ask.clone(), drafting.save), (ask, Save::Ask));
        assert!(drafting.avatar.is_some_and(|(seed, color)| seed == "standup" && color.starts_with('#')));
        let Request::Draft(yes) = parsed(&["bot", "add", "--template", "standup-summary", "--yes"]).unwrap() else {
            panic!("not a draft")
        };
        assert_eq!(yes.save, Save::Always);
        let Request::Draft(unknown) = parsed(&["bot", "add", "--template", "nope"]).unwrap() else { panic!() };
        assert_eq!(unknown.avatar, None);
        let Request::Draft(sentence) = parsed(&["bot", "draft", "watch", "my", "PRs", "-C", "/w"]).unwrap() else {
            panic!("not a draft")
        };
        let ask = PhoneMsg::DraftFromSentence {
            sentence: "watch my PRs".into(),
            folder: folder.clone(),
            agent: AgentKind::Claude,
        };
        assert_eq!((sentence.ask, sentence.save), (ask, Save::Never));
        let Request::Draft(saved) = parsed(&["bot", "draft", "x", "--save"]).unwrap() else { panic!() };
        assert_eq!(saved.save, Save::Always);
        for refused in [
            &["bot", "add"][..],
            &["bot", "add", "name", "--template", "x"],
            &["bot", "add", "--template", "x", "-i", "text"],
            &["bot", "add", "--template", "x", "--daily", "09:00"],
            &["bot", "draft"],
        ] {
            assert!(parsed(refused).is_err(), "{refused:?}");
        }
        let lone = Probe::try_parse_from(["octo", "bot", "add", "name", "--yes"]).unwrap();
        assert!(lone.remote.request().unwrap_err().to_string().contains("--template"));
    }

    #[test]
    fn bot_commands_map_to_their_requests_and_refuse_a_flag_that_is_not_one() {
        assert_eq!(parsed(&["bot", "list"]).unwrap(), Request::Message(PhoneMsg::Bots));
        assert_eq!(message(&["bot", "show", "2"]), PhoneMsg::Bot { id: 2 });
        assert_eq!(message(&["bot", "rm", "2"]), PhoneMsg::DeleteBot { id: 2 });
        assert_eq!(message(&["bot", "run", "2"]), PhoneMsg::RunBot { id: 2, skip_check: false });
        assert_eq!(message(&["bot", "run", "2", "--skip-check"]), PhoneMsg::RunBot { id: 2, skip_check: true });
        assert_eq!(message(&["bot", "pause", "2"]), PhoneMsg::PauseBot { id: 2 });
        assert_eq!(message(&["bot", "resume", "2"]), PhoneMsg::ResumeBot { id: 2 });
        assert_eq!(message(&["bot", "approve", "2"]), PhoneMsg::ApproveBot { id: 2 });
        assert_eq!(message(&["bot", "deny", "2"]), PhoneMsg::DenyBot { id: 2 });
        for args in [
            &["bot", "add", "a", "--memory", "maybe"][..],
            &["bot", "add", "a", "--autonomy", "wild"],
            &["bot", "add", "a", "--daily", "25:00"],
            &["bot", "add", "a", "--weekdays", "mon"],
            &["bot", "add", "a", "--at", "09:00"],
            &["bot", "add", "a", "-i", "x", "--instructions-file", "y"],
            &["bot", "edit", "1", "--cap", "1", "--no-cap"],
            &["bot", "edit", "1", "--no-schedules", "--every", "2"],
        ] {
            assert!(Probe::try_parse_from(std::iter::once("octo").chain(args.iter().copied())).is_err(), "{args:?}");
        }
    }

    #[test]
    fn a_drafted_bot_is_saved_off_with_one_save_message_and_never_paused_afterwards() {
        let sent = std::cell::RefCell::new(Vec::new());
        let call = |message: PhoneMsg| {
            sent.borrow_mut().push(message.clone());
            Ok(match message {
                PhoneMsg::DraftFromTemplate { .. } => {
                    vec![BridgeMsg::BotDraft {
                        draft: crate::bots::Draft::new("n", "i", AgentKind::Claude, "/w"),
                        notes: Vec::new(),
                    }]
                }
                PhoneMsg::SaveBot { .. } => vec![BridgeMsg::Bot(Box::new(bot_view_of(7)))],
                _ => Vec::new(),
            })
        };
        let Request::Draft(drafting) =
            parsed(&["bot", "add", "--template", "standup-summary", "-C", "/w", "--yes"]).unwrap()
        else {
            panic!("not a draft")
        };
        drafting.run(call, true).unwrap();
        let sent = sent.into_inner();
        let saves = sent.iter().filter(|message| matches!(message, PhoneMsg::SaveBot { off: true, .. })).count();
        assert_eq!(saves, 1);
        assert!(sent.iter().all(|message| !matches!(message, PhoneMsg::PauseBot { .. })), "{sent:?}");
        assert!(sent.contains(&PhoneMsg::Bot { id: 7 }));
    }

    fn bot_view_of(id: u64) -> BotView {
        BotView {
            id,
            name: "old".into(),
            instructions: "keep".into(),
            agent: AgentKind::Codex,
            model: Some("gpt-5".into()),
            effort: None,
            folder: "/work".into(),
            memory: true,
            autonomy: Autonomy::AskBefore,
            effective_autonomy: Autonomy::AskBefore,
            triggers: crate::bots::Triggers { manual: true, schedules: vec![Schedule::Daily { at: 60 }] },
            connectors: vec!["slack".into()],
            daily_cap: Some(1_000_000),
            check: None,
            spent_today: 0,
            unpriced_today: false,
            avatar_seed: String::new(),
            avatar_color: None,
            avatar_style: crate::bots::AvatarStyle::Flat,
            paused_until: None,
            webhook: None,
            enabled: true,
            missed: Missed::RunOnOpen,
            next_due: None,
            last_run: None,
            running: false,
            waiting: None,
            last: None,
            history: Vec::new(),
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn talking_to_a_bot_sends_a_message_reads_the_conversation_or_clears_it_and_never_mixes_them() {
        assert_eq!(
            message(&["bot", "chat", "2", "what", "is", "open?"]),
            PhoneMsg::BotSay { id: 2, text: "what is open?".into() }
        );
        assert_eq!(message(&["bot", "chat", "2", "--history"]), PhoneMsg::BotChat { id: 2, limit: None });
        assert_eq!(
            message(&["bot", "chat", "2", "--history", "--limit", "5"]),
            PhoneMsg::BotChat { id: 2, limit: Some(5) }
        );
        assert_eq!(message(&["bot", "chat", "2", "--clear"]), PhoneMsg::BotChatClear { id: 2 });
        assert_eq!(
            message(&["bot", "chat", "2", "hi", "--history"]),
            PhoneMsg::BotSay { id: 2, text: "hi --history".into() },
            "after the first word everything is the message"
        );
        for args in [
            &["bot", "chat", "2"][..],
            &["bot", "chat", "2", "--history", "--clear"],
            &["bot", "chat", "2", "--limit", "5"],
            &["bot", "chat", "x", "hi"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn a_group_is_made_changed_and_talked_to_with_the_bots_given_by_id() {
        use crate::groups;
        assert_eq!(
            message(&["group", "add", "Crew", "-b", "1,2", "--bot", "3", "--lead", "2", "-i", "ship"]),
            PhoneMsg::SaveGroup {
                group: groups::Draft {
                    name: "Crew".into(),
                    instructions: "ship".into(),
                    members: vec![1, 2, 3],
                    lead: Some(2)
                }
            }
        );
        assert_eq!(
            message(&["group", "edit", "4", "--name", "Team", "--no-lead", "-b", "1"]),
            PhoneMsg::UpdateGroup {
                id: 4,
                group: groups::Change {
                    name: Some("Team".into()),
                    members: Some(vec![1]),
                    clear_lead: true,
                    ..groups::Change::default()
                }
            }
        );
        assert_eq!(
            message(&["group", "edit", "4"]),
            PhoneMsg::UpdateGroup { id: 4, group: groups::Change::default() },
            "nothing given changes nothing"
        );
        assert_eq!(message(&["group", "list"]), PhoneMsg::Groups);
        assert_eq!(message(&["group", "show", "4"]), PhoneMsg::Group { id: 4, limit: None });
        assert_eq!(message(&["group", "history", "4", "--limit", "5"]), PhoneMsg::Group { id: 4, limit: Some(5) });
        assert_eq!(message(&["group", "archive", "4"]), PhoneMsg::ArchiveGroup { id: 4 });
        assert_eq!(message(&["group", "restore", "4"]), PhoneMsg::RestoreGroup { id: 4 });
        assert_eq!(message(&["group", "rm", "4"]), PhoneMsg::DeleteGroup { id: 4 });
        assert_eq!(message(&["group", "clear", "4"]), PhoneMsg::GroupChatClear { id: 4 });
        assert_eq!(
            message(&["group", "say", "4", "@Ann", "and", "@Bob", "look"]),
            PhoneMsg::GroupSay { id: 4, text: "@Ann and @Bob look".into() }
        );
        for args in [
            &["group", "add", "Crew"][..],
            &["group", "add", "Crew", "-b", "x"],
            &["group", "say", "4"],
            &["group", "edit", "4", "--lead", "1", "--no-lead"],
            &["group", "show", "x"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_avatar_of_a_bot_keeps_the_color_and_the_style_that_are_not_given_and_can_drop_the_color() {
        let current = |id: u64| BotView {
            avatar_seed: "fox".into(),
            avatar_color: Some("#3b93f0".into()),
            avatar_style: crate::bots::AvatarStyle::Plush,
            ..bot_view_of(id)
        };
        let resolve = |args: &[&str]| {
            let Request::Patch(patch) = parsed(args).unwrap() else { panic!("not a patch") };
            patch.resolve_with(|id| Some(current(id)), |_| None, |_| None, |_| None)
        };
        use crate::bots::AvatarStyle;
        assert_eq!(
            resolve(&["bot", "avatar", "3"]),
            PhoneMsg::SetBotAvatar { id: 3, seed: None, color: Some("#3b93f0".into()), style: AvatarStyle::Plush }
        );
        assert_eq!(
            resolve(&["bot", "avatar", "3", "--seed", "owl", "--color", "#fff000", "--style", "flat"]),
            PhoneMsg::SetBotAvatar {
                id: 3,
                seed: Some("owl".into()),
                color: Some("#fff000".into()),
                style: AvatarStyle::Flat
            }
        );
        assert_eq!(
            resolve(&["bot", "avatar", "3", "--no-color"]),
            PhoneMsg::SetBotAvatar { id: 3, seed: None, color: None, style: AvatarStyle::Plush }
        );
        for args in
            [&["bot", "avatar", "3", "--color", "#fff", "--no-color"][..], &["bot", "avatar", "3", "--style", "shiny"]]
        {
            assert!(parsed(args).is_err(), "{args:?}");
        }
        let Request::Patch(patch) = parsed(&["bot", "avatar", "9"]).unwrap() else { panic!("not a patch") };
        assert_eq!(patch.resolve_with(|_| None, |_| None, |_| None, |_| None), PhoneMsg::Bot { id: 9 });
    }

    #[test]
    fn a_bot_check_is_set_with_its_timeout_kept_or_changed_and_removed_and_a_run_can_skip_it() {
        let PhoneMsg::SaveBot { bot, .. } =
            message(&["bot", "add", "a", "--check", "./watch.sh", "--check-timeout", "90"])
        else {
            panic!("not a save")
        };
        assert_eq!(bot.check, Some(crate::botcheck::Check { command: "./watch.sh".into(), timeout_secs: 90 }));
        let PhoneMsg::SaveBot { bot, .. } = message(&["bot", "add", "a", "--check", "./watch.sh"]) else { panic!() };
        assert_eq!(bot.check.map(|check| check.timeout_secs), Some(crate::botcheck::DEFAULT_TIMEOUT_SECS));
        let PhoneMsg::SaveBot { bot, .. } = message(&["bot", "add", "a"]) else { panic!() };
        assert_eq!(bot.check, None);
        let current = |check: Option<crate::botcheck::Check>| BotView { check, ..bot_view_of(4) };
        let resolve = |view: BotView, args: &[&str]| {
            let Request::Patch(patch) = parsed(args).unwrap() else { panic!("not a patch") };
            let PhoneMsg::UpdateBot { bot, .. } = patch.resolve_with(|_| Some(view), |_| None, |_| None, |_| None)
            else {
                panic!("not an update")
            };
            bot.check
        };
        let had = crate::botcheck::Check { command: "old.sh".into(), timeout_secs: 120 };
        assert_eq!(resolve(current(Some(had.clone())), &["bot", "edit", "4", "--name", "x"]), Some(had.clone()));
        let renamed = resolve(current(Some(had.clone())), &["bot", "edit", "4", "--check", "new.sh"]).unwrap();
        assert_eq!((renamed.command.as_str(), renamed.timeout_secs), ("new.sh", 120));
        let slower = resolve(current(Some(had.clone())), &["bot", "edit", "4", "--check-timeout", "300"]).unwrap();
        assert_eq!((slower.command.as_str(), slower.timeout_secs), ("old.sh", 300));
        assert_eq!(resolve(current(None), &["bot", "edit", "4", "--check-timeout", "300"]), None);
        assert_eq!(resolve(current(Some(had)), &["bot", "edit", "4", "--no-check"]), None);
        for args in [
            &["bot", "edit", "1", "--check", "x", "--no-check"][..],
            &["bot", "add", "a", "--check-timeout", "30"],
            &["bot", "run"],
        ] {
            assert!(Probe::try_parse_from(std::iter::once("octo").chain(args.iter().copied())).is_err(), "{args:?}");
        }
    }

    #[test]
    fn editing_a_bot_changes_only_what_is_given_and_can_clear_the_cap_the_schedules_and_the_connectors() {
        let current = bot_view_of;
        let resolve = |args: &[&str]| {
            let Request::Patch(patch) = parsed(args).unwrap() else { panic!("not a patch") };
            let PhoneMsg::UpdateBot { id, bot } =
                patch.resolve_with(|id| Some(current(id)), |_| None, |_| None, |_| None)
            else {
                panic!("not an update")
            };
            assert_eq!(id, 4);
            bot
        };
        let same = resolve(&["bot", "edit", "4"]);
        assert_eq!(same, current(4).draft());
        let changed = resolve(&[
            "bot",
            "edit",
            "4",
            "--name",
            "tidy",
            "--every",
            "3",
            "--cap",
            "7.5",
            "--memory",
            "off",
            "--autonomy",
            "full",
        ]);
        assert_eq!(
            (changed.name.as_str(), changed.memory, changed.autonomy, changed.daily_cap),
            ("tidy", false, Autonomy::FullAccess, Some(7_500_000))
        );
        assert_eq!(changed.triggers.schedules, [Schedule::Every { hours: 3 }]);
        assert_eq!(
            (changed.instructions.as_str(), changed.agent, changed.folder.as_str()),
            ("keep", AgentKind::Codex, "/work")
        );
        let cleared = resolve(&[
            "bot",
            "edit",
            "4",
            "--no-cap",
            "--no-schedules",
            "--no-connectors",
            "--model",
            "",
            "--manual",
            "on",
        ]);
        assert_eq!((cleared.daily_cap, cleared.connectors.len(), cleared.triggers.schedules.len()), (None, 0, 0));
        assert_eq!(
            cleared.model.as_deref(),
            Some(""),
            "an empty model is sent as it is for the core to read as the default"
        );
        let Request::Patch(patch) = parsed(&["bot", "edit", "9", "--name", "x"]).unwrap() else {
            panic!("not a patch")
        };
        assert_eq!(patch.resolve_with(|_| None, |_| None, |_| None, |_| None), PhoneMsg::Bot { id: 9 });
    }

    #[test]
    fn view_commands_map_to_their_requests() {
        assert_eq!(
            message(&["view", "add", "waiting", "--filter", "is:waiting"]),
            PhoneMsg::SaveView { name: "waiting".into(), filter: "is:waiting".into(), sort: "manual".into() }
        );
        assert_eq!(message(&["view", "rename", "3", "next"]), PhoneMsg::RenameView { id: 3, name: "next".into() });
        assert_eq!(message(&["view", "move", "3", "-1"]), PhoneMsg::MoveView { id: 3, by: -1 });
        assert_eq!(message(&["view", "rm", "3"]), PhoneMsg::DeleteView { id: 3 });
        assert_eq!(
            parsed(&["view", "edit", "3", "--sort", "name"]).unwrap(),
            Request::Patch(Patch::View { id: 3, filter: None, sort: Some("name".into()) })
        );
        assert_eq!(parsed(&["view", "list"]).unwrap(), Request::List(Listing::Views));
    }

    #[test]
    fn mute_and_focus_commands_turn_a_duration_into_a_deadline() {
        assert_eq!(message(&["mute", "add", "agent:3"]), PhoneMsg::Mute { target: Target::Agent(3), until: None });
        assert_eq!(
            message(&["mute", "rm", "channel:phone"]),
            PhoneMsg::Unmute { target: Target::Channel(Channel::Phone) }
        );
        let before = now_ms();
        let PhoneMsg::Mute { target, until: Some(until) } = message(&["mute", "add", "project:/work", "--for", "2h"])
        else {
            panic!("not a timed mute")
        };
        assert_eq!(target, Target::Project("/work".into()));
        assert!((before + 7_200_000..=now_ms() + 7_200_000).contains(&until));
        assert_eq!(message(&["focus", "set", "--view", "2"]), PhoneMsg::SetFocus { on: FocusOn::View(2), until: None });
        assert_eq!(
            message(&["focus", "set", "--filter", "is:done"]),
            PhoneMsg::SetFocus { on: FocusOn::Filter("is:done".into()), until: None }
        );
        assert_eq!(message(&["focus", "clear"]), PhoneMsg::ClearFocus);
        assert_eq!(parsed(&["focus", "show"]).unwrap(), Request::List(Listing::Focus));
        assert_eq!(parsed(&["mute", "list"]).unwrap(), Request::List(Listing::Mutes));
        for args in [
            &["mute", "add", "agent:x"][..],
            &["mute", "add", "everything"],
            &["mute", "add", "channel:email"],
            &["mute", "add", "agent:3", "--for", "soon"],
            &["mute", "add", "agent:3", "--for", "5"],
            &["focus", "set"],
            &["focus", "set", "--filter", "a", "--view", "1"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn orchestrator_commands_build_the_requests_of_the_app() {
        assert_eq!(message(&["orchestrator", "show"]), PhoneMsg::Orchestrator);
        assert_eq!(message(&["orchestrator", "clear-chat"]), PhoneMsg::OrchestratorClearChat);
        assert_eq!(
            message(&["orchestrator", "chat", "how", "is", "it", "going"]),
            PhoneMsg::OrchestratorChat { text: "how is it going".into() }
        );
        assert_eq!(
            message(&["orchestrator", "activity", "--before", "9"]),
            PhoneMsg::OrchestratorActivity { before: Some(9) }
        );
        assert_eq!(
            message(&["orchestrator", "instructions", "show", "--project", "/work"]),
            PhoneMsg::OrchestratorInstructions { project: Some("/work".into()) }
        );
        assert_eq!(
            message(&["orchestrator", "instructions", "save", "be", "careful"]),
            PhoneMsg::OrchestratorSaveInstructions { project: None, text: "be careful".into() }
        );
        assert_eq!(
            message(&["orchestrator", "answer", "7", "keys", "--keys", "1,enter", "--remember", "always"]),
            PhoneMsg::OrchestratorAnswer(UserAnswer {
                decision: 7,
                how: How::Keys,
                text: None,
                keys: Some(vec!["1".into(), "enter".into()]),
                remember: Some("always".into())
            })
        );
        assert_eq!(
            message(&[
                "orchestrator",
                "set",
                "--enabled",
                "true",
                "--mode",
                "moderate",
                "--project",
                "/work",
                "--project-mode",
                "bypass",
                "--primary",
                "codex",
                "--secondary",
                "none",
                "--primary-model",
                "m",
                "--secondary-model",
                "none",
            ]),
            PhoneMsg::OrchestratorSet(SettingsChange {
                enabled: Some(true),
                mode: Some(Mode::Moderate),
                project: Some(ProjectChange { path: "/work".into(), mode: Some(Mode::Bypass) }),
                primary: Some(Some(AgentKind::Codex)),
                secondary: Some(None),
                primary_model: Some(Some("m".into())),
                secondary_model: Some(None),
            })
        );
        assert_eq!(
            message(&["orchestrator", "set", "--project", "/work"]),
            PhoneMsg::OrchestratorSet(SettingsChange {
                project: Some(ProjectChange { path: "/work".into(), mode: None }),
                ..SettingsChange::default()
            })
        );
        assert!(parsed(&["orchestrator", "set", "--mode", "wild"]).is_err());
        assert!(parsed(&["orchestrator", "set", "--project-mode", "bypass"]).is_err());
        assert!(parsed(&["orchestrator", "answer", "7", "maybe"]).is_err());
        let empty = Probe::try_parse_from(["octo", "orchestrator", "instructions", "save"])
            .unwrap()
            .remote
            .request()
            .unwrap_err();
        assert_eq!(empty.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn bad_arguments_are_refused_before_anything_runs() {
        assert!(parsed(&["agent", "stop", "nobody"]).is_err());
        assert!(parsed(&["agent", "continue", "3", "--kind", "nothing"]).is_err());
        assert!(parsed(&["search", "--want", "everything", "x"]).is_err());
        assert!(parsed(&["queue", "add", "3"]).is_err());
        assert!(parsed(&["agent", "peek"]).is_err());
    }

    fn on_device(args: &[&str]) -> io::Result<Request> {
        let mut line = vec!["octo"];
        line.extend_from_slice(args);
        Probe::try_parse_from(line).unwrap().remote.request_at(Place::Device)
    }

    #[test]
    fn on_a_device_folders_are_kept_as_given_and_never_made_absolute_here() {
        let Request::Message(PhoneMsg::Start(request)) = on_device(&["start", "-C", "/srv/app", "task"]).unwrap()
        else {
            panic!("start is a message");
        };
        assert_eq!(request.cwd, "/srv/app");
        let Request::Message(PhoneMsg::Start(request)) = on_device(&["start", "-C", "~/app", "task"]).unwrap() else {
            panic!("start is a message");
        };
        assert_eq!(request.cwd, "~/app");
        let Request::Message(PhoneMsg::Start(request)) = on_device(&["start", "task"]).unwrap() else {
            panic!("start is a message");
        };
        assert_eq!(request.cwd, "", "the device picks its own default folder");
        let Request::Message(PhoneMsg::Skills { cwd, .. }) =
            on_device(&["skills", "claude", "-C", r"C:\work"]).unwrap()
        else {
            panic!("skills is a message");
        };
        assert_eq!(cwd, r"C:\work");
    }

    #[test]
    fn on_a_device_a_relative_folder_or_an_attached_file_is_refused_before_anything_runs() {
        for args in [
            &["start", "-C", "app", "task"][..],
            &["start", "-C", "../app", "task"],
            &["routine", "add", "a", "--daily", "09:00", "--folder", "app"],
            &["project", "trust", "-C", "app"],
        ] {
            let err = on_device(args).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{args:?}");
            assert!(err.to_string().contains("full path"), "{err}");
        }
        let err = on_device(&["start", "--attach", "/tmp/a.png", "task"]).unwrap_err();
        assert!(err.to_string().contains("cannot be attached"), "{err}");
    }

    #[test]
    fn what_has_no_message_to_carry_it_says_so_instead_of_running_here() {
        for (args, name) in [
            (&["settings", "show"][..], "settings"),
            (&["settings", "set", "a", "b"], "settings"),
            (&["agents", "list"], "agents"),
            (&["agents", "updates"], "agents"),
            (&["defender", "status"], "defender"),
            (&["commit", "1", "abc"], "commit"),
        ] {
            let Request::Local(local) = on_device(args).unwrap() else { panic!("{args:?} is local") };
            assert_eq!(local.unavailable_on_device().to_string(), format!("{name} cannot run on a device yet"));
        }
        let Request::Local(local) = on_device(&["device", "list"]).unwrap() else { panic!("device is local") };
        assert!(local.unavailable_on_device().to_string().contains("leave out --device"));
    }

    #[test]
    fn a_patch_reads_what_it_changes_from_wherever_the_data_lives() {
        let Request::Patch(patch) = parsed(&["view", "edit", "3", "--sort", "name"]).unwrap() else {
            panic!("view edit is a patch");
        };
        let current = crate::views::SavedView { filter: "waiting".into(), ..crate::views::SavedView::default() };
        let message = patch.resolve_with(|_| None, |_| None, |_| None, |id| (id == 3).then_some(current));
        assert_eq!(message, PhoneMsg::UpdateView { id: 3, filter: "waiting".into(), sort: "name".into() });
    }
}
