use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::botchat;
use crate::fsutil;
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};

pub const FILE: &str = "chat.json";
const LOCK_FILE: &str = "chat.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub const MAX_MESSAGES: usize = 100;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_TEXT_CHARS: usize = botchat::MAX_TEXT_CHARS;
pub const MAX_REPLY_CHARS: usize = botchat::MAX_REPLY_CHARS;
pub const MAX_BYTES: usize = botchat::MAX_BYTES;
pub const MAX_CONTEXT_MESSAGES: usize = 10;
pub const MAX_CONTEXT_LINE_CHARS: usize = 1_500;
pub const MAX_WORKING: usize = 2;
pub const MAX_HANDOFFS: usize = 8;
pub const MAX_OPEN_TURNS: usize = 24;
pub const TURN_LIMIT_MS: u64 = botchat::TURN_LIMIT_MS;

const EMPTY_MESSAGE: &str = "write a message for the group";
const MESSAGE_TOO_LONG: &str = "a message can have up to 8000 characters";
pub const BUSY: &str = "the group has too many answers in progress; wait for some to finish";
pub const HANDOFF_LIMIT: &str = "hand-off limit reached: the bots stop passing work to each other for this request";
pub const SOURCE_GONE: &str = "the message this answer was for is no longer in the chat";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    User,
    Bot,
    Coordinator,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Done,
    Queued,
    Thinking,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BotRef {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: u64,
    pub at: u64,
    pub author: Author,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<BotRef>,
    pub text: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub handoff: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    Ready,
    Wait,
    Refuse(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Claim {
    pub id: u64,
    pub bot: u64,
    pub from: String,
    pub from_bot: bool,
    pub text: String,
}

pub fn quoted_reply(text: &str) -> String {
    let clipped: String = text.chars().take(MAX_CONTEXT_LINE_CHARS).collect();
    clipped.lines().map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n")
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

    pub fn tail(&self, limit: Option<usize>) -> Vec<Message> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_MESSAGES);
        self.messages[self.messages.len().saturating_sub(limit)..].to_vec()
    }

    pub fn since(&self, first: u64) -> Vec<Message> {
        self.messages.iter().filter(|message| message.id >= first).cloned().collect()
    }

    pub fn working(&self) -> Vec<&Message> {
        self.messages.iter().filter(|message| message.status == Status::Thinking).collect()
    }

    pub fn queued(&self) -> usize {
        self.messages.iter().filter(|message| message.status == Status::Queued).count()
    }

    pub fn open_turns(&self) -> usize {
        self.working().len() + self.queued()
    }

    fn push(&mut self, author: Author, bot: Option<BotRef>, text: &str, status: Status, now: u64) -> u64 {
        self.next += 1;
        self.messages.push(Message {
            id: self.next,
            at: now,
            author,
            bot,
            text: text.to_string(),
            status,
            cost: None,
            root: None,
            reply_to: None,
            handoff: false,
        });
        self.next
    }

    fn message_mut(&mut self, id: u64) -> Option<&mut Message> {
        self.messages.iter_mut().find(|message| message.id == id)
    }

    pub fn say(&mut self, text: &str, now: u64) -> Result<u64, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err(EMPTY_MESSAGE.to_string());
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(MESSAGE_TOO_LONG.to_string());
        }
        if self.open_turns() >= MAX_OPEN_TURNS {
            return Err(BUSY.to_string());
        }
        let id = self.push(Author::User, None, text, Status::Done, now);
        if let Some(message) = self.message_mut(id) {
            message.root = Some(id);
        }
        self.trim();
        Ok(id)
    }

    pub fn note(&mut self, text: &str, root: Option<u64>, now: u64) {
        let id = self.push(Author::Coordinator, None, text, Status::Done, now);
        if let Some(message) = self.message_mut(id) {
            message.root = root;
        }
        self.trim();
    }

    pub fn queue(&mut self, bot: BotRef, root: u64, reply_to: u64, handoff: bool, now: u64) -> bool {
        if self.open_turns() >= MAX_OPEN_TURNS {
            return false;
        }
        let id = self.push(Author::Bot, Some(bot), "", Status::Queued, now);
        if let Some(message) = self.message_mut(id) {
            message.root = Some(root);
            message.reply_to = Some(reply_to);
            message.handoff = handoff;
        }
        true
    }

    fn handoffs_of(&self, root: u64) -> usize {
        self.messages.iter().filter(|message| message.handoff && message.root == Some(root)).count()
    }

    fn fail(&mut self, id: u64, text: &str, now: u64) {
        if let Some(message) = self.message_mut(id) {
            message.status = Status::Failed;
            message.text = text.to_string();
            message.at = now;
        }
    }

    pub fn claim(&mut self, now: u64, mut decide: impl FnMut(u64) -> Start) -> Option<Claim> {
        let working = self.working().len();
        for index in 0..self.messages.len() {
            let message = &self.messages[index];
            if message.status != Status::Queued {
                continue;
            }
            let (id, queued_at) = (message.id, message.at);
            if now.saturating_sub(queued_at) > TURN_LIMIT_MS {
                self.fail(id, botchat::TOO_SLOW, now);
                continue;
            }
            let Some(bot) = message.bot.as_ref().map(|bot| bot.id) else { continue };
            let busy = self.messages.iter().any(|other| {
                other.status == Status::Thinking && other.bot.as_ref().is_some_and(|other| other.id == bot)
            });
            if working >= MAX_WORKING || busy {
                continue;
            }
            let source = message.reply_to.and_then(|source| self.messages.iter().find(|other| other.id == source));
            let Some(source) = source else {
                self.fail(id, SOURCE_GONE, now);
                continue;
            };
            let (from, from_bot) = match (&source.author, &source.bot) {
                (Author::Bot, Some(sender)) => (sender.name.clone(), true),
                _ => ("the user".to_string(), false),
            };
            let text = source.text.clone();
            match decide(bot) {
                Start::Wait => {}
                Start::Refuse(why) => self.fail(id, &why, now),
                Start::Ready => {
                    if let Some(message) = self.message_mut(id) {
                        message.status = Status::Thinking;
                        message.at = now;
                    }
                    return Some(Claim { id, bot, from, from_bot, text });
                }
            }
        }
        None
    }

    pub fn finish(
        &mut self,
        id: u64,
        text: &str,
        status: Status,
        cost: Option<u64>,
        now: u64,
        handoffs: &[BotRef],
    ) -> bool {
        let Some(message) = self.message_mut(id).filter(|message| message.status == Status::Thinking) else {
            return false;
        };
        message.text = text.trim().chars().take(MAX_REPLY_CHARS).collect();
        message.status = status;
        message.cost = cost;
        message.at = now;
        let (root, author) = (message.root, message.bot.as_ref().map(|bot| bot.id));
        if let (Status::Done, Some(root)) = (status, root) {
            let room = MAX_HANDOFFS.saturating_sub(self.handoffs_of(root));
            let wanted: Vec<&BotRef> = handoffs.iter().filter(|target| Some(target.id) != author).collect();
            let mut dropped = wanted.len() > room;
            for target in wanted.into_iter().take(room) {
                if !self.queue(target.clone(), root, id, true, now) {
                    dropped = true;
                    break;
                }
            }
            if dropped {
                self.note(HANDOFF_LIMIT, Some(root), now);
            }
        }
        self.trim();
        true
    }

    pub fn clear(&mut self) {
        self.messages.clear();
    }

    pub fn recap(&self, exclude: u64) -> String {
        let spoken: Vec<&Message> = self
            .messages
            .iter()
            .filter(|message| message.status == Status::Done && message.author != Author::Coordinator)
            .filter(|message| message.id != exclude)
            .collect();
        spoken[spoken.len().saturating_sub(MAX_CONTEXT_MESSAGES)..]
            .iter()
            .map(|message| {
                let who = message.bot.as_ref().map_or("User", |bot| bot.name.as_str());
                let said: String = message.text.chars().take(MAX_CONTEXT_LINE_CHARS).collect();
                format!("{who}: {said}")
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
    home.group_dir(id).join(FILE)
}

pub fn load(home: &Home, id: u64) -> Chat {
    fsutil::read_json_opt::<Chat>(&path(home, id)).ok().flatten().unwrap_or_default()
}

pub fn edit<T>(home: &Home, id: u64, change: impl FnOnce(&mut Chat) -> Result<T, String>) -> Result<(Chat, T), String> {
    let folder = home.group_dir(id);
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

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000;

    fn bot(id: u64) -> BotRef {
        BotRef { id, name: format!("bot{id}") }
    }

    fn ready(_: u64) -> Start {
        Start::Ready
    }

    fn asked(chat: &mut Chat, text: &str, bots: &[u64]) -> u64 {
        let root = chat.say(text, NOW).unwrap();
        for id in bots {
            assert!(chat.queue(bot(*id), root, root, false, NOW));
        }
        root
    }

    fn status_of(chat: &Chat, id: u64) -> Status {
        chat.messages().iter().find(|message| message.id == id).unwrap().status
    }

    #[test]
    fn a_user_message_is_its_own_root_and_an_empty_long_or_flooded_one_is_refused() {
        let mut chat = Chat::default();
        assert_eq!(chat.say("  hello  ", NOW), Ok(1));
        let first = &chat.messages()[0];
        assert_eq!(
            (first.author, first.text.as_str(), first.root, first.bot.clone()),
            (Author::User, "hello", Some(1), None)
        );
        assert_eq!(chat.say(" ", NOW).unwrap_err(), EMPTY_MESSAGE);
        assert_eq!(chat.say(&"é".repeat(MAX_TEXT_CHARS + 1), NOW).unwrap_err(), MESSAGE_TOO_LONG);
        assert!(chat.say(&"é".repeat(MAX_TEXT_CHARS), NOW).is_ok());
        let mut busy = Chat::default();
        let root = busy.say("go", NOW).unwrap();
        for number in 0..MAX_OPEN_TURNS {
            assert!(busy.queue(bot(number as u64), root, root, false, NOW));
        }
        assert!(!busy.queue(bot(99), root, root, false, NOW));
        assert_eq!(busy.say("more", NOW).unwrap_err(), BUSY);
        assert_eq!(busy.open_turns(), MAX_OPEN_TURNS);
    }

    #[test]
    fn at_most_two_bots_work_at_once_each_bot_works_on_one_turn_and_the_rest_wait_in_order() {
        let mut chat = Chat::default();
        asked(&mut chat, "all of you", &[1, 2, 3]);
        asked(&mut chat, "again", &[1]);
        let first = chat.claim(NOW, ready).unwrap();
        let second = chat.claim(NOW, ready).unwrap();
        assert_eq!((first.bot, second.bot), (1, 2));
        assert_eq!((first.text.as_str(), first.from.as_str()), ("all of you", "the user"));
        assert!(!first.from_bot);
        assert!(chat.claim(NOW, ready).is_none(), "a third bot waits");
        assert_eq!((chat.working().len(), chat.queued()), (2, 2));
        assert!(chat.finish(first.id, "one", Status::Done, Some(5), NOW + 1, &[]));
        let third = chat.claim(NOW + 1, ready).unwrap();
        assert_eq!(third.bot, 3, "the next in line, not a second turn of a bot that is working");
        assert!(chat.finish(second.id, "two", Status::Done, None, NOW + 2, &[]));
        let fourth = chat.claim(NOW + 2, ready).unwrap();
        assert_eq!((fourth.bot, fourth.text.as_str()), (1, "again"));
        assert!(!chat.finish(first.id, "twice", Status::Done, None, NOW + 3, &[]), "a turn is finished once");
        assert_eq!(chat.messages().iter().find(|message| message.id == first.id).unwrap().text, "one");
    }

    #[test]
    fn a_bot_that_cannot_start_yet_waits_and_one_that_is_refused_fails_with_the_reason() {
        let mut chat = Chat::default();
        asked(&mut chat, "hi", &[1, 2]);
        let claimed = chat.claim(NOW, |bot| if bot == 1 { Start::Wait } else { Start::Ready }).unwrap();
        assert_eq!(claimed.bot, 2, "a waiting bot does not hold the others back");
        assert_eq!(chat.queued(), 1);
        assert!(chat.claim(NOW, |_| Start::Refuse("paused today".into())).is_none());
        let refused =
            chat.messages().iter().find(|message| message.bot.as_ref().is_some_and(|bot| bot.id == 1)).unwrap();
        assert_eq!((refused.status, refused.text.as_str()), (Status::Failed, "paused today"));
        assert_eq!(chat.queued(), 0);
    }

    #[test]
    fn a_turn_that_waits_too_long_or_lost_its_message_fails() {
        let mut chat = Chat::default();
        asked(&mut chat, "hi", &[1]);
        assert!(chat.claim(NOW + TURN_LIMIT_MS + 1, |_| Start::Wait).is_none());
        assert_eq!(chat.messages()[1].text, botchat::TOO_SLOW);
        let mut lost = Chat::default();
        let root = lost.say("hi", NOW).unwrap();
        lost.queue(bot(1), root, 77, false, NOW);
        assert!(lost.claim(NOW, ready).is_none());
        assert_eq!((lost.messages()[1].status, lost.messages()[1].text.as_str()), (Status::Failed, SOURCE_GONE));
    }

    #[test]
    fn the_reply_of_another_bot_is_clipped_and_quoted_line_by_line() {
        assert_eq!(quoted_reply("one\ntwo"), "> one\n> two");
        let long = "x".repeat(MAX_REPLY_CHARS);
        assert_eq!(quoted_reply(&long).chars().count(), "> ".len() + MAX_CONTEXT_LINE_CHARS);
    }

    #[test]
    fn a_reply_that_hands_work_over_queues_the_other_bot_and_the_chain_stops_at_the_limit() {
        let mut chat = Chat::default();
        let root = asked(&mut chat, "start", &[1]);
        let mut turn = chat.claim(NOW, ready).unwrap();
        let mut hops = 0;
        loop {
            let target = if turn.bot == 1 { 2 } else { 1 };
            assert!(chat.finish(turn.id, &format!("@bot{target} go"), Status::Done, None, NOW, &[bot(target)]));
            match chat.claim(NOW, ready) {
                Some(next) => {
                    assert_eq!((next.bot, next.from.as_str()), (target, format!("bot{}", turn.bot).as_str()));
                    assert!(next.from_bot);
                    hops += 1;
                    turn = next;
                }
                None => break,
            }
        }
        assert_eq!(hops, MAX_HANDOFFS, "the ninth hand-off is refused");
        assert_eq!(chat.handoffs_of(root), MAX_HANDOFFS);
        let last = chat.messages().last().unwrap();
        assert_eq!((last.author, last.text.as_str()), (Author::Coordinator, HANDOFF_LIMIT));
        assert_eq!(chat.open_turns(), 0);
    }

    #[test]
    fn hand_offs_are_counted_per_request_and_never_go_back_to_the_sender_or_after_a_failure() {
        let mut chat = Chat::default();
        asked(&mut chat, "one", &[1]);
        let turn = chat.claim(NOW, ready).unwrap();
        chat.finish(turn.id, "@bot1 me", Status::Done, None, NOW, &[bot(1)]);
        assert_eq!(chat.queued(), 0, "a bot does not hand work to itself");
        let second = asked(&mut chat, "two", &[2]);
        let turn = chat.claim(NOW, ready).unwrap();
        chat.finish(turn.id, "@bot3 you", Status::Done, None, NOW, &[bot(3)]);
        assert_eq!(chat.handoffs_of(second), 1);
        let next = chat.claim(NOW, ready).unwrap();
        assert!(chat.messages().iter().find(|message| message.id == next.id).unwrap().handoff);
        chat.finish(next.id, "@bot2 broken", Status::Failed, None, NOW, &[bot(2)]);
        assert_eq!(chat.queued(), 0, "a failed turn hands nothing over");
    }

    #[test]
    fn the_recap_lists_the_spoken_messages_with_who_said_them_and_skips_notes_and_the_one_asked() {
        let mut chat = Chat::default();
        assert_eq!(chat.recap(0), "");
        let root = asked(&mut chat, "question", &[1]);
        chat.note("the lead chose bot1", Some(root), NOW);
        let turn = chat.claim(NOW, ready).unwrap();
        chat.finish(turn.id, "answer", Status::Done, None, NOW, &[]);
        assert_eq!(chat.recap(0), "User: question\nbot1: answer");
        assert_eq!(chat.recap(root), "bot1: answer");
        for number in 0..MAX_CONTEXT_MESSAGES {
            chat.say(&format!("n{number}"), NOW).unwrap();
        }
        let lines: Vec<String> = chat.recap(0).lines().map(str::to_string).collect();
        assert_eq!((lines.len(), lines.last().unwrap().as_str()), (MAX_CONTEXT_MESSAGES, "User: n9"));
        let mut long = Chat::default();
        long.say(&"x".repeat(5_000), NOW).unwrap();
        assert_eq!(long.recap(0).chars().count(), "User: ".len() + MAX_CONTEXT_LINE_CHARS);
    }

    #[test]
    fn the_history_is_bounded_by_count_and_size_and_clearing_keeps_ids_growing() {
        let mut chat = Chat::default();
        for number in 0..MAX_MESSAGES + 20 {
            chat.say(&format!("m{number}"), number as u64).unwrap();
        }
        assert_eq!(chat.messages().len(), MAX_MESSAGES);
        assert_eq!(chat.tail(None).len(), DEFAULT_LIMIT);
        assert_eq!(chat.tail(Some(0)).len(), 1);
        assert_eq!(chat.tail(Some(10_000)).len(), MAX_MESSAGES);
        let mut big = Chat::default();
        for number in 0..30 {
            let root = big.say("q", number).unwrap();
            big.queue(bot(1), root, root, false, number);
            let turn = big.claim(number, ready).unwrap();
            big.finish(turn.id, &"x".repeat(MAX_REPLY_CHARS), Status::Done, None, number, &[]);
        }
        assert!(big.messages().iter().map(|message| message.text.len()).sum::<usize>() <= MAX_BYTES);
        let last = chat.messages().last().unwrap().id;
        chat.clear();
        assert!(chat.messages().is_empty());
        assert_eq!(chat.say("again", NOW).unwrap(), last + 1);
        assert_eq!(chat.since(last + 1).len(), 1);
    }

    #[test]
    fn the_wire_format_is_camel_case_and_leaves_out_what_a_message_does_not_have() {
        let mut chat = Chat::default();
        let root = chat.say("hello", NOW).unwrap();
        chat.queue(bot(3), root, root, true, NOW);
        let sent = serde_json::to_value(chat.messages()).unwrap();
        assert_eq!(
            sent[0],
            serde_json::json!({"id": 1, "at": NOW, "author": "user", "text": "hello", "status": "done", "root": 1})
        );
        assert_eq!(
            sent[1],
            serde_json::json!({"id": 2, "at": NOW, "author": "bot", "bot": {"id": 3, "name": "bot3"}, "text": "", "status": "queued", "root": 1, "replyTo": 1, "handoff": true})
        );
        let read: Chat = serde_json::from_str("{}").unwrap();
        assert_eq!(read, Chat::default());
    }

    #[test]
    fn the_chat_is_kept_on_disk_per_group_and_removed_with_the_group_folder() {
        let dir =
            std::env::temp_dir().join(format!("orkai-groupchat-{}-{}", std::process::id(), crate::util::now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        assert_eq!(load(&home, 4), Chat::default());
        edit(&home, 4, |chat| chat.say("hello", NOW)).unwrap();
        assert_eq!(load(&home, 4).messages().len(), 1);
        assert!(edit(&home, 4, |chat| chat.say(" ", NOW)).is_err());
        assert_eq!(load(&home, 4).messages().len(), 1, "a refused change keeps the file as it was");
        assert_eq!(load(&home, 5), Chat::default(), "each group has its own chat");
        assert_eq!(status_of(&load(&home, 4), 1), Status::Done);
        crate::groups::forget(&home, 4).unwrap();
        assert_eq!(load(&home, 4), Chat::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
