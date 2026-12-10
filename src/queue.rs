use std::sync::Arc;
use std::sync::mpsc::Sender;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::holder::detect::DONE_GRACE_MS;
use crate::model::{AgentId, AgentState};
use crate::orchestrator::Sight;
use crate::orchestrator::runner::{Failure, type_message};
use crate::pwa::actions::{notice, spawn};
use crate::pwa::hub::{Event, Hub};
use crate::pwa::protocol::{AgentView, PhoneMsg, Tone};
use crate::util::now_ms;

pub const MAX_QUEUED: usize = 20;
pub const MAX_QUEUED_CHARS: usize = 4_000;
pub const SETTLE_MS: u64 = DONE_GRACE_MS;
pub(crate) const UNIQUE_DELIVERY_MS: u64 = 30_000;
const MAX_UNIQUE_RECEIPTS: usize = 64;
const NOT_QUEUEABLE: &str = "only running AI agents take queued messages";
const EMPTY: &str = "write the message first";
const GONE: &str = "that message is no longer queued";
pub const RETRY: &str = "not now";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Queued {
    pub id: u64,
    pub text: String,
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct UniqueDelivery {
    fingerprint: String,
    at_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Queue {
    next_id: u64,
    items: Vec<Queued>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drained: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recent_unique: Vec<UniqueDelivery>,
}

fn fingerprint(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn clean(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EMPTY.to_string());
    }
    if text.chars().count() > MAX_QUEUED_CHARS {
        return Err(format!("a queued message takes up to {MAX_QUEUED_CHARS} characters"));
    }
    Ok(text.to_string())
}

impl Queue {
    pub fn items(&self) -> &[Queued] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn has_delivery_receipt(&self) -> bool {
        !self.recent_unique.is_empty()
    }

    fn reserve_unique(&mut self, text: &str, holding: bool, now: u64) -> Result<bool, String> {
        self.recent_unique.retain(|last| now.saturating_sub(last.at_ms) < UNIQUE_DELIVERY_MS);
        let hash = fingerprint(text);
        if self.items.iter().any(|item| item.text == text)
            || self.recent_unique.iter().any(|last| last.fingerprint == hash)
        {
            return Ok(false);
        }
        if holding {
            self.add(text, now)?;
            self.items.last_mut().unwrap().unique = true;
        } else {
            self.remember_unique(text, now)?;
        }
        Ok(true)
    }

    fn remember_unique(&mut self, text: &str, now: u64) -> Result<(), String> {
        let hash = fingerprint(text);
        self.recent_unique
            .retain(|last| now.saturating_sub(last.at_ms) < UNIQUE_DELIVERY_MS && last.fingerprint != hash);
        if self.recent_unique.len() >= MAX_UNIQUE_RECEIPTS {
            return Err("too many recent review deliveries; try again in 30 seconds".into());
        }
        self.recent_unique.push(UniqueDelivery { fingerprint: hash, at_ms: now });
        Ok(())
    }

    fn forget_unique(&mut self, text: &str, at_ms: Option<u64>) {
        let hash = fingerprint(text);
        self.recent_unique.retain(|last| last.fingerprint != hash || at_ms.is_some_and(|at| last.at_ms != at));
    }

    fn take_for_delivery(&mut self, id: Option<u64>, now: u64) -> Result<Queued, String> {
        let item = self.take(id)?;
        if item.unique {
            self.remember_unique(&item.text, now)?;
        }
        Ok(item)
    }

    fn position(&self, id: u64) -> Result<usize, String> {
        self.items.iter().position(|item| item.id == id).ok_or_else(|| GONE.to_string())
    }

    pub fn add(&mut self, text: &str, now: u64) -> Result<u64, String> {
        let text = clean(text)?;
        if self.items.len() >= MAX_QUEUED {
            return Err(format!("{MAX_QUEUED} messages are already queued for this agent"));
        }
        self.next_id = self.items.iter().map(|item| item.id).max().unwrap_or(0).max(self.next_id) + 1;
        self.items.push(Queued { id: self.next_id, text, at_ms: now, unique: false });
        Ok(self.next_id)
    }

    pub fn edit(&mut self, id: u64, text: &str) -> Result<(), String> {
        let text = clean(text)?;
        let at = self.position(id)?;
        self.items[at].text = text;
        Ok(())
    }

    pub fn shift(&mut self, id: u64, by: i32) -> Result<(), String> {
        let at = self.position(id)?;
        let last = self.items.len() - 1;
        let to = if by < 0 {
            at.saturating_sub(by.unsigned_abs() as usize)
        } else {
            (at + by.unsigned_abs() as usize).min(last)
        };
        let item = self.items.remove(at);
        self.items.insert(to, item);
        Ok(())
    }

    pub fn take(&mut self, id: Option<u64>) -> Result<Queued, String> {
        let at = match id {
            Some(id) => self.position(id)?,
            None if self.items.is_empty() => return Err(GONE.to_string()),
            None => 0,
        };
        Ok(self.items.remove(at))
    }

    pub fn put_back(&mut self, item: Queued) {
        self.items.insert(0, item);
    }

    pub fn take_for_turn(&mut self, since: u64) -> Result<Option<Queued>, String> {
        if self.drained == Some(since) {
            return Ok(None);
        }
        let item = self.take_for_delivery(None, now_ms())?;
        self.drained = Some(since);
        Ok(Some(item))
    }

    fn reopen_turn(&mut self) {
        self.drained = None;
    }
}

pub fn due(sight: Sight, now: u64, drained: Option<u64>, queued: bool, input_at: u64) -> Option<u64> {
    match sight {
        Sight::Ended(since)
            if queued
                && drained != Some(since)
                && now.saturating_sub(since) >= SETTLE_MS
                && now.saturating_sub(input_at) >= SETTLE_MS =>
        {
            Some(since)
        }
        _ => None,
    }
}

fn running_ai(hub: &Hub, agent: AgentId) -> Result<AgentView, String> {
    hub.agent_view(agent)
        .filter(|view| view.state.is_alive() && view.kind.is_ai())
        .ok_or_else(|| NOT_QUEUEABLE.to_string())
}

fn holds(view: &AgentView) -> bool {
    view.starting || matches!(view.state, AgentState::Working | AgentState::Paused)
}

fn reached(view: &AgentView, failure: &Failure) -> String {
    if failure.typed {
        return format!("the message reached {} but could not be sent: {}", view.name, failure.error);
    }
    format!("the message did not reach {}: {}", view.name, failure.error)
}

fn typed(hub: &Hub, agent: AgentId, text: &str) -> Result<(), String> {
    let view = running_ai(hub, agent)?;
    type_message(hub, &view, text).map_err(|failure| reached(&view, &failure))
}

fn stored<T>(hub: &Hub, agent: AgentId, edit: impl FnOnce(&mut Queue) -> Result<T, String>) -> Result<T, String> {
    let (done, queue) = hub.store().edit_queue(agent, edit)?;
    hub.set_queue(agent, queue);
    Ok(done)
}

fn edited<T>(hub: &Hub, agent: AgentId, edit: impl FnOnce(&mut Queue) -> Result<T, String>) -> Result<T, String> {
    running_ai(hub, agent)?;
    stored(hub, agent, edit)
}

pub fn send_next(hub: &Hub, agent: AgentId, id: Option<u64>) -> Result<(), String> {
    let _draining = hub.draining();
    let view = running_ai(hub, agent)?;
    let item = stored(hub, agent, |queue| queue.take_for_delivery(id, now_ms()))?;
    deliver(hub, agent, &view, item, false)
}

fn deliver(hub: &Hub, agent: AgentId, view: &AgentView, item: Queued, turn: bool) -> Result<(), String> {
    let Err(failure) = type_message(hub, view, &item.text) else { return Ok(()) };
    if !failure.typed {
        let _ = stored(hub, agent, |queue| {
            if item.unique {
                queue.forget_unique(&item.text, None);
            }
            queue.put_back(item);
            if turn {
                queue.reopen_turn();
            }
            Ok(())
        });
    }
    Err(reached(view, &failure))
}

pub fn drain(hub: &Hub, agent: AgentId, since: u64) -> Result<(), String> {
    if hub.sight(agent) != Some(Sight::Ended(since)) {
        return Ok(());
    }
    if !hub.drains_queues() || now_ms().saturating_sub(hub.input_at(agent)) < SETTLE_MS {
        return Err(RETRY.to_string());
    }
    let _draining = hub.draining();
    let view = running_ai(hub, agent)?;
    match stored(hub, agent, |queue| queue.take_for_turn(since))? {
        Some(item) => deliver(hub, agent, &view, item, true),
        None => Ok(()),
    }
}

fn sending(hub: &Arc<Hub>, reply: &Sender<Event>, send: impl FnOnce(&Hub) -> Result<(), String> + Send + 'static) {
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-queue-send", move || {
        if let Err(problem) = send(&hub) {
            notice(&reply, Tone::Warn, problem);
        }
    });
}

fn enqueue(hub: &Arc<Hub>, reply: &Sender<Event>, agent: AgentId, text: &str, now: bool) -> Result<(), String> {
    let text = clean(text)?;
    let view = running_ai(hub, agent)?;
    if now && !holds(&view) {
        sending(hub, reply, move |hub| typed(hub, agent, &text));
        return Ok(());
    }
    stored(hub, agent, |queue| queue.add(&text, now_ms()).map(|_| ()))
}

/// Enqueue once, retaining the usual immediate delivery for agents that do not hold messages.
pub(crate) fn enqueue_unique(hub: &Arc<Hub>, agent: AgentId, text: &str) -> Result<bool, String> {
    let text = clean(text)?;
    let view = running_ai(hub, agent)?;
    let holding = holds(&view);
    let at_ms = now_ms();
    let added = stored(hub, agent, |queue| queue.reserve_unique(&text, holding, at_ms))?;
    if !added {
        return Ok(false);
    }
    if !holding {
        // The receipt is persisted under the same cross-process lock as the duplicate check.
        // Confirm delivery before reporting success; clear only our reservation if nothing was typed.
        if let Err(failure) = type_message(hub, &view, &text) {
            if !failure.typed {
                stored(hub, agent, |queue| {
                    queue.forget_unique(&text, Some(at_ms));
                    Ok(())
                })?;
            }
            return Err(reached(&view, &failure));
        }
    }
    Ok(true)
}

pub fn handle(hub: &Arc<Hub>, message: PhoneMsg, reply: &Sender<Event>) {
    let done = match message {
        PhoneMsg::Enqueue { agent, text, now } => enqueue(hub, reply, agent, &text, now),
        PhoneMsg::QueueEdit { agent, id, text } => edited(hub, agent, |queue| queue.edit(id, &text)),
        PhoneMsg::QueueMove { agent, id, by } => edited(hub, agent, |queue| queue.shift(id, by)),
        PhoneMsg::QueueRemove { agent, id } => stored(hub, agent, |queue| queue.take(Some(id)).map(|_| ())),
        PhoneMsg::QueueSendNow { agent, id } => {
            sending(hub, reply, move |hub| send_next(hub, agent, Some(id)));
            Ok(())
        }
        _ => Ok(()),
    };
    if let Err(problem) = done {
        notice(reply, Tone::Warn, problem);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Home;
    use crate::store::Store;

    fn texts(queue: &Queue) -> Vec<&str> {
        queue.items().iter().map(|item| item.text.as_str()).collect()
    }

    fn filled() -> Queue {
        let mut queue = Queue::default();
        for text in ["one", "two", "three"] {
            queue.add(text, 1).unwrap();
        }
        queue
    }

    fn ids(queue: &Queue) -> Vec<u64> {
        queue.items().iter().map(|item| item.id).collect()
    }

    #[test]
    fn unique_delivery_reservations_are_persisted_expire_and_do_not_keep_queues_awake() {
        let (store, dir) = temp_store("unique-receipt");
        let id = agent_in(&store);
        assert!(store.edit_queue(id, |q| q.reserve_unique("review", false, 1_000)).unwrap().0);
        assert!(!store.any_queued(), "a receipt is not a waiting message and must not start a queue watcher");
        let other_process = Store::open(Home::at(&dir)).unwrap();
        assert!(!other_process.edit_queue(id, |q| q.reserve_unique("review", false, 1_001)).unwrap().0);
        assert!(
            other_process.edit_queue(id, |q| q.reserve_unique("review", false, 1_000 + UNIQUE_DELIVERY_MS)).unwrap().0
        );
        assert!(
            other_process
                .edit_queue(id, |q| q.reserve_unique("changed review", false, 1_001 + UNIQUE_DELIVERY_MS))
                .unwrap()
                .0
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unique_receipts_cover_interleaved_deliveries_and_the_queue_to_terminal_transition() {
        let mut queue = Queue::default();
        assert!(queue.reserve_unique("A", false, 1_000).unwrap());
        assert!(queue.reserve_unique("B", false, 1_001).unwrap());
        assert!(!queue.reserve_unique("A", false, 1_002).unwrap());
        assert!(queue.reserve_unique("later", true, 1_003).unwrap());
        let item = queue.take_for_delivery(None, 50_000).unwrap();
        assert!(item.unique);
        assert!(queue.is_empty());
        assert!(!queue.reserve_unique("later", false, 50_001).unwrap(), "a just-drained task is not typed twice");
        assert!(queue.reserve_unique("later", false, 50_000 + UNIQUE_DELIVERY_MS).unwrap());
    }

    #[test]
    fn recent_unique_receipts_are_bounded_without_evicting_active_receipts() {
        let mut queue = Queue::default();
        for index in 0..MAX_UNIQUE_RECEIPTS {
            assert!(queue.reserve_unique(&format!("review-{index}"), false, 1_000).unwrap());
        }
        assert!(queue.reserve_unique("extra", false, 1_001).is_err());
        assert!(!queue.reserve_unique("review-0", false, 1_002).unwrap());
        assert!(queue.reserve_unique("extra", false, 1_000 + UNIQUE_DELIVERY_MS).unwrap());
        assert_eq!(queue.recent_unique.len(), 1);
    }

    #[test]
    fn concurrent_unique_reservations_share_the_store_lock() {
        let (store, dir) = temp_store("unique-concurrent");
        let id = agent_in(&store);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let store = Store::open(Home::at(&dir)).unwrap();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    store.edit_queue(id, |q| q.reserve_unique("same review", false, 1_000)).unwrap().0
                })
            })
            .collect();
        assert_eq!(workers.into_iter().map(|w| usize::from(w.join().unwrap())).sum::<usize>(), 1);
        assert!(store.read_queue(id).unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn messages_queue_in_order_with_ids_that_are_never_reused() {
        let mut queue = filled();
        assert_eq!(texts(&queue), ["one", "two", "three"]);
        let [first, second, third] = ids(&queue)[..] else { panic!("three messages") };
        assert!(first < second && second < third);
        queue.take(Some(third)).unwrap();
        assert!(queue.add("four", 2).unwrap() > third, "a removed id does not come back");
    }

    #[test]
    fn a_message_is_trimmed_and_must_say_something_within_bounds() {
        let mut queue = Queue::default();
        queue.add("  fix it \n", 1).unwrap();
        assert_eq!(texts(&queue), ["fix it"]);
        assert_eq!(queue.add("  \n ", 1).unwrap_err(), EMPTY);
        assert!(queue.add(&"x".repeat(MAX_QUEUED_CHARS + 1), 1).is_err());
        assert!(queue.add(&"x".repeat(MAX_QUEUED_CHARS), 1).is_ok());
        while queue.items().len() < MAX_QUEUED {
            queue.add("more", 1).unwrap();
        }
        assert!(queue.add("one too many", 1).is_err());
        assert_eq!(queue.items().len(), MAX_QUEUED);
    }

    #[test]
    fn a_message_can_be_edited_but_not_into_nothing() {
        let mut queue = filled();
        let second = ids(&queue)[1];
        queue.edit(second, " twice ").unwrap();
        assert_eq!(texts(&queue), ["one", "twice", "three"]);
        assert!(queue.edit(second, "  ").is_err());
        assert_eq!(texts(&queue), ["one", "twice", "three"]);
        assert_eq!(queue.edit(99, "x").unwrap_err(), GONE);
    }

    #[test]
    fn a_message_moves_up_and_down_and_stops_at_the_ends() {
        let mut queue = filled();
        let [first, second, third] = ids(&queue)[..] else { panic!("three messages") };
        queue.shift(third, -1).unwrap();
        assert_eq!(texts(&queue), ["one", "three", "two"]);
        queue.shift(first, -1).unwrap();
        assert_eq!(texts(&queue), ["one", "three", "two"]);
        queue.shift(first, 1).unwrap();
        assert_eq!(texts(&queue), ["three", "one", "two"]);
        queue.shift(second, 5).unwrap();
        assert_eq!(texts(&queue), ["three", "one", "two"]);
        queue.shift(second, -9).unwrap();
        assert_eq!(texts(&queue), ["two", "three", "one"]);
        assert!(queue.shift(99, 1).is_err());
    }

    #[test]
    fn taking_the_next_message_or_a_chosen_one_removes_it_and_a_failed_send_puts_it_back_first() {
        let mut queue = filled();
        let third = ids(&queue)[2];
        assert_eq!(queue.take(Some(third)).unwrap().text, "three");
        let next = queue.take(None).unwrap();
        assert_eq!(next.text, "one");
        assert_eq!(texts(&queue), ["two"]);
        queue.put_back(next);
        assert_eq!(texts(&queue), ["one", "two"]);
        assert!(queue.take(Some(third)).is_err());
        queue.take(None).unwrap();
        queue.take(None).unwrap();
        assert!(queue.take(None).is_err());
        assert!(queue.is_empty());
    }

    #[test]
    fn only_a_settled_end_of_turn_that_was_not_drained_yet_is_due() {
        let now = 100_000;
        let ended = now - SETTLE_MS;
        assert_eq!(due(Sight::Ended(ended), now, None, true, 0), Some(ended));
        assert_eq!(due(Sight::Ended(ended), now, Some(ended), true, 0), None, "once per end of turn");
        assert_eq!(due(Sight::Ended(ended), now, Some(ended - 1), true, 0), Some(ended), "a later end is a new one");
        assert_eq!(due(Sight::Ended(ended + 1), now, None, true, 0), None, "it has only just stopped");
        assert_eq!(due(Sight::Ended(ended), now, None, false, 0), None, "nothing is queued");
        for sight in [Sight::Unknown, Sight::Other, Sight::Paused(ended)] {
            assert_eq!(due(sight, now, None, true, 0), None, "{sight:?}");
        }
    }

    #[test]
    fn nothing_is_due_while_the_user_is_typing() {
        let now = 100_000;
        let ended = now - 60_000;
        assert_eq!(due(Sight::Ended(ended), now, None, true, now - 200), None, "a draft in progress");
        assert_eq!(due(Sight::Ended(ended), now, None, true, now - SETTLE_MS + 1), None);
        assert_eq!(due(Sight::Ended(ended), now, None, true, now - SETTLE_MS), Some(ended));
        assert_eq!(due(Sight::Ended(ended), now, None, true, ended - 1), Some(ended), "typed before the turn ended");
    }

    fn temp_store(tag: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("orkai-queue-{tag}-{}-{}", std::process::id(), now_ms()));
        (Store::open(Home::at(&dir)).unwrap(), dir)
    }

    fn agent_in(store: &Store) -> AgentId {
        use crate::model::{AgentKind, NewAgent};
        let draft = NewAgent {
            session: "default".into(),
            name: "a".into(),
            kind: AgentKind::Claude,
            cwd: ".".into(),
            task: String::new(),
        };
        store.create_agent(draft).unwrap().id
    }

    #[test]
    fn the_queue_survives_reopening_the_store_and_an_empty_one_leaves_no_file() {
        let (store, dir) = temp_store("persist");
        let id = agent_in(&store);
        assert!(store.read_queue(id).unwrap().is_empty());
        assert!(!store.any_queued());
        store.edit_queue(id, |queue| queue.add("after the tests", 7).map(|_| ())).unwrap();
        store.edit_queue(id, |queue| queue.add("then push", 8).map(|_| ())).unwrap();
        assert!(store.any_queued());
        let reopened = Store::open(Home::at(&dir)).unwrap();
        let queue = reopened.read_queue(id).unwrap();
        assert_eq!(texts(&queue), ["after the tests", "then push"]);
        assert_eq!(queue.items()[0].at_ms, 7);
        let (first, left) = reopened.edit_queue(id, |queue| queue.take(None)).unwrap();
        assert_eq!(first.text, "after the tests");
        assert_eq!(texts(&left), ["then push"]);
        reopened.edit_queue(id, |queue| queue.take(None)).unwrap();
        assert!(!reopened.any_queued());
        assert!(!reopened.home().queue_file(id).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_edit_changes_nothing_on_disk() {
        let (store, dir) = temp_store("refused");
        let id = agent_in(&store);
        store.edit_queue(id, |queue| queue.add("keep me", 1).map(|_| ())).unwrap();
        assert!(store.edit_queue(id, |queue| queue.edit(99, "x")).is_err());
        assert!(store.edit_queue(id, |queue| queue.add(" ", 1).map(|_| ())).is_err());
        assert_eq!(texts(&store.read_queue(id).unwrap()), ["keep me"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_queue_file_that_is_missing_fields_still_reads() {
        let (store, dir) = temp_store("old");
        let id = agent_in(&store);
        std::fs::write(store.home().queue_file(id), r#"{"items":[{"id":3,"text":"hi","atMs":1}]}"#).unwrap();
        let mut queue = store.read_queue(id).unwrap();
        assert_eq!(queue.add("next", 2).unwrap(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_turn_end_marker_lets_one_message_out_per_end_of_turn_and_survives_the_file() {
        let (store, dir) = temp_store("turn");
        let id = agent_in(&store);
        for text in ["one", "two", "three"] {
            store.edit_queue(id, |queue| queue.add(text, 1).map(|_| ())).unwrap();
        }
        let first = store.edit_queue(id, |queue| queue.take_for_turn(5)).unwrap().0;
        assert_eq!(first.unwrap().text, "one");
        let again = store.edit_queue(id, |queue| queue.take_for_turn(5)).unwrap().0;
        assert!(again.is_none(), "the same end of turn gives nothing more, even to another process");
        assert_eq!(texts(&store.read_queue(id).unwrap()), ["two", "three"]);
        let next = store.edit_queue(id, |queue| queue.take_for_turn(6)).unwrap().0;
        assert_eq!(next.unwrap().text, "two", "a later end of turn is a new one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopening_a_turn_lets_a_failed_send_be_tried_again() {
        let mut queue = filled();
        let item = queue.take_for_turn(5).unwrap().unwrap();
        assert!(queue.take_for_turn(5).unwrap().is_none());
        queue.put_back(item);
        queue.reopen_turn();
        assert_eq!(queue.take_for_turn(5).unwrap().unwrap().text, "one");
    }
}
