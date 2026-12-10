use std::io;
use std::sync::Arc;

use clap::Subcommand;

use super::agent_kind;
use super::device::DeviceCommand;
use crate::agent_updates;
use crate::cli::print_json;
use crate::connectors::Category;
use crate::defender;
use crate::install;
use crate::model::{AgentId, AgentKind, DEFAULT_SESSION};
use crate::pwa::hub::Hub;
use crate::settings;
use crate::worktree;

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum SettingsCommand {
    #[command(about = "Show the settings, the file they live in and the default shell")]
    Show,
    #[command(about = "Change one setting (a list is given as JSON, an empty text clears an optional one)")]
    Set {
        #[arg(help = "The name used in the settings file, for example notify_sound")]
        key: String,
        value: String,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum AgentsCommand {
    #[command(about = "List the agents Octo can run and whether each one is installed")]
    List,
    #[command(about = "Start a terminal that installs an agent")]
    Install {
        #[arg(value_parser = agent_kind)]
        kind: AgentKind,
        #[arg(short, long, default_value = DEFAULT_SESSION)]
        session: String,
    },
    #[command(about = "Look for installed agents again, after changing PATH")]
    Recheck,
    #[command(about = "Show the installed version of an agent")]
    Version {
        #[arg(value_parser = agent_kind)]
        kind: AgentKind,
    },
    #[command(about = "List the installed agents that have a newer version")]
    Updates,
    #[command(about = "Start a terminal that updates an agent")]
    Update {
        #[arg(value_parser = agent_kind)]
        kind: AgentKind,
        #[arg(short, long, default_value = DEFAULT_SESSION)]
        session: String,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum DefenderCommand {
    #[command(about = "Show whether Windows Defender exclusions apply here and were already offered")]
    Status,
    #[command(about = "Exclude Octo's folders and process from Windows Defender (asks Windows for permission)")]
    Exclude,
    #[command(about = "Do not offer the Windows Defender exclusion again")]
    Skip,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Local {
    ShowSettings,
    SetSetting { key: String, value: String },
    ListAgents,
    InstallAgent { kind: AgentKind, session: String },
    RecheckAgents,
    AgentVersion(AgentKind),
    AgentUpdates,
    UpdateAgent { kind: AgentKind, session: String },
    DefenderStatus,
    DefenderExclude,
    DefenderSkip,
    CommitInfo { agent: AgentId, hash: String },
    Device(DeviceCommand),
    ConnectorCatalog { query: String, category: Option<Category> },
    ConnectorLogin { id: Option<String>, url: Option<String>, name: Option<String>, no_browser: bool },
}

impl SettingsCommand {
    pub(super) fn local(self) -> Local {
        match self {
            SettingsCommand::Show => Local::ShowSettings,
            SettingsCommand::Set { key, value } => Local::SetSetting { key, value },
        }
    }
}

impl AgentsCommand {
    pub(super) fn local(self) -> Local {
        match self {
            AgentsCommand::List => Local::ListAgents,
            AgentsCommand::Install { kind, session } => Local::InstallAgent { kind, session },
            AgentsCommand::Recheck => Local::RecheckAgents,
            AgentsCommand::Version { kind } => Local::AgentVersion(kind),
            AgentsCommand::Updates => Local::AgentUpdates,
            AgentsCommand::Update { kind, session } => Local::UpdateAgent { kind, session },
        }
    }
}

impl DefenderCommand {
    pub(super) fn local(self) -> Local {
        match self {
            DefenderCommand::Status => Local::DefenderStatus,
            DefenderCommand::Exclude => Local::DefenderExclude,
            DefenderCommand::Skip => Local::DefenderSkip,
        }
    }
}

pub(super) fn refused(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

pub(super) fn done(text: &str, json: bool) -> io::Result<()> {
    if json {
        return print_json(&serde_json::json!({ "done": true }));
    }
    println!("{text}");
    Ok(())
}

fn started(id: AgentId, json: bool) -> io::Result<()> {
    if json {
        return print_json(&serde_json::json!({ "agent": id }));
    }
    println!("started agent #{id}; follow it with: octo attach {id}");
    Ok(())
}

fn print_agents(agents: &[settings::AgentStatus], json: bool) -> io::Result<()> {
    if json {
        return print_json(&agents);
    }
    for agent in agents {
        let state = if agent.installed { "installed" } else { "not installed" };
        println!("{} {state}", agent.kind.label());
    }
    Ok(())
}

fn print_settings(hub: &Hub, json: bool) -> io::Result<()> {
    let current = settings::read(hub);
    if json {
        return print_json(&current);
    }
    println!("file {}", current.path);
    println!("default shell {} ({})", current.default_shell, current.shell_rule);
    for (key, value) in settings::fields(&current.config) {
        println!("{key} = {value}");
    }
    Ok(())
}

fn print_commit(info: &worktree::CommitInfo, json: bool) -> io::Result<()> {
    if json {
        return print_json(info);
    }
    for file in &info.files {
        match &file.from {
            Some(from) => println!("{} {from} -> {}", file.status, file.path),
            None => println!("{} {}", file.status, file.path),
        }
    }
    if info.more > 0 {
        println!("and {} more files", info.more);
    }
    if let Some(url) = &info.url {
        println!("{url}");
    }
    Ok(())
}

impl Local {
    pub fn unavailable_on_device(self) -> io::Error {
        let name = match self {
            Local::ShowSettings | Local::SetSetting { .. } => "settings",
            Local::ListAgents
            | Local::InstallAgent { .. }
            | Local::RecheckAgents
            | Local::AgentVersion(_)
            | Local::AgentUpdates
            | Local::UpdateAgent { .. } => "agents",
            Local::DefenderStatus | Local::DefenderExclude | Local::DefenderSkip => "defender",
            Local::CommitInfo { .. } => "commit",
            Local::ConnectorCatalog { .. } => "the connector catalog",
            Local::ConnectorLogin { .. } => "signing in to a connector",
            Local::Device(_) => {
                return refused("device commands manage the devices of this computer; leave out --device".into());
            }
        };
        refused(format!("{name} cannot run on a device yet"))
    }

    pub fn run(self, hub: &Arc<Hub>, json: bool) -> io::Result<()> {
        match self {
            Local::ShowSettings => print_settings(hub, json),
            Local::SetSetting { key, value } => {
                let changed = settings::set(hub.launcher().config(), &key, &value).map_err(refused)?;
                let saved = settings::save(hub, changed).map_err(refused)?;
                if json {
                    return print_settings(hub, json);
                }
                println!("{key} = {}", settings::fields(&saved).get(&key).cloned().unwrap_or_default());
                Ok(())
            }
            Local::ListAgents => print_agents(&settings::statuses(&hub.kinds()), json),
            Local::RecheckAgents => print_agents(&settings::recheck(hub), json),
            Local::InstallAgent { kind, session } => {
                started(install::start(hub, kind, &session).map_err(refused)?, json)
            }
            Local::UpdateAgent { kind, session } => {
                started(install::start_update(hub, kind, &session).map_err(refused)?, json)
            }
            Local::AgentVersion(kind) => {
                let version = agent_updates::version_of(hub, kind);
                if json {
                    return print_json(&version);
                }
                println!("{}", version.unwrap_or_else(|| format!("{} was not found", kind.label())));
                Ok(())
            }
            Local::AgentUpdates => {
                let updates = agent_updates::updates(hub);
                if json {
                    return print_json(&updates);
                }
                if updates.is_empty() {
                    println!("every installed agent is up to date");
                }
                for update in &updates {
                    println!("{} {} -> {}", update.kind.label(), update.installed, update.latest);
                }
                Ok(())
            }
            Local::DefenderStatus => {
                let status = defender::status(hub);
                if json {
                    return print_json(&status);
                }
                println!("available {}, offered {}", status.available, status.offered);
                Ok(())
            }
            Local::DefenderExclude => {
                defender::exclude(hub).map_err(io::Error::other)?;
                done("Windows Defender now skips Octo's folders and process", json)
            }
            Local::DefenderSkip => {
                defender::mark_offered(hub).map_err(io::Error::other)?;
                done("the Windows Defender exclusion will not be offered again", json)
            }
            Local::Device(command) => command.run(hub, json),
            Local::ConnectorCatalog { query, category } => super::connector::catalog(&query, category, json),
            Local::ConnectorLogin { id, url, name, no_browser } => super::connector::login(
                hub.store().home(),
                id.as_deref(),
                url.as_deref(),
                name.as_deref(),
                no_browser,
                json,
            ),
            Local::CommitInfo { agent, hash } => {
                hub.snapshot();
                let record = hub
                    .record(agent)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("agent {agent} is gone")))?;
                print_commit(&worktree::describe_commit(&record, &hash).map_err(refused)?, json)
            }
        }
    }
}
