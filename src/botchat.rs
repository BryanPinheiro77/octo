use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::bots::{self, Bot};
use crate::fsutil;
use crate::model::MAX_AGENT_NAME_LEN;
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};

pub const FILE: &str = "chat.json";
const LOCK_FILE: &str = "chat.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub const MAX_MESSAGES: usize = 100;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_TEXT_CHARS: usize = 8_000;
pub const MAX_REPLY_CHARS: usize = 16_000;
pub const MAX_BYTES: usize = 256 * 1_024;
pub const MAX_CONTEXT_MESSAGES: usize = 10;
pub const TURN_LIMIT_MS: u64 = 30 * 60_000;
const CHAT_SUFFIX: &str = " chat";
const NUMBER_ROOM: usize = 3;

const EMPTY_MESSAGE: &str = "write a message for the bot";
const MESSAGE_TOO_LONG: &str = "a message can have up to 8000 characters";
pub const STILL_ANSWERING: &str = "the bot is still answering the last message";
pub const WAITING_FOR_YOU: &str = "the bot is waiting for you to approve or deny what it asked; do that first";
pub const PAUSED: &str = "this bot is paused; resume it to talk to it";
pub const NO_ANSWER: &str = "The bot finished without a written answer.";
pub const STOPPED: &str = "the bot's agent stopped before it answered";
pub const GONE: &str = "the bot's agent is gone";
pub const TOO_SLOW: &str = "the bot did not answer in time";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    User,
    Bot,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Done,
    Thinking,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: u64,
    pub at: u64,
    pub author: Author,
    pub text: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Chat {
    next: u64,
    messages: Vec<Message>,
}

impl Chat {
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn thinking(&self) -> Option<&Message> {
        self.messages.last().filter(|last| last.author == Author::Bot && last.status == Status::Thinking)
    }

    pub fn tail(&self, limit: Option<usize>) -> Vec<Message> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_MESSAGES);
        self.messages[self.messages.len().saturating_sub(limit)..].to_vec()
    }

    pub fn say(&mut self, text: &str, now: u64) -> Result<u64, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err(EMPTY_MESSAGE.to_string());
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(MESSAGE_TOO_LONG.to_string());
        }
        if self.thinking().is_some() {
            return Err(STILL_ANSWERING.to_string());
        }
        for (author, text, status) in [(Author::User, text, Status::Done), (Author::Bot, "", Status::Thinking)] {
            self.next += 1;
            self.messages.push(Message { id: self.next, at: now, author, text: text.to_string(), status, cost: None });
        }
        self.trim();
        Ok(now)
    }

    pub fn answer(&mut self, text: &str, status: Status, cost: Option<u64>, now: u64) -> bool {
        if self.thinking().is_none() {
            return false;
        }
        if let Some(last) = self.messages.last_mut() {
            last.text = text.trim().chars().take(MAX_REPLY_CHARS).collect();
            last.status = status;
            last.cost = cost;
            last.at = now;
        }
        self.trim();
        true
    }

    pub fn clear(&mut self) {
        self.messages.clear();
    }

    pub fn recap(&self) -> String {
        let spoken: Vec<&Message> = self.messages.iter().filter(|message| message.status == Status::Done).collect();
        spoken[spoken.len().saturating_sub(MAX_CONTEXT_MESSAGES)..]
            .iter()
            .map(|message| {
                let who = if message.author == Author::User { "User" } else { "You" };
                format!("{who}: {}", message.text)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn trim(&mut self) {
        let excess = self.messages.len().saturating_sub(MAX_MESSAGES);
        self.messages.drain(..excess);
        let mut bytes: usize = self.messages.iter().map(|message| message.text.len()).sum();
        while bytes > MAX_BYTES && self.messages.len() > 2 {
            bytes -= self.messages.remove(0).text.len();
        }
    }
}

pub fn path(home: &Home, id: u64) -> std::path::PathBuf {
    home.bot_chat_dir(id).join(FILE)
}

pub fn load(home: &Home, id: u64) -> Chat {
    fsutil::read_json_opt::<Chat>(&path(home, id)).ok().flatten().unwrap_or_default()
}

pub fn edit<T>(home: &Home, id: u64, change: impl FnOnce(&mut Chat) -> Result<T, String>) -> Result<(Chat, T), String> {
    let folder = home.bot_chat_dir(id);
    create_private_dir(&folder).map_err(|err| err.to_string())?;
    let _shared = relay::lock_for(&folder.join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let before = load(home, id);
    let mut chat = before.clone();
    let made = change(&mut chat)?;
    if chat != before {
        fsutil::write_json_atomic(&path(home, id), &chat)
            .map_err(|err: io::Error| format!("could not keep the chat: {err}"))?;
    }
    Ok((chat, made))
}

pub fn agent_name(bot: &str, taken: impl Fn(&str) -> bool) -> String {
    let room = MAX_AGENT_NAME_LEN - CHAT_SUFFIX.len() - NUMBER_ROOM;
    let base = format!("{}{CHAT_SUFFIX}", bot.chars().take(room).collect::<String>().trim_end());
    if !taken(&base) {
        return base;
    }
    (2..).map(|number| format!("{base}-{number}")).find(|name| !taken(name)).unwrap_or(base)
}

pub fn opening(home: &Home, bot: &Bot, recap: &str, text: &str) -> String {
    let earlier =
        if recap.is_empty() { String::new() } else { format!("\n\nThe conversation so far, oldest first:\n\n{recap}") };
    format!(
        "{}\n\n## Chat\n\nThe user is talking to you in a chat. Answer them directly, then wait for the next \
         message.{earlier}\n\nMessage from the user:\n\n{text}",
        bots::task(home, bot)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000;

    fn said(chat: &mut Chat, text: &str, at: u64) {
        chat.say(text, at).unwrap();
        assert!(chat.answer(&format!("re: {text}"), Status::Done, Some(5), at + 1));
    }

    #[test]
    fn a_message_is_kept_with_a_thinking_reply_that_is_filled_in_once() {
        let mut chat = Chat::default();
        assert_eq!(chat.say("  hello  ", NOW), Ok(NOW));
        let (user, bot) = (&chat.messages()[0], &chat.messages()[1]);
        assert_eq!((user.author, user.text.as_str(), user.status), (Author::User, "hello", Status::Done));
        assert_eq!((bot.author, bot.status, bot.cost), (Author::Bot, Status::Thinking, None));
        assert_eq!((user.id, bot.id), (1, 2));
        assert!(chat.thinking().is_some());
        assert!(chat.answer(" hi there ", Status::Done, Some(120), NOW + 9));
        let bot = chat.messages().last().unwrap().clone();
        assert_eq!((bot.text.as_str(), bot.status, bot.cost, bot.at), ("hi there", Status::Done, Some(120), NOW + 9));
        assert!(chat.thinking().is_none());
        assert!(!chat.answer("again", Status::Done, None, NOW + 10), "a reply is filled in only once");
        assert_eq!(chat.messages().last().unwrap().text, "hi there");
    }

    #[test]
    fn an_empty_long_or_overlapping_message_is_refused_and_changes_nothing() {
        let mut chat = Chat::default();
        assert_eq!(chat.say(" \n ", NOW).unwrap_err(), EMPTY_MESSAGE);
        assert_eq!(chat.say(&"é".repeat(MAX_TEXT_CHARS + 1), NOW).unwrap_err(), MESSAGE_TOO_LONG);
        assert!(chat.say(&"é".repeat(MAX_TEXT_CHARS), NOW).is_ok(), "the limit counts characters");
        let before = chat.clone();
        assert_eq!(chat.say("again", NOW).unwrap_err(), STILL_ANSWERING);
        assert_eq!(chat, before);
    }

    #[test]
    fn a_failed_reply_keeps_its_text_and_lets_the_user_write_again() {
        let mut chat = Chat::default();
        chat.say("hello", NOW).unwrap();
        assert!(chat.answer("the agent stopped", Status::Failed, None, NOW + 1));
        assert_eq!(chat.messages()[1].status, Status::Failed);
        assert!(chat.say("hello again", NOW + 2).is_ok());
    }

    #[test]
    fn the_history_is_bounded_by_count_and_by_size_and_a_page_is_bounded_too() {
        let mut chat = Chat::default();
        for number in 0..MAX_MESSAGES {
            said(&mut chat, &format!("m{number}"), number as u64 * 10);
        }
        assert_eq!(chat.messages().len(), MAX_MESSAGES);
        assert_eq!(chat.messages()[0].text, format!("m{}", MAX_MESSAGES / 2));
        assert_eq!(chat.tail(None).len(), DEFAULT_LIMIT);
        assert_eq!(chat.tail(Some(0)).len(), 1);
        assert_eq!(chat.tail(Some(10_000)).len(), MAX_MESSAGES);
        assert_eq!(chat.tail(Some(3)).last().unwrap().text, format!("re: m{}", MAX_MESSAGES - 1));
        let mut big = Chat::default();
        for number in 0..30 {
            big.say("q", number).unwrap();
            big.answer(&"x".repeat(MAX_REPLY_CHARS), Status::Done, None, number);
        }
        assert!(big.messages().iter().map(|message| message.text.len()).sum::<usize>() <= MAX_BYTES);
        assert!(big.messages().len() >= 2);
        let mut long = Chat::default();
        long.say("q", 1).unwrap();
        long.answer(&"y".repeat(MAX_REPLY_CHARS * 2), Status::Done, None, 2);
        assert_eq!(long.messages()[1].text.chars().count(), MAX_REPLY_CHARS);
    }

    #[test]
    fn clearing_forgets_everything_but_keeps_ids_growing() {
        let mut chat = Chat::default();
        said(&mut chat, "one", 1);
        chat.clear();
        assert!(chat.messages().is_empty());
        chat.say("two", 5).unwrap();
        assert_eq!(chat.messages()[0].id, 3);
    }

    #[test]
    fn the_recap_lists_the_last_spoken_messages_oldest_first_and_skips_the_unanswered() {
        let mut chat = Chat::default();
        assert_eq!(chat.recap(), "");
        said(&mut chat, "one", 1);
        chat.say("two", 5).unwrap();
        chat.answer("broken", Status::Failed, None, 6);
        assert_eq!(chat.recap(), "User: one\nYou: re: one\nUser: two");
        for number in 0..MAX_CONTEXT_MESSAGES {
            said(&mut chat, &format!("n{number}"), 10 + number as u64);
        }
        let lines: Vec<String> = chat.recap().lines().map(str::to_string).collect();
        assert_eq!(lines.len(), MAX_CONTEXT_MESSAGES);
        assert_eq!(lines.last().unwrap(), &format!("You: re: n{}", MAX_CONTEXT_MESSAGES - 1));
    }

    #[test]
    fn the_wire_format_is_camel_case_and_a_cost_is_left_out_until_there_is_one() {
        let mut chat = Chat::default();
        chat.say("hello", NOW).unwrap();
        let sent = serde_json::to_value(chat.messages()).unwrap();
        assert_eq!(
            sent[0],
            serde_json::json!({"id": 1, "at": NOW, "author": "user", "text": "hello", "status": "done"})
        );
        assert_eq!(sent[1]["status"], "thinking");
        chat.answer("ok", Status::Done, Some(7), NOW);
        assert_eq!(serde_json::to_value(chat.messages()).unwrap()[1]["cost"], 7);
        let read: Chat = serde_json::from_str("{}").unwrap();
        assert_eq!(read, Chat::default());
    }

    #[test]
    fn the_chat_agent_name_fits_an_agent_name_and_stays_unique() {
        assert_eq!(agent_name("Reviewer", |_| false), "Reviewer chat");
        assert_eq!(agent_name("Reviewer", |name| name == "Reviewer chat"), "Reviewer chat-2");
        let long = agent_name(&"b".repeat(60), |name| name.ends_with("chat") || name.ends_with("chat-2"));
        assert!(long.chars().count() <= MAX_AGENT_NAME_LEN, "{long}");
        assert!(crate::model::validate_agent_name(&long).is_ok());
    }

    #[test]
    fn the_chat_is_kept_on_disk_bounded_and_removed_with_the_bot_folder() {
        let dir = std::env::temp_dir().join(format!("orkai-botchat-{}-{}", std::process::id(), crate::util::now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        assert_eq!(load(&home, 4), Chat::default());
        edit(&home, 4, |chat| chat.say("hello", NOW)).unwrap();
        assert_eq!(load(&home, 4).messages().len(), 2);
        assert_eq!(edit(&home, 4, |chat| chat.say("again", NOW)).unwrap_err(), STILL_ANSWERING);
        assert_eq!(load(&home, 4).messages().len(), 2, "a refused change keeps the file as it was");
        assert_eq!(load(&home, 5), Chat::default(), "each bot has its own chat");
        bots::forget(&home, 4).unwrap();
        assert_eq!(load(&home, 4), Chat::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
