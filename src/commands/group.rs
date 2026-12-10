use std::io;
use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::Request;
use super::manage::instructions;
use crate::groups;
use crate::pwa::protocol::PhoneMsg;

#[derive(Args, Debug, PartialEq, Eq)]
pub struct GroupAdd {
    name: String,
    #[arg(
        short = 'b',
        long = "bot",
        required = true,
        value_delimiter = ',',
        value_name = "ID",
        help = "A bot in the group (repeat or separate with commas)"
    )]
    bots: Vec<u64>,
    #[arg(long, value_name = "ID", help = "The bot that picks who answers when nobody is mentioned")]
    lead: Option<u64>,
    #[arg(
        short,
        long = "instructions",
        alias = "instruction",
        conflicts_with = "instructions_file",
        help = "What the whole group is told"
    )]
    instruction: Option<String>,
    #[arg(long, value_name = "PATH", help = "Read the instructions from a file")]
    instructions_file: Option<PathBuf>,
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct GroupEdit {
    id: u64,
    #[arg(long)]
    name: Option<String>,
    #[arg(
        short = 'b',
        long = "bot",
        value_delimiter = ',',
        value_name = "ID",
        help = "Replace the members of the group"
    )]
    bots: Vec<u64>,
    #[arg(long, value_name = "ID", conflicts_with = "no_lead")]
    lead: Option<u64>,
    #[arg(long, help = "Remove the lead")]
    no_lead: bool,
    #[arg(short, long = "instructions", alias = "instruction", conflicts_with = "instructions_file")]
    instruction: Option<String>,
    #[arg(long, value_name = "PATH")]
    instructions_file: Option<PathBuf>,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum GroupCommand {
    #[command(about = "List the groups of bots")]
    List,
    #[command(about = "Show a group with its conversation")]
    Show {
        id: u64,
        #[arg(long, value_name = "COUNT", help = "How many of the latest messages to show")]
        limit: Option<usize>,
    },
    #[command(about = "Create a group of bots")]
    Add(GroupAdd),
    #[command(about = "Change a group, keeping what is not given")]
    Edit(GroupEdit),
    #[command(about = "Delete a group and its conversation")]
    Rm { id: u64 },
    #[command(about = "Archive a group: it keeps its conversation but takes no messages")]
    Archive { id: u64 },
    #[command(about = "Bring an archived group back")]
    Restore { id: u64 },
    #[command(
        about = "Talk to a group: @name for one bot, @everyone for all, or let its lead choose; prints each reply"
    )]
    Say {
        id: u64,
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
    },
    #[command(about = "Read the conversation of a group")]
    History {
        id: u64,
        #[arg(long, value_name = "COUNT", help = "How many of the latest messages to show")]
        limit: Option<usize>,
    },
    #[command(about = "Forget the conversation of a group")]
    Clear { id: u64 },
}

impl GroupCommand {
    pub(super) fn request(self) -> io::Result<Request> {
        Ok(Request::Message(match self {
            GroupCommand::List => PhoneMsg::Groups,
            GroupCommand::Show { id, limit } | GroupCommand::History { id, limit } => PhoneMsg::Group { id, limit },
            GroupCommand::Add(add) => PhoneMsg::SaveGroup {
                group: groups::Draft {
                    name: add.name,
                    instructions: instructions(add.instruction, add.instructions_file)?.unwrap_or_default(),
                    members: add.bots,
                    lead: add.lead,
                },
            },
            GroupCommand::Edit(edit) => PhoneMsg::UpdateGroup {
                id: edit.id,
                group: groups::Change {
                    name: edit.name,
                    instructions: instructions(edit.instruction, edit.instructions_file)?,
                    members: (!edit.bots.is_empty()).then_some(edit.bots),
                    lead: edit.lead,
                    clear_lead: edit.no_lead,
                },
            },
            GroupCommand::Rm { id } => PhoneMsg::DeleteGroup { id },
            GroupCommand::Archive { id } => PhoneMsg::ArchiveGroup { id },
            GroupCommand::Restore { id } => PhoneMsg::RestoreGroup { id },
            GroupCommand::Say { id, text } => PhoneMsg::GroupSay { id, text: text.join(" ") },
            GroupCommand::Clear { id } => PhoneMsg::GroupChatClear { id },
        }))
    }
}
