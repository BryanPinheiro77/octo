use std::io;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};

use crate::call::{self, CALL_TIMEOUT};
use crate::cli::print_json;
use crate::model::{AgentId, AgentKind, DEFAULT_SESSION};
use crate::paths::{Home, expand_tilde};
use crate::pwa::hub::Hub;
use crate::pwa::protocol::{BridgeMsg, Overview, PhoneMsg, StartRequest};
use crate::search::Want;

const DEFAULT_PEEK_ROWS: u16 = 8;
const NO_REPLY_ID: u64 = 0;
const NO_SEQUENCE: u64 = 0;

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

fn folder(path: &Option<PathBuf>) -> io::Result<String> {
    absolute(path.as_deref().unwrap_or(Path::new(".")))
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct StartArgs {
    #[arg(
        short,
        long,
        default_value = "claude",
        value_parser = agent_kind,
        help = "claude, codex, kilo, opencode, agy, grok, qwen, kimi or terminal"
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
    fn request(&self) -> io::Result<StartRequest> {
        Ok(StartRequest {
            kind: self.kind,
            session: self.session.clone(),
            cwd: folder(&self.cwd)?,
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
    #[command(about = "Remove an agent without moving it to the trash")]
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
    #[command(about = "Show token consumption per agent, project and kind")]
    Consumption,
    #[command(about = "Show the plan usage of each signed-in provider")]
    Usage,
}

#[derive(Debug, PartialEq)]
pub enum Request {
    Message(PhoneMsg),
    State,
    Usage,
}

impl Remote {
    pub fn request(self) -> io::Result<Request> {
        let message = match self {
            Remote::Call { message } => serde_json::from_str(&message)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid request: {err}")))?,
            Remote::State => return Ok(Request::State),
            Remote::Usage => return Ok(Request::Usage),
            Remote::Start(args) => PhoneMsg::Start(args.request()?),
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
            Remote::Skills { kind, cwd } => PhoneMsg::Skills { kind, cwd: folder(&cwd)? },
            Remote::Models { kind } => PhoneMsg::Models { kind },
            Remote::Skill {
                command:
                    SkillCommand::Run { kind, name, session, cwd, worktree, bypass, remote_control, model, effort, args },
            } => PhoneMsg::Skill {
                kind,
                session,
                cwd: folder(&cwd)?,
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
                cwd: folder(&args.cwd)?,
                race: args.line.join(" "),
                bypass: args.bypass,
                remote_control: args.remote_control,
            },
            Remote::Project { command: ProjectCommand::Trust { cwd, command } } => {
                PhoneMsg::Trust { cwd: folder(&cwd)?, command }
            }
            Remote::Consumption => PhoneMsg::Consumption,
        };
        Ok(Request::Message(message))
    }

    pub fn run(self, home: &Home, json: bool) -> io::Result<()> {
        let request = self.request()?;
        let hub = Hub::open(home)?;
        match request {
            Request::State if json => print_json(&hub.snapshot()),
            Request::State => {
                print_overview(&hub.snapshot());
                Ok(())
            }
            Request::Usage => call::report(&[BridgeMsg::Usage { entries: hub.fetch_usage() }], json),
            Request::Message(message) => call::report(&call::call(&hub, message, CALL_TIMEOUT)?, json),
        }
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
    fn state_and_usage_are_not_messages() {
        assert_eq!(parsed(&["state"]).unwrap(), Request::State);
        assert_eq!(parsed(&["usage"]).unwrap(), Request::Usage);
    }

    #[test]
    fn bad_arguments_are_refused_before_anything_runs() {
        assert!(parsed(&["agent", "stop", "nobody"]).is_err());
        assert!(parsed(&["agent", "continue", "3", "--kind", "nothing"]).is_err());
        assert!(parsed(&["search", "--want", "everything", "x"]).is_err());
        assert!(parsed(&["queue", "add", "3"]).is_err());
        assert!(parsed(&["agent", "peek"]).is_err());
    }
}
