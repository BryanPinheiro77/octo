use std::io::{self, IsTerminal};

use clap::Subcommand;

use super::Request;
use super::connector::read_secret;
use crate::pwa::protocol::PhoneMsg;

const TOKEN_PROMPT: &str = "Bot token (hidden): ";
const NO_TOKEN_SOURCE: &str = "give the token on stdin, or run this in a terminal to be asked";

fn on_off(text: &str) -> Result<bool, String> {
    match text {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("use on or off".to_string()),
    }
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum ChannelCommand {
    #[command(about = "Talk to bots from a Telegram bot made with @BotFather")]
    Telegram {
        #[command(subcommand)]
        command: TelegramCommand,
    },
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum TelegramCommand {
    #[command(about = "Show whether it is on, its bot, default bot, problem and linked contacts")]
    Status,
    #[command(about = "Keep the bot token from @BotFather (read from stdin or asked hidden, never an argument)")]
    SetToken,
    #[command(about = "Print a one-time code to send to the bot as /link <code> within 10 minutes")]
    Link,
    #[command(about = "List the Telegram users who may write to the bot")]
    Contacts,
    #[command(about = "Stop a Telegram user from writing to the bot")]
    RmContact { id: i64 },
    #[command(about = "Choose the Octo bot that receives plain messages")]
    DefaultBot { id: u64 },
    #[command(about = "Send every bot's approval requests to Telegram: on or off")]
    Approvals {
        #[arg(value_parser = on_off, action = clap::ArgAction::Set)]
        state: bool,
    },
    #[command(about = "Start listening for Telegram messages")]
    On,
    #[command(about = "Stop listening for Telegram messages")]
    Off,
    #[command(about = "Forget the token, the contacts and the settings")]
    Rm,
}

impl ChannelCommand {
    pub(super) fn request(self) -> io::Result<Request> {
        let ChannelCommand::Telegram { command } = self;
        Ok(Request::Message(match command {
            TelegramCommand::Status | TelegramCommand::Contacts => PhoneMsg::Telegram,
            TelegramCommand::SetToken => PhoneMsg::SetTelegramToken {
                token: read_secret(!io::stdin().is_terminal(), TOKEN_PROMPT, NO_TOKEN_SOURCE)?,
            },
            TelegramCommand::Link => PhoneMsg::TelegramLink,
            TelegramCommand::RmContact { id } => PhoneMsg::RemoveTelegramContact { id },
            TelegramCommand::DefaultBot { id } => {
                PhoneMsg::SetTelegram { enabled: None, default_bot: Some(id), approvals: None }
            }
            TelegramCommand::Approvals { state } => {
                PhoneMsg::SetTelegram { enabled: None, default_bot: None, approvals: Some(state) }
            }
            TelegramCommand::On => PhoneMsg::SetTelegram { enabled: Some(true), default_bot: None, approvals: None },
            TelegramCommand::Off => PhoneMsg::SetTelegram { enabled: Some(false), default_bot: None, approvals: None },
            TelegramCommand::Rm => PhoneMsg::RemoveTelegram,
        }))
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::commands::Remote;

    #[derive(Parser)]
    struct Probe {
        #[command(subcommand)]
        remote: Remote,
    }

    fn request(args: &[&str]) -> PhoneMsg {
        let mut line = vec!["octo", "channel", "telegram"];
        line.extend_from_slice(args);
        match Probe::try_parse_from(line).unwrap().remote.request().unwrap() {
            Request::Message(message) => message,
            _ => panic!("not a message"),
        }
    }

    #[test]
    fn each_command_makes_one_message_and_the_options_change_only_what_they_name() {
        assert_eq!(request(&["status"]), PhoneMsg::Telegram);
        assert_eq!(request(&["contacts"]), PhoneMsg::Telegram);
        assert_eq!(request(&["link"]), PhoneMsg::TelegramLink);
        assert_eq!(request(&["rm-contact", "5"]), PhoneMsg::RemoveTelegramContact { id: 5 });
        assert_eq!(request(&["rm"]), PhoneMsg::RemoveTelegram);
        assert_eq!(
            request(&["default-bot", "3"]),
            PhoneMsg::SetTelegram { enabled: None, default_bot: Some(3), approvals: None }
        );
        assert_eq!(
            request(&["approvals", "off"]),
            PhoneMsg::SetTelegram { enabled: None, default_bot: None, approvals: Some(false) }
        );
        assert_eq!(request(&["on"]), PhoneMsg::SetTelegram { enabled: Some(true), default_bot: None, approvals: None });
        assert_eq!(
            request(&["off"]),
            PhoneMsg::SetTelegram { enabled: Some(false), default_bot: None, approvals: None }
        );
        assert!(Probe::try_parse_from(["octo", "channel", "telegram", "approvals", "maybe"]).is_err());
    }

    #[test]
    fn the_token_is_never_an_argument() {
        assert!(Probe::try_parse_from(["octo", "channel", "telegram", "set-token", "123:abc"]).is_err());
    }
}
