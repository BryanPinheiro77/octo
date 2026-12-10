use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use crate::botchat::{self, Author, Status};
use crate::call::result_label;
use crate::channels::{self, Contact, Linked, Telegram};
use crate::handoff::mask_secrets;
use crate::model::AgentId;
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::pwa::hub::Hub;
use crate::routines::{RunResult, RunTrigger};
use crate::telegram::{self, Api, Callback, Failure, MAX_INCOMING_CHARS, Message, User};
use crate::util::{lock, now_ms, random_bytes, to_hex};
use crate::vault::{self, Vault};

pub const LONG_POLL_SECS: u64 = 25;
const TAKEOVER_EVERY: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(500);
const MAX_BACKOFF_SECS: u64 = 60;
const MAX_BACKOFF_STEPS: u32 = 6;
const RATE_WINDOW_MS: u64 = 60_000;
const MAX_PER_MINUTE: usize = 20;
const NOTICE_EVERY_MS: u64 = 10 * 60_000;
const MAX_NOTICED: usize = 1_000;
const MAX_ASKS: usize = 100;
const MAX_PENDING_CHARS: usize = 300;
const MAX_WATCHES: usize = 100;
const TURN_WATCH_MS: u64 = botchat::TURN_LIMIT_MS + 60_000;
const RUN_WATCH_MS: u64 = 6 * 60 * 60_000;
const ASK_ID_BYTES: usize = 4;
const APPROVE: &str = "a";
const DENY: &str = "d";

const HELP: &str = "Octo on Telegram\n\nSend a message to talk to the default bot.\n/bot <name> <message> - talk to \
                    another bot\n/run <name> - run a bot now\n/status - list the bots and what waits for you\n/help - \
                    this text";
const PRIVATE: &str = "This bot is private.";
const LINKED: &str = "Linked. You can now talk to your Octo bots here. Send /help to see how.";
const ALREADY_LINKED: &str = "You are already linked.";
const BAD_CODE: &str = "That code is not valid or has expired.";
const SLOW_DOWN: &str = "Too many messages; wait a minute.";
const TOO_LONG: &str = "That message is too long; send up to 4000 characters.";
const UNKNOWN_COMMAND: &str = "I do not know that command. Send /help.";
const NO_DEFAULT: &str = "No default bot is set. Run octo channel telegram default-bot <id> on your computer.";
const NO_BOT: &str = "No bot has that name. /status lists them.";
const USAGE_BOT: &str = "Use /bot <name> <message>.";
const USAGE_RUN: &str = "Use /run <name>.";
const NO_BOTS: &str = "There are no bots yet.";
const NO_LONGER_WAITING: &str = "This request is no longer waiting.";
const BOT_GONE: &str = "That bot no longer exists.";
const NOT_UNDERSTOOD: &str = "I did not understand that button.";
const APPROVED: &str = "Approved.";
const DENIED: &str = "Denied.";
const TOKEN_MISSING: &str = "the bot token is missing; set it again with octo channel telegram set-token";
const TOKEN_UNREADABLE: &str = "the secret store could not be read";

fn approval_text(name: &str, pending: &str) -> String {
    let lines: Vec<&str> = pending.lines().map(str::trim_end).collect();
    let masked = mask_secrets(&lines).join("\n");
    let masked = masked.trim();
    if masked.is_empty() {
        return format!("{name} is waiting for your approval.");
    }
    let mut shown: String = masked.chars().take(MAX_PENDING_CHARS).collect();
    if masked.chars().count() > MAX_PENDING_CHARS {
        shown.push('…');
    }
    format!("{name} is waiting for your approval.\n\n{shown}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotLine {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    pub running: bool,
    pub waiting: Option<AgentId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunLine {
    pub at: u64,
    pub trigger: Option<RunTrigger>,
    pub result: RunResult,
    pub text: String,
}

pub trait Desk: Send + Sync {
    fn alive(&self) -> bool;
    fn bots(&self) -> Vec<BotLine>;
    fn say(&self, bot: u64, text: &str) -> Result<(), String>;
    fn latest(&self, bot: u64) -> Option<botchat::Message>;
    fn run(&self, bot: u64) -> Result<(), String>;
    fn last_run(&self, bot: u64) -> Option<RunLine>;
    fn answer(&self, bot: u64, allow: bool) -> Result<(), String>;
    fn pending(&self, agent: AgentId) -> String;
}

pub struct HubDesk(Weak<Hub>);

impl HubDesk {
    fn hub(&self) -> Result<Arc<Hub>, String> {
        self.0.upgrade().ok_or_else(|| "Octo is closing".to_string())
    }
}

impl Desk for HubDesk {
    fn alive(&self) -> bool {
        self.0.strong_count() > 0
    }

    fn bots(&self) -> Vec<BotLine> {
        let Ok(hub) = self.hub() else { return Vec::new() };
        let bots = hub.bots();
        bots.bots()
            .iter()
            .map(|bot| BotLine {
                id: bot.id,
                name: bot.name.clone(),
                enabled: bot.enabled,
                running: bot.running(),
                waiting: hub.waiting_agent(bot),
            })
            .collect()
    }

    fn say(&self, bot: u64, text: &str) -> Result<(), String> {
        self.hub()?.say_to_bot(bot, text)
    }

    fn latest(&self, bot: u64) -> Option<botchat::Message> {
        self.hub().ok()?.bot_chat(bot, Some(1)).ok()?.pop()
    }

    fn run(&self, bot: u64) -> Result<(), String> {
        self.hub()?.run_bot_telegram(bot)
    }

    fn last_run(&self, bot: u64) -> Option<RunLine> {
        let bots = self.hub().ok()?.bots();
        let run = bots.find(bot)?.history.first()?.clone();
        let text = if run.summary.is_empty() { run.note } else { run.summary };
        Some(RunLine { at: run.at, trigger: run.trigger, result: run.result, text })
    }

    fn answer(&self, bot: u64, allow: bool) -> Result<(), String> {
        self.hub()?.answer_bot(bot, allow)
    }

    fn pending(&self, agent: AgentId) -> String {
        self.hub().map(|hub| hub.pending_request(agent)).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Task {
    Turn,
    Run,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Watch {
    chat: i64,
    bot: u64,
    name: String,
    task: Task,
    started: u64,
}

#[derive(Clone, Debug)]
struct Ask {
    id: String,
    bot: u64,
    agent: AgentId,
}

#[derive(Debug, PartialEq, Eq)]
enum Rate {
    Fine,
    Warn,
    Drop,
}

enum Settled {
    Waiting,
    Forget,
    Tell(String),
}

#[derive(Default)]
struct State {
    api: Option<(u64, Arc<Api>)>,
    failures: u32,
    hits: HashMap<i64, VecDeque<u64>>,
    told: HashMap<i64, u64>,
    watches: Vec<Watch>,
    asks: VecDeque<Ask>,
    announced: HashSet<(u64, AgentId)>,
}

pub struct Service<D: Desk> {
    desk: D,
    home: Home,
    base: String,
    wait: u64,
    open: fn(&Home) -> io::Result<Vault>,
    state: Mutex<State>,
}

fn link_code(text: &str) -> Option<&str> {
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (word.split('@').next()?.eq_ignore_ascii_case("/link")).then(|| rest.trim())
}

fn pick<'a>(bots: &'a [BotLine], text: &'a str) -> Option<(&'a BotLine, &'a str)> {
    let mut ordered: Vec<&BotLine> = bots.iter().collect();
    ordered.sort_by_key(|bot| std::cmp::Reverse(bot.name.len()));
    ordered.into_iter().find_map(|bot| {
        let head = text.get(..bot.name.len())?;
        let rest = &text[bot.name.len()..];
        (head.eq_ignore_ascii_case(&bot.name) && (rest.is_empty() || rest.starts_with(char::is_whitespace)))
            .then(|| (bot, rest.trim()))
    })
}

fn describe(bot: &BotLine) -> String {
    let state = if bot.waiting.is_some() {
        "waiting for your approval"
    } else if !bot.enabled {
        "paused"
    } else if bot.running {
        "running"
    } else {
        "idle"
    };
    format!("#{} {}: {state}", bot.id, bot.name)
}

fn button_data(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

fn answer_of(data: &str) -> Option<(bool, &str)> {
    let (kind, id) = data.split_once(':')?;
    match kind {
        APPROVE => Some((true, id)),
        DENY => Some((false, id)),
        _ => None,
    }
}

impl<D: Desk> Service<D> {
    pub fn new(desk: D, home: Home, base: String, wait: u64, open: fn(&Home) -> io::Result<Vault>) -> Self {
        Self { desk, home, base, wait, open, state: Mutex::new(State::default()) }
    }

    fn config(&self) -> Telegram {
        channels::load(&self.home).telegram
    }

    fn note(&self, problem: &str) {
        let _ = channels::edit(&self.home, |channels| {
            if channels.telegram.enabled && channels.telegram.problem != problem {
                channels.telegram.problem = problem.to_string();
            }
            Ok(())
        });
    }

    fn api(&self, config: &Telegram) -> Option<Arc<Api>> {
        if let Some((revision, api)) = &lock(&self.state).api
            && *revision == config.revision
        {
            return Some(Arc::clone(api));
        }
        let token = match (self.open)(&self.home).and_then(|vault| vault.get(vault::TELEGRAM_TOKEN)) {
            Ok(Some(token)) => token,
            Ok(None) => {
                self.note(TOKEN_MISSING);
                return None;
            }
            Err(_) => {
                self.note(TOKEN_UNREADABLE);
                return None;
            }
        };
        let api = Arc::new(Api::new(&self.base, token));
        lock(&self.state).api = Some((config.revision, Arc::clone(&api)));
        Some(api)
    }

    pub fn poll(&self) -> Duration {
        let config = self.config();
        if !config.enabled {
            return IDLE;
        }
        let Some(api) = self.api(&config) else { return IDLE };
        match api.get_updates(config.offset, self.wait) {
            Ok(batch) => {
                self.recovered(&config);
                let quiet = batch.updates.is_empty();
                self.handle(&api, batch);
                if quiet { QUIET } else { Duration::ZERO }
            }
            Err(failure) => self.failed(&failure),
        }
    }

    fn recovered(&self, config: &Telegram) {
        let was_failing = std::mem::take(&mut lock(&self.state).failures) > 0;
        if was_failing || !config.problem.is_empty() {
            self.note("");
        }
    }

    fn failed(&self, failure: &Failure) -> Duration {
        self.note(&failure.to_string());
        if let Failure::Limited(seconds) = failure {
            return Duration::from_secs(*seconds);
        }
        let mut state = lock(&self.state);
        state.failures = (state.failures + 1).min(MAX_BACKOFF_STEPS);
        Duration::from_secs((1u64 << state.failures).min(MAX_BACKOFF_SECS))
    }

    fn handle(&self, api: &Api, batch: telegram::Batch) {
        for update in batch.updates {
            self.advance(update.update_id);
            if let Some(message) = update.message {
                self.message(api, message);
            } else if let Some(callback) = update.callback_query {
                self.callback(api, callback);
            }
        }
        if let Some(last) = batch.last {
            self.advance(last);
        }
    }

    fn advance(&self, last: i64) {
        let _ = channels::edit(&self.home, |channels| {
            if channels.telegram.enabled && last >= channels.telegram.offset {
                channels.telegram.offset = last + 1;
            }
            Ok(())
        });
    }

    fn say(&self, api: &Api, chat: i64, text: &str) -> bool {
        api.send_message(chat, text, &[]).is_ok()
    }

    fn rate(&self, who: i64, now: u64) -> Rate {
        let mut state = lock(&self.state);
        state.hits.retain(|_, hits| hits.back().is_some_and(|last| now.saturating_sub(*last) < RATE_WINDOW_MS));
        let hits = state.hits.entry(who).or_default();
        while hits.front().is_some_and(|first| now.saturating_sub(*first) >= RATE_WINDOW_MS) {
            hits.pop_front();
        }
        if hits.len() > MAX_PER_MINUTE {
            return Rate::Drop;
        }
        hits.push_back(now);
        if hits.len() > MAX_PER_MINUTE { Rate::Warn } else { Rate::Fine }
    }

    fn message(&self, api: &Api, message: Message) {
        if message.chat.kind != "private" {
            return;
        }
        let Some(user) = message.from else { return };
        let Some(text) = message.text.as_deref().map(str::trim).filter(|text| !text.is_empty()) else { return };
        if user.id != message.chat.id {
            return;
        }
        let config = self.config();
        if let Some(code) = link_code(text) {
            return self.link(api, &user, code);
        }
        if config.contact(user.id).is_none() {
            return self.private(api, user.id);
        }
        match self.rate(user.id, now_ms()) {
            Rate::Fine => {}
            Rate::Warn => {
                self.say(api, user.id, SLOW_DOWN);
                return;
            }
            Rate::Drop => return,
        }
        if text.chars().count() > MAX_INCOMING_CHARS {
            self.say(api, user.id, TOO_LONG);
            return;
        }
        self.route(api, &config, user.id, text);
    }

    fn private(&self, api: &Api, who: i64) {
        let now = now_ms();
        {
            let mut state = lock(&self.state);
            if state.told.len() >= MAX_NOTICED {
                state.told.clear();
            }
            if state.told.get(&who).is_some_and(|at| now.saturating_sub(*at) < NOTICE_EVERY_MS) {
                return;
            }
            state.told.insert(who, now);
        }
        self.say(api, who, PRIVATE);
    }

    fn link(&self, api: &Api, user: &User, code: &str) {
        let who = Contact { id: user.id, name: user.display() };
        let now = now_ms();
        let outcome = channels::edit(&self.home, |channels| Ok(channels.telegram.claim_link(code, who, now)));
        let reply = match outcome {
            Ok((_, Linked::Yes)) => LINKED,
            Ok((_, Linked::Already)) => ALREADY_LINKED,
            _ => BAD_CODE,
        };
        self.say(api, user.id, reply);
    }

    fn route(&self, api: &Api, config: &Telegram, chat: i64, text: &str) {
        let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let rest = rest.trim();
        let command = word.split('@').next().unwrap_or(word).to_ascii_lowercase();
        match command.as_str() {
            "/start" | "/help" => {
                self.say(api, chat, HELP);
            }
            "/status" => self.status(api, chat),
            "/run" => self.run(api, chat, rest),
            "/bot" => self.bot(api, chat, rest),
            _ if command.starts_with('/') => {
                self.say(api, chat, UNKNOWN_COMMAND);
            }
            _ => match config.default_bot {
                Some(bot) => self.talk(api, chat, bot, text),
                None => {
                    self.say(api, chat, NO_DEFAULT);
                }
            },
        }
    }

    fn status(&self, api: &Api, chat: i64) {
        let bots = self.desk.bots();
        let text = if bots.is_empty() {
            NO_BOTS.to_string()
        } else {
            bots.iter().map(describe).collect::<Vec<_>>().join("\n")
        };
        self.say(api, chat, &text);
    }

    fn bot(&self, api: &Api, chat: i64, rest: &str) {
        let bots = self.desk.bots();
        match pick(&bots, rest) {
            Some((bot, text)) if !text.is_empty() => self.talk(api, chat, bot.id, text),
            Some(_) => {
                self.say(api, chat, USAGE_BOT);
            }
            None => {
                self.say(api, chat, if rest.is_empty() { USAGE_BOT } else { NO_BOT });
            }
        }
    }

    fn run(&self, api: &Api, chat: i64, rest: &str) {
        let bots = self.desk.bots();
        let Some((bot, _)) = pick(&bots, rest).filter(|(_, extra)| extra.is_empty()) else {
            self.say(api, chat, if rest.is_empty() { USAGE_RUN } else { NO_BOT });
            return;
        };
        let started = now_ms();
        match self.desk.run(bot.id) {
            Ok(()) => {
                self.say(api, chat, &format!("{} started. I will tell you when it ends.", bot.name));
                self.watch(Watch { chat, bot: bot.id, name: bot.name.clone(), task: Task::Run, started });
            }
            Err(problem) => {
                self.say(api, chat, &problem);
            }
        }
    }

    fn talk(&self, api: &Api, chat: i64, bot: u64, text: &str) {
        let started = now_ms();
        match self.desk.say(bot, text) {
            Ok(()) => {
                let name = self.desk.bots().into_iter().find(|line| line.id == bot).map(|line| line.name);
                self.watch(Watch { chat, bot, name: name.unwrap_or_default(), task: Task::Turn, started });
            }
            Err(problem) => {
                self.say(api, chat, &problem);
            }
        }
    }

    fn watch(&self, watch: Watch) {
        let mut state = lock(&self.state);
        state.watches.retain(|known| !(known.chat == watch.chat && known.bot == watch.bot && known.task == watch.task));
        if state.watches.len() >= MAX_WATCHES {
            state.watches.remove(0);
        }
        state.watches.push(watch);
    }

    pub fn tick(&self) {
        let config = self.config();
        if !config.enabled {
            let mut state = lock(&self.state);
            state.watches.clear();
            state.asks.clear();
            state.announced.clear();
            return;
        }
        let Some(api) = self.api(&config) else { return };
        self.finished(&api);
        self.approvals(&api, &config);
    }

    fn settled(&self, watch: &Watch, now: u64) -> Settled {
        let limit = if watch.task == Task::Turn { TURN_WATCH_MS } else { RUN_WATCH_MS };
        let overdue = now.saturating_sub(watch.started) > limit;
        let waiting = if overdue { Settled::Forget } else { Settled::Waiting };
        match watch.task {
            Task::Turn => match self.desk.latest(watch.bot) {
                None => Settled::Tell(BOT_GONE.to_string()),
                Some(message) if message.author == Author::Bot && message.at >= watch.started => match message.status {
                    Status::Done => Settled::Tell(message.text),
                    Status::Failed => Settled::Tell(format!("The bot could not answer: {}", message.text)),
                    Status::Thinking => waiting,
                },
                Some(_) => waiting,
            },
            Task::Run => match self.desk.last_run(watch.bot) {
                None => Settled::Tell(BOT_GONE.to_string()),
                Some(run) if run.trigger == Some(RunTrigger::Telegram) && run.at >= watch.started => {
                    if run.result == RunResult::Running {
                        return waiting;
                    }
                    let detail = if run.text.is_empty() { String::new() } else { format!("\n{}", run.text) };
                    Settled::Tell(format!("{}: {}{detail}", watch.name, result_label(run.result)))
                }
                Some(_) => waiting,
            },
        }
    }

    fn finished(&self, api: &Api) {
        let watches = lock(&self.state).watches.clone();
        let now = now_ms();
        for watch in watches {
            let done = match self.settled(&watch, now) {
                Settled::Waiting => false,
                Settled::Forget => true,
                Settled::Tell(text) => self.say(api, watch.chat, &text),
            };
            if done {
                lock(&self.state).watches.retain(|known| *known != watch);
            }
        }
    }

    fn approvals(&self, api: &Api, config: &Telegram) {
        let chats: HashMap<u64, Vec<i64>> = {
            let state = lock(&self.state);
            let mut chats: HashMap<u64, Vec<i64>> = HashMap::new();
            for watch in &state.watches {
                chats.entry(watch.bot).or_default().push(watch.chat);
            }
            chats
        };
        if chats.is_empty() && !config.approvals {
            return;
        }
        let waiting: Vec<(BotLine, AgentId)> =
            self.desk.bots().into_iter().filter_map(|bot| bot.waiting.map(|agent| (bot, agent))).collect();
        {
            let mut state = lock(&self.state);
            state.announced.retain(|(bot, agent)| waiting.iter().any(|(line, at)| line.id == *bot && at == agent));
            state.asks.retain(|ask| waiting.iter().any(|(line, at)| line.id == ask.bot && *at == ask.agent));
        }
        for (bot, agent) in waiting {
            if lock(&self.state).announced.contains(&(bot.id, agent)) {
                continue;
            }
            let mut targets: Vec<i64> = if config.approvals {
                config.contacts.iter().map(|contact| contact.id).collect()
            } else {
                chats.get(&bot.id).cloned().unwrap_or_default()
            };
            targets.sort_unstable();
            targets.dedup();
            if targets.is_empty() {
                continue;
            }
            let Ok(bytes) = random_bytes::<ASK_ID_BYTES>() else { continue };
            let id = to_hex(&bytes);
            let buttons = [("Approve", button_data(APPROVE, &id)), ("Deny", button_data(DENY, &id))];
            let text = approval_text(&bot.name, &self.desk.pending(agent));
            let sent = targets.iter().filter(|chat| api.send_message(**chat, &text, &buttons).is_ok()).count();
            if sent > 0 {
                let mut state = lock(&self.state);
                state.announced.insert((bot.id, agent));
                if state.asks.len() >= MAX_ASKS {
                    state.asks.pop_front();
                }
                state.asks.push_back(Ask { id, bot: bot.id, agent });
            }
        }
    }

    fn callback(&self, api: &Api, callback: Callback) {
        if self.config().contact(callback.from.id).is_none() {
            return;
        }
        let reply = |text: &str| {
            let _ = api.answer_callback(&callback.id, text);
        };
        let Some((allow, id)) = callback.data.as_deref().and_then(answer_of) else {
            return reply(NOT_UNDERSTOOD);
        };
        let ask = lock(&self.state).asks.iter().find(|ask| ask.id == id).cloned();
        let current =
            ask.filter(|ask| self.desk.bots().iter().any(|bot| bot.id == ask.bot && bot.waiting == Some(ask.agent)));
        let Some(ask) = current else { return reply(NO_LONGER_WAITING) };
        match self.desk.answer(ask.bot, allow) {
            Ok(()) => {
                lock(&self.state).asks.retain(|known| known.id != ask.id);
                reply(if allow { APPROVED } else { DENIED });
                if let Some(message) = &callback.message {
                    let _ = api.clear_buttons(message.chat.id, message.message_id);
                }
            }
            Err(problem) => reply(&problem),
        }
    }
}

fn run(service: Arc<Service<HubDesk>>) {
    let ticker = Arc::clone(&service);
    let _ = thread::Builder::new().name("octo-telegram-tick".into()).spawn(move || {
        while ticker.desk.alive() {
            ticker.tick();
            thread::sleep(TICK);
        }
    });
    while service.desk.alive() {
        thread::sleep(service.poll());
    }
}

pub fn start(hub: &Arc<Hub>) {
    start_with(hub, telegram::api_base(), Vault::open);
}

fn start_with(hub: &Arc<Hub>, base: String, open: fn(&Home) -> io::Result<Vault>) {
    let desk = HubDesk(Arc::downgrade(hub));
    let home = hub.store().home().clone();
    let _ = thread::Builder::new().name("octo-telegram-poll".into()).spawn(move || {
        while desk.alive() {
            let Ok(_held) = relay::hold_telegram(&home) else {
                thread::sleep(TAKEOVER_EVERY);
                continue;
            };
            let service = Service::new(desk, home, base, LONG_POLL_SECS, open);
            return run(Arc::new(service));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telegram::fake::Fake;
    use crate::vault::{Preference, Secret};
    use serde_json::json;
    use std::time::Instant;

    const TOKEN: &str = "123456:abcdefghijklmnopqrstuvwxyz_-0123";
    const ANA: i64 = 5;
    const STRANGER: i64 = 77;

    #[derive(Default)]
    struct Script {
        bots: Vec<BotLine>,
        said: Vec<(u64, String)>,
        say_error: Option<String>,
        latest: Option<botchat::Message>,
        runs: Vec<u64>,
        run_error: Option<String>,
        last_run: Option<RunLine>,
        answered: Vec<(u64, bool)>,
        pending: String,
        home: Option<Home>,
        offsets_when_said: Vec<i64>,
    }

    #[derive(Default)]
    struct FakeDesk(Mutex<Script>);

    impl Desk for Arc<FakeDesk> {
        fn alive(&self) -> bool {
            true
        }

        fn bots(&self) -> Vec<BotLine> {
            lock(&self.0).bots.clone()
        }

        fn say(&self, bot: u64, text: &str) -> Result<(), String> {
            let mut script = lock(&self.0);
            if let Some(problem) = &script.say_error {
                return Err(problem.clone());
            }
            script.said.push((bot, text.to_string()));
            let offset = script.home.as_ref().map(|home| channels::load(home).telegram.offset);
            script.offsets_when_said.extend(offset);
            Ok(())
        }

        fn latest(&self, _bot: u64) -> Option<botchat::Message> {
            lock(&self.0).latest.clone()
        }

        fn run(&self, bot: u64) -> Result<(), String> {
            let mut script = lock(&self.0);
            if let Some(problem) = &script.run_error {
                return Err(problem.clone());
            }
            script.runs.push(bot);
            Ok(())
        }

        fn last_run(&self, _bot: u64) -> Option<RunLine> {
            lock(&self.0).last_run.clone()
        }

        fn answer(&self, bot: u64, allow: bool) -> Result<(), String> {
            lock(&self.0).answered.push((bot, allow));
            Ok(())
        }

        fn pending(&self, _agent: AgentId) -> String {
            lock(&self.0).pending.clone()
        }
    }

    fn line(id: u64, name: &str) -> BotLine {
        BotLine { id, name: name.into(), enabled: true, running: false, waiting: None }
    }

    fn reply(text: &str, status: Status, at: u64) -> botchat::Message {
        botchat::Message { id: 2, at, author: Author::Bot, text: text.into(), status, cost: None }
    }

    fn open_file_vault(home: &Home) -> io::Result<Vault> {
        Vault::open_as(home, "OctoTest", Preference::File)
    }

    struct Fixture {
        dir: std::path::PathBuf,
        home: Home,
        fake: Fake,
        desk: Arc<FakeDesk>,
        service: Service<Arc<FakeDesk>>,
        update: i64,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("orkai-telegram-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(dir.join("home"));
        home.ensure().unwrap();
        open_file_vault(&home).unwrap().set(vault::TELEGRAM_TOKEN, &Secret::new(TOKEN)).unwrap();
        channels::edit(&home, |channels| {
            channels.telegram.enabled = true;
            channels.telegram.revision = 1;
            channels.telegram.default_bot = Some(1);
            channels.telegram.contacts = vec![Contact { id: ANA, name: "Ana".into() }];
            Ok(())
        })
        .unwrap();
        let fake = Fake::start(TOKEN);
        let desk = Arc::new(FakeDesk::default());
        lock(&desk.0).bots = vec![line(1, "Helper"), line(2, "Code Reviewer")];
        let service = Service::new(Arc::clone(&desk), home.clone(), fake.base(), 0, open_file_vault);
        Fixture { dir, home, fake, desk, service, update: 0 }
    }

    impl Fixture {
        fn write(&mut self, from: i64, text: &str) {
            self.update += 1;
            self.fake.push_text(self.update, from, "Someone", text);
        }

        fn script(&self) -> std::sync::MutexGuard<'_, Script> {
            lock(&self.desk.0)
        }

        fn texts(&self) -> Vec<(i64, String)> {
            self.fake.texts()
        }

        fn config(&self) -> Telegram {
            channels::load(&self.home).telegram
        }
    }

    #[test]
    fn a_message_from_a_contact_goes_to_the_default_bot_and_its_answer_comes_back_once() {
        let mut fx = fixture("talk");
        fx.write(ANA, "  hello there  ");
        assert_eq!(fx.service.poll(), Duration::ZERO);
        assert_eq!(fx.script().said, [(1, "hello there".to_string())]);
        assert_eq!(fx.config().offset, 2, "what was read is not read again");
        fx.script().latest = Some(reply("", Status::Thinking, now_ms() + 10));
        fx.service.tick();
        assert!(fx.texts().is_empty(), "nothing is sent while the bot is thinking");
        fx.script().latest = Some(reply("hi Ana", Status::Done, now_ms() + 10));
        fx.service.tick();
        fx.service.tick();
        assert_eq!(fx.texts(), [(ANA, "hi Ana".to_string())]);
        assert_eq!(fx.service.poll(), QUIET, "an empty batch waits a moment");
        assert_eq!(fx.script().said.len(), 1);
    }

    #[test]
    fn an_answer_from_before_the_message_is_not_taken_for_its_reply_and_a_failure_is_told() {
        let mut fx = fixture("stale");
        fx.write(ANA, "again");
        fx.service.poll();
        fx.script().latest = Some(reply("old answer", Status::Done, 1));
        fx.service.tick();
        assert!(fx.texts().is_empty());
        fx.script().latest = Some(reply("the bot's agent stopped before it answered", Status::Failed, now_ms() + 10));
        fx.service.tick();
        assert_eq!(
            fx.texts(),
            [(ANA, "The bot could not answer: the bot's agent stopped before it answered".to_string())]
        );
    }

    #[test]
    fn a_refused_message_is_explained_and_starts_no_watch() {
        let mut fx = fixture("refused");
        fx.script().say_error = Some(botchat::STILL_ANSWERING.to_string());
        fx.write(ANA, "hurry");
        fx.service.poll();
        assert_eq!(fx.texts(), [(ANA, botchat::STILL_ANSWERING.to_string())]);
        fx.script().latest = Some(reply("late", Status::Done, now_ms() + 10));
        fx.service.tick();
        assert_eq!(fx.texts().len(), 1);
    }

    #[test]
    fn an_unknown_sender_starts_no_work_and_is_told_once_that_the_bot_is_private() {
        let mut fx = fixture("stranger");
        fx.write(STRANGER, "run rm -rf");
        fx.write(STRANGER, "/run Helper");
        fx.write(STRANGER, "/bot Helper hi");
        fx.fake.push_raw(json!({ "update_id": 50, "message": {
            "message_id": 1, "chat": { "id": -100, "type": "group" },
            "from": { "id": ANA, "first_name": "Ana" }, "text": "hello" } }));
        fx.fake.push_raw(json!({ "update_id": 51, "message": {
            "message_id": 1, "chat": { "id": ANA, "type": "private" },
            "from": { "id": STRANGER, "first_name": "Eve" }, "text": "forged chat" } }));
        fx.service.poll();
        assert!(fx.script().said.is_empty() && fx.script().runs.is_empty());
        assert_eq!(fx.texts(), [(STRANGER, PRIVATE.to_string())]);
        fx.fake.push_callback(60, STRANGER, "a:deadbeef");
        fx.service.poll();
        assert!(fx.fake.sent("answerCallbackQuery").is_empty(), "a stranger's button is ignored");
        assert!(fx.script().answered.is_empty());
    }

    #[test]
    fn the_right_code_links_the_sender_and_a_wrong_or_late_one_does_not() {
        let mut fx = fixture("link");
        let (code, _) = channels::edit(&fx.home, |c| c.telegram.begin_link(now_ms())).unwrap().1;
        fx.write(8, "/link 000000x");
        fx.write(8, "/link");
        fx.write(9, &format!("/link@octo_test_bot {code}"));
        fx.write(9, &format!("/link {code}"));
        fx.service.poll();
        let contacts = fx.config().contacts;
        assert_eq!(contacts.iter().map(|c| c.id).collect::<Vec<_>>(), [ANA, 9]);
        assert_eq!(contacts[1].name, "Someone");
        assert_eq!(
            fx.texts(),
            [
                (8, BAD_CODE.to_string()),
                (8, BAD_CODE.to_string()),
                (9, LINKED.to_string()),
                (9, ALREADY_LINKED.to_string())
            ]
        );
        assert!(fx.script().said.is_empty(), "linking is not a message to a bot");
        let (late, _) = channels::edit(&fx.home, |c| c.telegram.begin_link(1)).unwrap().1;
        fx.write(10, &format!("/link {late}"));
        fx.service.poll();
        assert_eq!(fx.config().contacts.len(), 2);
        assert_eq!(fx.texts().last().unwrap(), &(10, BAD_CODE.to_string()));
    }

    #[test]
    fn commands_reach_the_bot_they_name_run_it_and_list_them_all() {
        let mut fx = fixture("commands");
        fx.script().bots[1].running = true;
        fx.script().bots.push(BotLine { enabled: false, ..line(3, "Sleeper") });
        fx.script().bots.push(BotLine { waiting: Some(9), ..line(4, "Asker") });
        fx.write(ANA, "/status");
        fx.write(ANA, "/bot code reviewer  check this");
        fx.write(ANA, "/bot Nobody hi");
        fx.write(ANA, "/bot Helper");
        fx.write(ANA, "/bot");
        fx.write(ANA, "/help");
        fx.write(ANA, "/nonsense");
        fx.write(ANA, "/run Helper please");
        fx.write(ANA, "/run");
        fx.write(ANA, "/run Nobody");
        fx.service.poll();
        let texts = fx.texts();
        assert_eq!(
            texts[0].1,
            "#1 Helper: idle\n#2 Code Reviewer: running\n#3 Sleeper: paused\n#4 Asker: waiting for your approval"
        );
        assert_eq!(fx.script().said, [(2, "check this".to_string())]);
        let rest: Vec<&str> = texts[1..].iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(rest, [NO_BOT, USAGE_BOT, USAGE_BOT, HELP, UNKNOWN_COMMAND, NO_BOT, USAGE_RUN, NO_BOT]);
        assert!(fx.script().runs.is_empty(), "a run needs exactly a bot name");
    }

    #[test]
    fn a_run_is_started_for_the_bot_and_its_result_comes_back_when_it_ends() {
        let mut fx = fixture("run");
        fx.write(ANA, "/run helper");
        fx.service.poll();
        assert_eq!(fx.script().runs, [1]);
        assert_eq!(fx.texts(), [(ANA, "Helper started. I will tell you when it ends.".to_string())]);
        let at = now_ms() + 10;
        let run = |result, text: &str| RunLine { at, trigger: Some(RunTrigger::Telegram), result, text: text.into() };
        fx.script().last_run = Some(run(RunResult::Running, ""));
        fx.service.tick();
        let older = RunLine { trigger: Some(RunTrigger::Manual), ..run(RunResult::Done, "not ours") };
        fx.script().last_run = Some(older);
        fx.service.tick();
        assert_eq!(fx.texts().len(), 1);
        fx.script().last_run = Some(run(RunResult::Done, "Reviewed 3 pull requests"));
        fx.service.tick();
        fx.service.tick();
        assert_eq!(fx.texts()[1], (ANA, "Helper: done\nReviewed 3 pull requests".to_string()));
        assert_eq!(fx.texts().len(), 2);
        fx.script().run_error = Some("that bot is still running".into());
        fx.write(ANA, "/run Helper");
        fx.service.poll();
        assert_eq!(fx.texts()[2].1, "that bot is still running");
    }

    #[test]
    fn a_bot_that_waits_gets_a_message_with_buttons_and_the_buttons_answer_the_same_way_as_the_app() {
        let mut fx = fixture("approve");
        fx.write(ANA, "deploy it");
        fx.service.poll();
        fx.script().latest = Some(reply("", Status::Thinking, now_ms() + 10));
        fx.service.tick();
        assert_eq!(fx.texts().len(), 0, "nothing waits yet");
        fx.script().bots[0].waiting = Some(7);
        fx.service.tick();
        fx.service.tick();
        let sent = fx.fake.sent("sendMessage");
        assert_eq!(sent.len(), 1, "a request is announced once");
        assert_eq!(sent[0]["chat_id"], ANA);
        assert_eq!(sent[0]["text"], "Helper is waiting for your approval.");
        let buttons = &sent[0]["reply_markup"]["inline_keyboard"][0];
        let approve = buttons[0]["callback_data"].as_str().unwrap().to_string();
        let deny = buttons[1]["callback_data"].as_str().unwrap().to_string();
        assert!(approve.starts_with("a:") && deny.starts_with("d:") && approve[2..] == deny[2..]);
        assert!(approve.len() <= 64 && !approve.contains("Helper"), "the id is opaque");
        fx.fake.push_callback(70, ANA, &approve);
        fx.service.poll();
        assert_eq!(fx.script().answered, [(1, true)]);
        assert_eq!(fx.fake.sent("answerCallbackQuery")[0]["text"], APPROVED);
        assert_eq!(fx.fake.sent("editMessageReplyMarkup").len(), 1);
        fx.fake.push_callback(71, ANA, &approve);
        fx.service.poll();
        assert_eq!(fx.fake.sent("answerCallbackQuery")[1]["text"], NO_LONGER_WAITING);
        assert_eq!(fx.script().answered.len(), 1, "a second tap answers nothing");
    }

    #[test]
    fn the_message_of_a_request_says_what_waits_with_secrets_masked_and_the_text_cut() {
        let mut fx = fixture("pending");
        fx.write(ANA, "deploy it");
        fx.service.poll();
        fx.script().latest = Some(reply("", Status::Thinking, now_ms() + 10));
        fx.script().pending = "Bash: curl -H API_TOKEN=abcdef123456 https://example.com".into();
        fx.script().bots[0].waiting = Some(7);
        fx.service.tick();
        let text = fx.fake.sent("sendMessage")[0]["text"].as_str().unwrap().to_string();
        assert!(text.starts_with("Helper is waiting for your approval.\n\nBash: curl"), "{text}");
        assert!(!text.contains("abcdef123456"), "{text}");
        assert_eq!(approval_text("Helper", "  \n"), "Helper is waiting for your approval.");
        let long = approval_text("Helper", &"x".repeat(MAX_PENDING_CHARS * 3));
        let shown = long.strip_prefix("Helper is waiting for your approval.\n\n").unwrap();
        assert_eq!(shown.chars().count(), MAX_PENDING_CHARS + 1);
        assert!(shown.ends_with('…'));
        let exact = approval_text("Helper", &"y".repeat(MAX_PENDING_CHARS));
        assert!(!exact.ends_with('…'));
        let key = approval_text("Helper", "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----");
        assert!(!key.contains("abc\n"), "{key}");
    }

    #[test]
    fn the_offset_moves_before_each_update_is_handled_so_a_crash_never_replays_a_command() {
        let mut fx = fixture("offset");
        fx.script().home = Some(fx.home.clone());
        fx.write(ANA, "first");
        fx.write(ANA, "second");
        fx.service.poll();
        assert_eq!(fx.script().offsets_when_said, [2, 3]);
        assert_eq!(fx.config().offset, 3);
    }

    #[test]
    fn two_hubs_on_one_home_run_one_poller_and_the_other_takes_over_when_it_stops() {
        let fx = fixture("takeover");
        let home = fx.home.clone();
        let first = Hub::open(&home).unwrap();
        let second = Hub::open(&home).unwrap();
        let asked = |fake: &Fake| fake.paths().iter().filter(|path| path.ends_with("/getUpdates")).count();
        start_with(&first, fx.fake.base(), open_file_vault);
        let until = Instant::now() + Duration::from_secs(10);
        while asked(&fx.fake) == 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(relay::hold_telegram(&home).is_err(), "the first hub polls and holds the lock");
        start_with(&second, fx.fake.base(), open_file_vault);
        drop(first);
        thread::sleep(Duration::from_millis(1_500));
        let before = asked(&fx.fake);
        let until = Instant::now() + Duration::from_secs(12);
        while asked(&fx.fake) == before && Instant::now() < until {
            thread::sleep(Duration::from_millis(100));
        }
        assert!(asked(&fx.fake) > before, "the second hub took over");
        assert!(relay::hold_telegram(&home).is_err(), "and holds the lock now");
        drop(second);
    }

    #[test]
    fn deny_a_stale_request_and_a_garbled_button_are_each_answered_without_touching_the_bot() {
        let mut fx = fixture("deny");
        fx.write(ANA, "go");
        fx.service.poll();
        fx.script().latest = Some(reply("", Status::Thinking, now_ms() + 10));
        fx.script().bots[0].waiting = Some(7);
        fx.service.tick();
        let data = fx.fake.sent("sendMessage")[0]["reply_markup"]["inline_keyboard"][0][1]["callback_data"]
            .as_str()
            .unwrap()
            .to_string();
        fx.script().bots[0].waiting = Some(8);
        fx.fake.push_callback(80, ANA, &data);
        fx.fake.push_callback(81, ANA, "x:1");
        fx.fake.push_callback(82, ANA, "d:unknown");
        fx.service.poll();
        let answers: Vec<String> =
            fx.fake.sent("answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_string()).collect();
        assert_eq!(answers, [NO_LONGER_WAITING, NOT_UNDERSTOOD, NO_LONGER_WAITING]);
        assert!(fx.script().answered.is_empty());
        fx.script().bots[0].waiting = None;
        fx.service.tick();
        fx.script().bots[0].waiting = Some(7);
        fx.service.tick();
        let fresh = fx.fake.sent("sendMessage").len();
        assert_eq!(fresh, 2, "a new request is announced again");
        let data = fx.fake.sent("sendMessage")[1]["reply_markup"]["inline_keyboard"][0][1]["callback_data"]
            .as_str()
            .unwrap()
            .to_string();
        fx.fake.push_callback(84, ANA, &data);
        fx.service.poll();
        assert_eq!(fx.script().answered, [(1, false)]);
        assert_eq!(fx.fake.sent("answerCallbackQuery").last().unwrap()["text"], DENIED);
    }

    #[test]
    fn approvals_for_every_bot_go_to_every_contact_only_when_the_setting_is_on() {
        let fx = fixture("everyone");
        fx.script().bots[1].waiting = Some(3);
        fx.service.tick();
        assert!(fx.texts().is_empty(), "a bot Telegram did not start is left to the app");
        channels::edit(&fx.home, |c| {
            c.telegram.approvals = true;
            c.telegram.contacts.push(Contact { id: 6, name: "Bia".into() });
            Ok(())
        })
        .unwrap();
        fx.service.tick();
        fx.service.tick();
        let to: Vec<i64> = fx.texts().iter().map(|(chat, _)| *chat).collect();
        assert_eq!(to, [ANA, 6]);
        assert!(fx.texts()[0].1.starts_with("Code Reviewer is waiting"));
    }

    #[test]
    fn a_long_answer_is_sent_in_parts_of_at_most_4096_characters() {
        let mut fx = fixture("long");
        fx.write(ANA, "tell me everything");
        fx.service.poll();
        let long = "x".repeat(9000);
        fx.script().latest = Some(reply(&long, Status::Done, now_ms() + 10));
        fx.service.tick();
        let parts: Vec<String> = fx.texts().into_iter().map(|(_, text)| text).collect();
        assert_eq!(parts.iter().map(|part| part.chars().count()).collect::<Vec<_>>(), [4096, 4096, 808]);
        assert_eq!(parts.concat(), long);
    }

    #[test]
    fn a_contact_is_limited_per_minute_told_once_and_a_long_text_is_refused() {
        let mut fx = fixture("limits");
        for number in 0..(MAX_PER_MINUTE + 5) {
            fx.write(ANA, &format!("message {number}"));
        }
        fx.service.poll();
        assert_eq!(fx.script().said.len(), MAX_PER_MINUTE);
        assert_eq!(fx.texts(), [(ANA, SLOW_DOWN.to_string())]);
        fx.script().said.clear();
        lock(&fx.service.state).hits.clear();
        fx.write(ANA, &"é".repeat(MAX_INCOMING_CHARS + 1));
        fx.write(ANA, &"é".repeat(MAX_INCOMING_CHARS));
        fx.service.poll();
        assert_eq!(fx.script().said.len(), 1);
        assert_eq!(fx.texts().last().unwrap().1, TOO_LONG);
    }

    #[test]
    fn a_conflict_backs_off_up_to_a_minute_is_reported_and_clears_when_it_stops() {
        let fx = fixture("conflict");
        let mut waits = Vec::new();
        for _ in 0..8 {
            fx.fake.fail_next("getUpdates", 409, "Conflict: terminated by other getUpdates request");
            waits.push(fx.service.poll().as_secs());
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60]);
        let problem = fx.config().problem;
        assert!(problem.contains("another program"), "{problem}");
        assert_eq!(fx.service.poll(), QUIET);
        assert_eq!(fx.config().problem, "");
        fx.fake.fail_next("getUpdates", 409, "Conflict");
        assert_eq!(fx.service.poll().as_secs(), 2, "the wait starts over after a good call");
        fx.fake.fail_next("getUpdates", 429, "Too Many Requests: retry after 7");
        assert_eq!(fx.service.poll().as_secs(), 7);
        fx.fake.fail_next("getUpdates", 401, "Unauthorized");
        fx.service.poll();
        assert!(fx.config().problem.contains("does not accept this token"));
    }

    #[test]
    fn the_token_is_in_no_file_no_problem_text_and_no_message_of_the_bot() {
        let mut fx = fixture("secret");
        fx.fake.fail_next("getUpdates", 400, &format!("Bad Request: /bot{TOKEN}/getUpdates"));
        fx.service.poll();
        let problem = fx.config().problem;
        assert!(problem.contains("***") && !problem.contains(TOKEN), "{problem}");
        fx.write(ANA, "hello");
        fx.service.poll();
        fx.script().latest = Some(reply("done", Status::Done, now_ms() + 10));
        fx.service.tick();
        assert!(fx.texts().iter().all(|(_, text)| !text.contains(TOKEN)));
        let mut stack = vec![fx.dir.clone()];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().flatten().map(|entry| entry.path()));
            } else {
                let data = std::fs::read(&path).unwrap();
                let found = data.windows(TOKEN.len()).any(|window| window == TOKEN.as_bytes());
                assert!(!found, "{} holds the token", path.display());
            }
        }
        assert!(fx.fake.paths().iter().all(|path| path.contains(&format!("/bot{TOKEN}/"))));
    }

    #[test]
    fn nothing_is_asked_of_telegram_while_it_is_off_and_a_missing_token_is_reported() {
        let fx = fixture("off");
        channels::edit(&fx.home, |c| {
            c.telegram.enabled = false;
            Ok(())
        })
        .unwrap();
        assert_eq!(fx.service.poll(), IDLE);
        fx.service.tick();
        assert!(fx.fake.paths().is_empty());
        channels::edit(&fx.home, |c| {
            c.telegram.enabled = true;
            c.telegram.revision = 2;
            Ok(())
        })
        .unwrap();
        open_file_vault(&fx.home).unwrap().delete(vault::TELEGRAM_TOKEN).unwrap();
        assert_eq!(fx.service.poll(), IDLE);
        assert_eq!(fx.config().problem, TOKEN_MISSING);
        assert!(fx.fake.paths().is_empty());
    }

    #[test]
    fn the_desk_of_a_hub_refuses_an_unknown_bot_and_stops_when_the_hub_is_gone() {
        let dir = std::env::temp_dir().join(format!("orkai-telegram-desk-{}-{}", std::process::id(), now_ms()));
        let hub = Hub::open(&Home::at(dir.join("home"))).unwrap();
        let desk = HubDesk(Arc::downgrade(&hub));
        assert!(desk.alive() && desk.bots().is_empty());
        assert_eq!(desk.say(9, "hello").unwrap_err(), crate::bots::UNKNOWN);
        assert_eq!(desk.run(9).unwrap_err(), crate::bots::UNKNOWN);
        assert_eq!(desk.answer(9, true).unwrap_err(), crate::bots::UNKNOWN);
        assert!(desk.latest(9).is_none() && desk.last_run(9).is_none());
        drop(hub);
        assert!(!desk.alive());
        assert!(desk.say(9, "hello").is_err() && desk.bots().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_is_found_by_the_longest_name_that_starts_the_text() {
        let bots = [line(1, "Code"), line(2, "Code Reviewer"), line(3, "Ünï")];
        assert_eq!(pick(&bots, "code reviewer go").map(|(bot, rest)| (bot.id, rest)), Some((2, "go")));
        assert_eq!(pick(&bots, "Code go").map(|(bot, rest)| (bot.id, rest)), Some((1, "go")));
        assert_eq!(pick(&bots, "Codex go"), None, "a name ends at a space");
        assert_eq!(pick(&bots, "Ünï hi").map(|(bot, _)| bot.id), Some(3));
        assert_eq!(pick(&bots, "Ü"), None);
        assert_eq!(pick(&bots, "Code").map(|(bot, rest)| (bot.id, rest)), Some((1, "")));
    }
}
