use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::botchat::{self, Status};
use crate::botcheck;
use crate::bots::{self, Autonomy, Bot};
use crate::browser;
use crate::channels;
use crate::chat::{self, ChatPage};
use crate::cli::DEFAULT_SIZE;
use crate::client;
use crate::connectors::service;
use crate::connectors::{self, ApiKey, Auth};
use crate::groupchat;
use crate::groups;
use crate::handoff::{self, Handoff};
use crate::holder::term::HOLDER_SCROLLBACK;
use crate::launch;
use crate::launch::LaunchMode;
use crate::model::{
    AgentId, AgentKind, AgentRecord, AgentState, BotAccess, ModelChoice, NewAgent, Worktree, validate_agent_name,
};
use crate::models;
use crate::orchestrator::{relay, runner};
use crate::paths::{expand_tilde, user_home};
use crate::prices::Prices;
use crate::profiles::{self, Profile, Racer, parse_racers};
use crate::project;
use crate::protocol::{ClientMsg, Snapshot};
use crate::pullrequest::{self, Problem, Request};
use crate::pwa::hook;
use crate::pwa::hub::{Event, Hub};
use crate::pwa::protocol::{
    BridgeMsg, CommitView, Details, Dir, EffortView, FileView, FolderHit, ModelView, OverlapView, PhoneMsg, PlaceView,
    Preview, Run, SkillView, StartRequest, SubagentView, TestView, Tone, WebhookAction,
};
use crate::pwa::screen;
use crate::queue;
use crate::routines;
use crate::search::{self, Target, Want};
use crate::skills;
use crate::spend;
use crate::spendreport;
use crate::store::Store;
use crate::subagents::{self, SubagentWatcher};
use crate::telegram;
use crate::templates;
use crate::termfmt;
use crate::tokens;
use crate::trash;
use crate::tui::app::{
    MAX_RACERS, first_line, merge_message, parse_race, race_header, read_tail, review_task, reviewer_for,
};
use crate::tui::format::default_agent_name;
use crate::util::{local_offset_ms, now_ms};
use crate::worktree;

pub const MAX_DIFF_BYTES: usize = 512 * 1024;
pub const MAX_PEEK_AGENTS: usize = 24;
pub const MAX_PEEK_ROWS: u16 = 40;
pub const MAX_ATTACHMENTS: usize = 20;
pub const MAX_SEARCH_AGENTS: usize = 60;
const SEARCH_DEADLINE: Duration = Duration::from_secs(2);
const SEARCH_SCREENS_AT_ONCE: usize = 8;
const ATTACHMENTS_HEADING: &str = "Attached files:";
pub const BOT_SAY_WAIT: Duration = Duration::from_secs(100);
const BOT_SAY_PAGE: usize = 2;
pub const GROUP_SAY_WAIT: Duration = Duration::from_secs(100);
const GROUP_STILL_ANSWERING: &str = "the group is still answering; the replies will show in its chat";
const BOT_STILL_ANSWERING: &str = "the bot is still answering; its reply will show in the chat";
pub const MAX_CALLS: usize = 4;
pub const TOO_MANY_CALLS: &str = "too many calls at once on this connection; wait for one to finish";
const LOGIN_COOLDOWN: Duration = Duration::from_secs(10);
const LOGIN_PENDING: &str = "a sign-in to this connector is already waiting; finish it or wait for it to end";
const LOGIN_COOLING: &str = "this connector was signed in to a moment ago; wait a few seconds";
const NESTED_CALL: &str = "a call cannot hold another call";
const REMOTE_WEBHOOK: &str = "turn a webhook on or rotate its token on the computer; a phone can only turn it off";
const REMOTE_TELEGRAM: &str = "set the Telegram token and make link codes on the computer; a phone cannot do it";
const TELEGRAM_OFF: &str = "turn the Telegram channel on first: octo channel telegram on";
const MAX_ALERTED_CHARS: usize = 1_000;
const DISCARD_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
const DISCARD_POLL: std::time::Duration = std::time::Duration::from_millis(100);

pub(crate) fn notice(reply: &Sender<Event>, tone: Tone, text: impl Into<String>) {
    let _ = reply.send(Event::Reply(BridgeMsg::Notice { text: text.into(), tone }));
}

pub(crate) fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    let _ = thread::Builder::new().name(name.to_string()).spawn(work);
}

fn reported(done: Result<(), String>, reply: &Sender<Event>) {
    if let Err(problem) = done {
        notice(reply, Tone::Warn, problem);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Local,
    Remote,
}

fn bot_check(hub: &Hub, id: Option<u64>, bot: &mut bots::Draft, origin: Origin) -> Result<(), String> {
    if origin == Origin::Local {
        return Ok(());
    }
    let current = id.and_then(|id| hub.bots().find(id).and_then(|known| known.check.clone()));
    botcheck::refuse_remote(current.as_ref(), &mut bot.check)
}

pub fn handle(hub: &Arc<Hub>, message: PhoneMsg, reply: &Sender<Event>) {
    handle_from(hub, message, reply, Origin::Local);
}

pub fn handle_from(hub: &Arc<Hub>, message: PhoneMsg, reply: &Sender<Event>, origin: Origin) {
    match message {
        PhoneMsg::Call { .. } => notice(reply, Tone::Warn, NESTED_CALL),
        PhoneMsg::Stop { agent } => stop(hub, agent, reply),
        PhoneMsg::Remove { agent } => remove(hub, agent, reply),
        PhoneMsg::Erase { agent } => erase(hub, agent, reply),
        PhoneMsg::Seen { agent } => {
            let _ = hub.send(agent, &ClientMsg::Seen);
        }
        PhoneMsg::Rename { agent, name } => rename(hub, agent, &name, reply),
        PhoneMsg::Start(request) => start(hub, request, reply),
        PhoneMsg::Session { name } => match hub.store().create_session(&name) {
            Ok(session) => {
                hub.nudge();
                notice(reply, Tone::Success, format!("session {} created", session.name));
            }
            Err(err) => notice(reply, Tone::Error, err.to_string()),
        },
        PhoneMsg::Recover { session } => recover(hub, &session, reply),
        PhoneMsg::Folders { path, hidden, places, seq } => folders(&path, hidden, places, seq, reply),
        PhoneMsg::FolderSearch { root, query, hidden, seq } => folder_search(root, query, hidden, seq, reply),
        PhoneMsg::MakeFolder { parent, name, seq } => make_folder(&parent, &name, seq, reply),
        PhoneMsg::Diff { agent } => diff(hub, agent, reply),
        PhoneMsg::Merge { agent } => merge(hub, agent, reply),
        PhoneMsg::Peek { agents, rows } => peek(hub, agents, rows, reply),
        PhoneMsg::Details { agent } => details(hub, agent, reply),
        PhoneMsg::Chat { agent, session, from } => chat(hub, agent, session, from, reply),
        PhoneMsg::Restart { agent } => restart(hub, agent, reply),
        PhoneMsg::Continue { agent, kind } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-pwa-continue", move || continue_agent(&hub, agent, kind, &reply));
        }
        PhoneMsg::OpenPr { agent, commit, title, body, files } => {
            open_pr(hub, agent, PrAnswer { commit, title, body, files }, reply);
        }
        PhoneMsg::PrAlerted { agent, signature } => {
            if save_alerted(hub.store(), agent, &signature).is_ok() {
                hub.nudge();
            }
        }
        PhoneMsg::PrComments { agent } => pr_comments(hub, agent, reply),
        PhoneMsg::CrossReview { agent, reviewer } => cross_review(hub, agent, &reviewer, reply),
        PhoneMsg::Tests { agent } => tests(hub, agent, reply),
        PhoneMsg::Skills { kind, cwd } => list_skills(kind, &cwd, reply),
        PhoneMsg::Models { kind } => list_models(kind, reply),
        PhoneMsg::Skill { kind, session, cwd, name, args, worktree, bypass, remote_control, model, effort } => {
            let run = SkillRun { kind, session, cwd, name, args, worktree, bypass, remote_control, model, effort };
            run_skill(hub, run, reply);
        }
        PhoneMsg::Race { session, cwd, race: line, bypass, remote_control } => {
            race(hub, session, &cwd, &line, bypass, remote_control, reply);
        }
        PhoneMsg::Compare { agent } => compare(hub, agent, reply),
        PhoneMsg::Pick { agent } => pick(hub, agent, reply),
        PhoneMsg::RenameSession { name, to } => match hub.store().rename_session(&name, &to) {
            Ok(()) => {
                hub.nudge();
                notice(reply, Tone::Success, format!("session {name} is now {}", to.trim()));
            }
            Err(err) => notice(reply, Tone::Error, err.to_string()),
        },
        PhoneMsg::DeleteSession { name } => delete_session(hub, name, reply),
        PhoneMsg::MoveAgent { agent, session } => move_agent(hub, agent, &session, reply),
        PhoneMsg::Trust { cwd, command } => trust(hub, &cwd, command, reply),
        queued @ (PhoneMsg::Enqueue { .. }
        | PhoneMsg::QueueEdit { .. }
        | PhoneMsg::QueueMove { .. }
        | PhoneMsg::QueueRemove { .. }
        | PhoneMsg::QueueSendNow { .. }) => queue::handle(hub, queued, reply),
        PhoneMsg::Mute { target, until } => reported(hub.mute(target, until), reply),
        PhoneMsg::Unmute { target } => reported(hub.unmute(&target), reply),
        PhoneMsg::SetFocus { on, until } => reported(hub.set_focus(on, until), reply),
        PhoneMsg::ClearFocus => reported(hub.clear_focus(), reply),
        PhoneMsg::SaveView { name, filter, sort } => reported(hub.save_view(&name, &filter, &sort), reply),
        PhoneMsg::UpdateView { id, filter, sort } => reported(hub.update_view(id, &filter, &sort), reply),
        PhoneMsg::RenameView { id, name } => reported(hub.rename_view(id, &name), reply),
        PhoneMsg::MoveView { id, by } => reported(hub.move_view(id, by), reply),
        PhoneMsg::DeleteView { id } => reported(hub.delete_view(id), reply),
        PhoneMsg::SaveRoutine { routine } => reported(hub.save_routine(&routine), reply),
        PhoneMsg::UpdateRoutine { id, routine } => reported(hub.update_routine(id, &routine), reply),
        PhoneMsg::DeleteRoutine { id } => reported(hub.delete_routine(id), reply),
        PhoneMsg::ToggleRoutine { id, enabled } => reported(hub.toggle_routine(id, enabled), reply),
        PhoneMsg::Routine { id } => match hub.routine(id) {
            Some(routine) => {
                let _ = reply.send(Event::Reply(BridgeMsg::Routine(routine)));
            }
            None => notice(reply, Tone::Error, "that routine no longer exists"),
        },
        PhoneMsg::RunRoutine { id } => reported(hub.run_routine_now(id), reply),
        PhoneMsg::Bots => {
            let _ = reply.send(Event::Reply(BridgeMsg::Bots { bots: hub.bot_views() }));
        }
        PhoneMsg::Bot { id } => send_bot(hub, id, reply),
        PhoneMsg::SaveBot { mut bot, off } => {
            match bot_check(hub, None, &mut bot, origin).and_then(|()| hub.save_bot(&bot, off)) {
                Ok(id) => send_bot(hub, id, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::UpdateBot { id, mut bot } => {
            match bot_check(hub, Some(id), &mut bot, origin).and_then(|()| hub.update_bot(id, &bot)) {
                Ok(()) => send_bot(hub, id, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::DeleteBot { id } => reported(hub.delete_routine(id), reply),
        PhoneMsg::RunBot { id, skip_check } => {
            if let Err(problem) = hub.run_bot_now(id, skip_check, Some(reply.clone())) {
                notice(reply, Tone::Warn, problem);
            }
        }
        PhoneMsg::PauseBot { id } => reported(hub.toggle_routine(id, false), reply),
        PhoneMsg::ResumeBot { id } => reported(hub.resume_bot(id), reply),
        PhoneMsg::ApproveBot { id } => reported(hub.answer_bot(id, true), reply),
        PhoneMsg::DenyBot { id } => reported(hub.answer_bot(id, false), reply),
        PhoneMsg::SetBotWebhook { action, .. } if origin == Origin::Remote && action != WebhookAction::Off => {
            notice(reply, Tone::Warn, REMOTE_WEBHOOK)
        }
        PhoneMsg::SetBotWebhook { id, action } => match hub.set_bot_webhook(id, action) {
            Ok(token) => {
                if let Some(token) = token {
                    let warnings = hub.bots().find(id).map(|bot| hook::warnings(bot, action)).unwrap_or_default();
                    let token = ApiKey::new(token);
                    let _ = reply.send(Event::Reply(BridgeMsg::BotWebhook { id, token, warnings }));
                }
                send_bot(hub, id, reply)
            }
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::SetBotAvatar { id, seed, color, style } => {
            match hub.set_bot_avatar(id, seed.as_deref(), color.as_deref(), style) {
                Ok(()) => send_bot(hub, id, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::BotChat { id, limit } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-bot-chat", move || send_bot_chat(&hub, id, limit, &reply));
        }
        PhoneMsg::BotSay { id, text } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-bot-say", move || say_to_bot(&hub, id, &text, &reply));
        }
        PhoneMsg::BotChatClear { id } => match hub.clear_bot_chat(id) {
            Ok(()) => send_bot_chat(hub, id, None, reply),
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::BotTemplates => match templates::load() {
            Ok(templates) => {
                let _ = reply.send(Event::Reply(BridgeMsg::BotTemplates { templates }));
            }
            Err(problem) => notice(reply, Tone::Error, problem),
        },
        PhoneMsg::DraftFromTemplate { template, folder, agent } => {
            send_draft(templates::install(&template, &folder, agent), reply)
        }
        PhoneMsg::DraftFromSentence { sentence, folder, agent } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-bot-draft", move || send_draft(hub.draft_from_sentence(&sentence, &folder, agent), &reply));
        }
        PhoneMsg::Connectors => send_connectors(hub, reply),
        PhoneMsg::ConnectConnector { id, url, name, auth, api_key, header } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            let target = ConnectTarget { id, url, name, auth, api_key, header };
            spawn("orkai-connector-add", move || connect_connector(&hub, target, reply));
        }
        PhoneMsg::DisconnectConnector { id } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-connector-rm", move || {
                let home = hub.store().home();
                match service::open_vault(home).and_then(|vault| service::disconnect(home, &vault, &id)) {
                    Ok(()) => send_connectors(&hub, &reply),
                    Err(problem) => notice(&reply, Tone::Warn, problem),
                }
            });
        }
        PhoneMsg::SetConnectorEnabled { id, enabled } => {
            let home = hub.store().home();
            match service::open_vault(home).and_then(|vault| service::set_enabled(home, &vault, &id, enabled)) {
                Ok(_) => send_connectors(hub, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::TestConnector { id } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-connector-test", move || {
                let home = hub.store().home();
                match service::open_vault(home).and_then(|vault| service::test(home, &vault, &id)) {
                    Ok(tools) => {
                        let _ = reply.send(Event::Reply(BridgeMsg::ConnectorTest { id, tools }));
                    }
                    Err(problem) => notice(&reply, Tone::Warn, problem),
                }
            });
        }
        PhoneMsg::SetTelegramToken { .. } | PhoneMsg::TelegramLink if origin == Origin::Remote => {
            notice(reply, Tone::Warn, REMOTE_TELEGRAM)
        }
        PhoneMsg::Telegram => send_telegram(hub, reply),
        PhoneMsg::SetTelegramToken { token } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("octo-telegram-token", move || {
                let home = hub.store().home();
                let stored = service::open_vault(home)
                    .and_then(|vault| telegram::set_token(home, &vault, &telegram::api_base(), token.expose()));
                match stored {
                    Ok(()) => send_telegram(&hub, &reply),
                    Err(problem) => notice(&reply, Tone::Warn, problem),
                }
            });
        }
        PhoneMsg::TelegramLink => {
            let home = hub.store().home();
            let view = telegram::view(home);
            let made = if !view.configured {
                Err(channels::NO_TOKEN.to_string())
            } else if !view.enabled {
                Err(TELEGRAM_OFF.to_string())
            } else {
                let now = now_ms();
                channels::edit(home, |channels| channels.telegram.begin_link(now)).map(|(_, made)| made)
            };
            match made {
                Ok((code, expires_at)) => {
                    let _ = reply.send(Event::Reply(BridgeMsg::TelegramLink { code, expires_at }));
                }
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::SetTelegram { enabled, default_bot, approvals } => {
            match set_telegram(hub, enabled, default_bot, approvals) {
                Ok(()) => send_telegram(hub, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::RemoveTelegramContact { id } => {
            match channels::edit(hub.store().home(), |channels| channels.telegram.remove_contact(id)) {
                Ok(_) => send_telegram(hub, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::RemoveTelegram => {
            let home = hub.store().home();
            match service::open_vault(home).and_then(|vault| telegram::remove(home, &vault)) {
                Ok(()) => send_telegram(hub, reply),
                Err(problem) => notice(reply, Tone::Warn, problem),
            }
        }
        PhoneMsg::Groups => {
            let _ = reply.send(Event::Reply(BridgeMsg::Groups { groups: hub.group_views() }));
        }
        PhoneMsg::Group { id, limit } => send_group(hub, id, limit, reply),
        PhoneMsg::SaveGroup { group } => match hub.save_group(&group) {
            Ok(id) => send_group_view(hub, id, reply),
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::UpdateGroup { id, group } => match hub.update_group(id, &group) {
            Ok(()) => send_group_view(hub, id, reply),
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::DeleteGroup { id } => reported(hub.delete_group(id), reply),
        PhoneMsg::ArchiveGroup { id } => match hub.set_group_archived(id, true) {
            Ok(()) => send_group_view(hub, id, reply),
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::RestoreGroup { id } => match hub.set_group_archived(id, false) {
            Ok(()) => send_group_view(hub, id, reply),
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::GroupSay { id, text } => {
            let (hub, reply) = (Arc::clone(hub), reply.clone());
            spawn("orkai-group-say", move || say_to_group(&hub, id, &text, &reply));
        }
        PhoneMsg::GroupChatClear { id } => match hub.clear_group_chat(id) {
            Ok(()) => send_group_chat(hub, id, None, reply),
            Err(problem) => notice(reply, Tone::Warn, problem),
        },
        PhoneMsg::SaveProfile { profile } => reported(hub.save_profile(&profile), reply),
        PhoneMsg::UpdateProfile { id, profile } => reported(hub.update_profile(id, &profile), reply),
        PhoneMsg::DeleteProfile { id } => reported(hub.delete_profile(id), reply),
        PhoneMsg::Profile { id } => match hub.profile(id) {
            Some(profile) => {
                let _ = reply.send(Event::Reply(BridgeMsg::Profile(profile)));
            }
            None => notice(reply, Tone::Error, "that profile no longer exists"),
        },
        PhoneMsg::Consumption => {
            let _ = reply.send(Event::Reply(BridgeMsg::Consumption(hub.consumption())));
        }
        PhoneMsg::Spend { from, to, days } => send_spend(hub, from, to, days, reply),
        PhoneMsg::Trash => send_trash(hub, reply),
        PhoneMsg::RestoreTrash { id } => restore_trash(hub, id, reply),
        PhoneMsg::PurgeTrash { id } => purge_trash(hub, trash::claim_item(hub.store().home(), id, now_ms()), reply),
        PhoneMsg::EmptyTrash => purge_trash(hub, trash::claim_all(hub.store().home(), now_ms()), reply),
        PhoneMsg::Search { id, query, want } => search(hub, 0, id, query, want, reply),
        PhoneMsg::Orchestrator => match hub.orchestrator() {
            Some(octo) => octo.show(hub, reply),
            None => {
                let _ = reply.send(Event::Reply(BridgeMsg::Orchestrator(hub.followed())));
            }
        },
        PhoneMsg::OrchestratorInstructions { project } => runner::instructions(hub, project, reply),
        PhoneMsg::OrchestratorSaveInstructions { project, text } => {
            runner::save_instructions(hub, project, text, reply);
        }
        PhoneMsg::OrchestratorActivity { before } => runner::activity(hub, before, reply),
        command @ (PhoneMsg::OrchestratorSet(_)
        | PhoneMsg::OrchestratorAnswer(_)
        | PhoneMsg::OrchestratorChat { .. }
        | PhoneMsg::OrchestratorClearChat) => orchestrate(hub, command, reply),
        PhoneMsg::Sync
        | PhoneMsg::Device { .. }
        | PhoneMsg::Open { .. }
        | PhoneMsg::Close
        | PhoneMsg::Size { .. }
        | PhoneMsg::Keys { .. }
        | PhoneMsg::Send { .. }
        | PhoneMsg::Paste { .. }
        | PhoneMsg::Attach { .. }
        | PhoneMsg::Key { .. }
        | PhoneMsg::LinkAt { .. }
        | PhoneMsg::Scroll { .. } => {}
    }
}

struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn answer(reply: &Sender<Event>, id: u64, event: Event) -> bool {
    let event = match event {
        Event::Reply(message) => Event::Reply(BridgeMsg::Reply { id, message: Box::new(message) }),
        other => other,
    };
    reply.send(event).is_ok()
}

pub fn call(
    hub: &Arc<Hub>,
    id: u64,
    message: PhoneMsg,
    reply: &Sender<Event>,
    running: &Arc<AtomicUsize>,
    origin: Origin,
) {
    if running.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
        running.fetch_sub(1, Ordering::SeqCst);
        let busy = Event::Reply(BridgeMsg::Notice { text: TOO_MANY_CALLS.into(), tone: Tone::Warn });
        answer(reply, id, busy);
        let _ = reply.send(Event::Reply(BridgeMsg::Done { id, tagged: true }));
        return;
    }
    let (hub, reply, running) = (Arc::clone(hub), reply.clone(), Running(Arc::clone(running)));
    spawn("orkai-pwa-call", move || {
        let (answers, answered) = mpsc::channel();
        handle_from(&hub, message, &answers, origin);
        drop(answers);
        for event in answered {
            if !answer(&reply, id, event) {
                return;
            }
        }
        drop(running);
        let _ = reply.send(Event::Reply(BridgeMsg::Done { id, tagged: true }));
    });
}

fn send_telegram(hub: &Hub, reply: &Sender<Event>) {
    let _ = reply.send(Event::Reply(BridgeMsg::Telegram(telegram::view(hub.store().home()))));
}

fn set_telegram(
    hub: &Hub,
    enabled: Option<bool>,
    default_bot: Option<u64>,
    approvals: Option<bool>,
) -> Result<(), String> {
    let home = hub.store().home();
    if default_bot.is_some_and(|id| hub.bots().find(id).is_none()) {
        return Err(bots::UNKNOWN.to_string());
    }
    if enabled == Some(true) && !telegram::view(home).configured {
        return Err(channels::NO_TOKEN.to_string());
    }
    channels::edit(home, |channels| {
        let telegram = &mut channels.telegram;
        telegram.enabled = enabled.unwrap_or(telegram.enabled);
        telegram.default_bot = default_bot.or(telegram.default_bot);
        telegram.approvals = approvals.unwrap_or(telegram.approvals);
        Ok(())
    })
    .map(|_| ())
}

fn send_connectors(hub: &Hub, reply: &Sender<Event>) {
    let catalog = connectors::load().unwrap_or_default();
    let connections = service::views(hub.store().home());
    let _ = reply.send(Event::Reply(BridgeMsg::Connectors { catalog, connections }));
}

static LOGINS: LazyLock<Mutex<HashMap<String, Option<Instant>>>> = LazyLock::new(Mutex::default);

struct LoginSlot(String);

impl Drop for LoginSlot {
    fn drop(&mut self) {
        let mut logins = LOGINS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        logins.insert(std::mem::take(&mut self.0), Some(Instant::now()));
    }
}

fn claim_login(id: &str, now: Instant) -> Result<LoginSlot, &'static str> {
    let mut logins = LOGINS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match logins.get(id) {
        Some(None) => return Err(LOGIN_PENDING),
        Some(Some(ended)) if now.saturating_duration_since(*ended) < LOGIN_COOLDOWN => return Err(LOGIN_COOLING),
        _ => {}
    }
    logins.insert(id.to_string(), None);
    Ok(LoginSlot(id.to_string()))
}

struct ConnectTarget {
    id: Option<String>,
    url: Option<String>,
    name: Option<String>,
    auth: Option<Auth>,
    api_key: Option<ApiKey>,
    header: Option<String>,
}

fn connect_connector(hub: &Hub, target: ConnectTarget, reply: Sender<Event>) {
    let home = hub.store().home();
    let resolved = service::resolve(home, target.id.as_deref(), target.url.as_deref(), target.name.as_deref());
    let outcome = resolved.and_then(|resolved| {
        let auth = target.auth.unwrap_or(if target.api_key.is_some() { Auth::ApiKey } else { resolved.auth });
        if auth == Auth::Oauth {
            let slot = claim_login(&resolved.id, Instant::now())?;
            return service::begin_login(resolved).map(|pending| Some((pending, slot)));
        }
        let vault = service::open_vault(home)?;
        service::connect_without_login(home, &vault, &resolved, auth, target.api_key.as_ref(), target.header.as_deref())
            .map(|_| None)
    });
    match outcome {
        Ok(None) => send_connectors(hub, &reply),
        Ok(Some((pending, _slot))) => {
            let url = pending.url().to_string();
            let _ =
                reply.send(Event::Reply(BridgeMsg::ConnectorLogin { id: pending.id().to_string(), url: url.clone() }));
            drop(reply);
            browser::open(url);
            if let Ok(vault) = service::open_vault(home) {
                let _ = service::finish_login(home, &vault, pending, None, service::LOGIN_TIMEOUT);
            }
        }
        Err(problem) => notice(&reply, Tone::Warn, problem),
    }
}

fn send_bot(hub: &Hub, id: u64, reply: &Sender<Event>) {
    match hub.bot_view(id) {
        Some(bot) => {
            let _ = reply.send(Event::Reply(BridgeMsg::Bot(Box::new(bot))));
        }
        None => notice(reply, Tone::Error, bots::UNKNOWN),
    }
}

fn send_draft(drafted: Result<(bots::Draft, Vec<String>), String>, reply: &Sender<Event>) {
    match drafted {
        Ok((draft, notes)) => {
            let _ = reply.send(Event::Reply(BridgeMsg::BotDraft { draft, notes }));
        }
        Err(problem) => notice(reply, Tone::Warn, problem),
    }
}

fn send_bot_chat(hub: &Arc<Hub>, id: u64, limit: Option<usize>, reply: &Sender<Event>) {
    match hub.bot_chat(id, limit) {
        Ok(messages) => {
            let _ = reply.send(Event::Reply(BridgeMsg::BotChat { id, messages }));
        }
        Err(problem) => notice(reply, Tone::Warn, problem),
    }
}

fn say_to_bot(hub: &Arc<Hub>, id: u64, text: &str, reply: &Sender<Event>) {
    if let Err(problem) = hub.say_to_bot(id, text) {
        return notice(reply, Tone::Warn, problem);
    }
    let answered = hub.await_bot_turn(id, BOT_SAY_WAIT);
    let messages = match hub.bot_chat(id, Some(BOT_SAY_PAGE)) {
        Ok(messages) => messages,
        Err(problem) => return notice(reply, Tone::Warn, problem),
    };
    let last = messages.last().cloned();
    let _ = reply.send(Event::Reply(BridgeMsg::BotChat { id, messages }));
    match last {
        Some(message) if message.status == Status::Failed => notice(reply, Tone::Error, message.text),
        _ if !answered => notice(reply, Tone::Info, BOT_STILL_ANSWERING),
        _ => {}
    }
}

fn send_group_view(hub: &Hub, id: u64, reply: &Sender<Event>) {
    match hub.group_view(id) {
        Some(group) => {
            let _ = reply.send(Event::Reply(BridgeMsg::Group(Box::new(group))));
        }
        None => notice(reply, Tone::Error, groups::UNKNOWN),
    }
}

fn send_group(hub: &Arc<Hub>, id: u64, limit: Option<usize>, reply: &Sender<Event>) {
    send_group_view(hub, id, reply);
    send_group_chat(hub, id, limit, reply);
}

fn send_group_chat(hub: &Arc<Hub>, id: u64, limit: Option<usize>, reply: &Sender<Event>) {
    match hub.group_chat(id, limit) {
        Ok(messages) => {
            let _ = reply.send(Event::Reply(BridgeMsg::GroupChat { id, messages }));
        }
        Err(problem) => notice(reply, Tone::Warn, problem),
    }
}

fn say_to_group(hub: &Arc<Hub>, id: u64, text: &str, reply: &Sender<Event>) {
    let first = match hub.say_to_group(id, text) {
        Ok(first) => first,
        Err(problem) => return notice(reply, Tone::Warn, problem),
    };
    let answered = hub.await_group(id, GROUP_SAY_WAIT);
    let messages = match hub.group_chat_since(id, first) {
        Ok(messages) => messages,
        Err(problem) => return notice(reply, Tone::Warn, problem),
    };
    let failed: Vec<String> = messages
        .iter()
        .filter(|message| message.status == groupchat::Status::Failed)
        .map(|message| match &message.bot {
            Some(bot) => format!("{}: {}", bot.name, message.text),
            None => message.text.clone(),
        })
        .collect();
    let _ = reply.send(Event::Reply(BridgeMsg::GroupChat { id, messages }));
    for problem in failed {
        notice(reply, Tone::Warn, problem);
    }
    if !answered {
        notice(reply, Tone::Info, GROUP_STILL_ANSWERING);
    }
}

fn orchestrate(hub: &Arc<Hub>, command: PhoneMsg, reply: &Sender<Event>) {
    match hub.orchestrator() {
        Some(octo) => octo.command(hub, command, reply),
        None => relay::forward(hub, &command, reply),
    }
}

fn name_of(hub: &Hub, agent: AgentId) -> Option<String> {
    hub.record(agent).map(|record| record.name)
}

fn stop(hub: &Hub, agent: AgentId, reply: &Sender<Event>) {
    let name = name_of(hub, agent).unwrap_or_else(|| format!("#{agent}"));
    match hub.send(agent, &ClientMsg::Kill) {
        Ok(()) => notice(reply, Tone::Info, format!("stopping {name}…")),
        Err(err) => notice(reply, Tone::Error, format!("could not stop {name}: {err}")),
    }
    hub.nudge();
}

pub(crate) fn is_stopped(hub: &Hub, agent: AgentId) -> bool {
    matches!(hub.state(agent), Some(AgentState::Exited | AgentState::Lost))
}

const RETIRE_WAIT: Duration = Duration::from_secs(10);
const RETIRE_STEP: Duration = Duration::from_millis(100);

pub(crate) fn retire_agents(hub: &Hub, agents: &[AgentId]) {
    let (quiet, _) = mpsc::channel();
    let trashed = trash::open_records(hub.store().home(), now_ms());
    for agent in agents {
        let Some(record) = hub.record(*agent) else { continue };
        let Some(worktree) = record.worktree.clone() else { continue };
        let mut others: Vec<AgentRecord> =
            hub.store().list_agents().unwrap_or_default().into_iter().filter(|other| other.id != *agent).collect();
        others.extend(trashed.iter().cloned());
        if worktree::used_by(&others, &worktree).is_some() {
            continue;
        }
        if !matches!(
            hub.state(*agent),
            Some(AgentState::Idle | AgentState::Done | AgentState::Exited | AgentState::Lost)
        ) {
            continue;
        }
        if !worktree::nothing_to_review(&worktree).unwrap_or(false) {
            continue;
        }
        if !is_stopped(hub, *agent) {
            if hub.send(*agent, &ClientMsg::Kill).is_err() {
                continue;
            }
            let started = Instant::now();
            while !is_stopped(hub, *agent) && started.elapsed() < RETIRE_WAIT {
                thread::sleep(RETIRE_STEP);
            }
            if !is_stopped(hub, *agent) {
                continue;
            }
        }
        let _ = remove_stopped(hub, record, &quiet);
    }
}

fn changed_files(hub: &Hub, agent: AgentId) -> Option<u32> {
    hub.agent_view(agent).and_then(|view| view.changes).and_then(|changes| u32::try_from(changes.files).ok())
}

fn trashed(hub: &Hub, put: trash::Put, name: String, agents: usize, reply: &Sender<Event>) -> std::io::Result<()> {
    hub.nudge();
    hub.purge_in_background(put.evicted, Some(reply.clone()));
    if let Some(problem) = put.problem {
        notice(reply, Tone::Error, problem);
    }
    if put.over_cap > 0 {
        notice(
            reply,
            Tone::Warn,
            format!("the trash holds {} items past its limit because they have work to review", put.over_cap),
        );
    }
    let _ = reply.send(Event::Reply(BridgeMsg::Trashed { item: put.item, name, agents }));
    Ok(())
}

pub(crate) fn trash_stopped(hub: &Hub, record: AgentRecord, reply: &Sender<Event>) -> std::io::Result<()> {
    let changed = changed_files(hub, record.id);
    hub.settle_spend(&record);
    let put = trash::put(hub.store(), None, &[(record.id, changed)], now_ms()).map_err(std::io::Error::other)?;
    trashed(hub, put, record.name, 1, reply)
}

pub(crate) fn remove_stopped(hub: &Hub, record: AgentRecord, reply: &Sender<Event>) -> std::io::Result<()> {
    hub.settle_spend(&record);
    hub.store().remove_agent(record.id)?;
    hub.nudge();
    if let Some(worktree) = record.worktree {
        let mut users = hub.store().list_agents().unwrap_or_default();
        users.extend(trash::open_records(hub.store().home(), now_ms()));
        if let Some(user) = worktree::used_by(&users, &worktree) {
            notice(reply, Tone::Info, format!("the worktree of {} was kept, #{user} still uses it", record.name));
            return Ok(());
        }
        let (home, reply, name) = (hub.store().home().clone(), reply.clone(), record.name);
        spawn("orkai-pwa-discard", move || {
            if let Err(err) = worktree::discard(&home, &worktree) {
                notice(&reply, Tone::Error, format!("could not delete the worktree of {name}: {err}"));
            }
        });
    }
    Ok(())
}

fn remove(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return notice(reply, Tone::Warn, format!("agent {agent} not found")) };
    if !is_stopped(hub, agent) {
        return notice(reply, Tone::Warn, format!("stop {} before removing it", record.name));
    }
    let name = record.name.clone();
    if let Err(err) = trash_stopped(hub, record, reply) {
        notice(reply, Tone::Error, format!("could not remove {name}: {err}"));
    }
}

fn erase(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return notice(reply, Tone::Warn, format!("agent {agent} not found")) };
    if !is_stopped(hub, agent) {
        return notice(reply, Tone::Warn, format!("stop {} before removing it", record.name));
    }
    let name = record.name.clone();
    match remove_stopped(hub, record, reply) {
        Ok(()) => notice(reply, Tone::Info, format!("{name} removed")),
        Err(err) => notice(reply, Tone::Error, format!("could not remove {name}: {err}")),
    }
}

const SESSION_WAIT: Duration = Duration::from_secs(20);

fn delete_session(hub: &Arc<Hub>, name: String, reply: &Sender<Event>) {
    let members: Vec<AgentRecord> =
        hub.store().list_agents().unwrap_or_default().into_iter().filter(|record| record.session == name).collect();
    let snapshot: Vec<AgentId> = members.iter().map(|member| member.id).collect();
    if members.is_empty() {
        return match hub.store().delete_session(&name) {
            Ok(()) => {
                hub.nudge();
                notice(reply, Tone::Info, format!("session {name} deleted"));
            }
            Err(err) => notice(reply, Tone::Error, err.to_string()),
        };
    }
    for member in members.iter().filter(|member| !is_stopped(hub, member.id)) {
        let _ = hub.send(member.id, &ClientMsg::Kill);
    }
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-trash-session", move || {
        let deadline = Instant::now() + SESSION_WAIT;
        while members.iter().any(|member| !is_stopped(&hub, member.id)) {
            if Instant::now() >= deadline {
                return notice(&reply, Tone::Warn, format!("stop the agents of {name} before deleting it"));
            }
            thread::sleep(DISCARD_POLL);
        }
        if let Err(err) = trash_session(&hub, &name, &snapshot, &reply) {
            notice(&reply, Tone::Error, format!("could not delete {name}: {err}"));
        }
    });
}

pub(crate) fn trash_session(hub: &Hub, name: &str, snapshot: &[AgentId], reply: &Sender<Event>) -> std::io::Result<()> {
    let store = hub.store();
    let session = store.load_sessions()?.into_iter().find(|session| session.name == name);
    let Some(session) = session else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("session {name} not found")));
    };
    let (stopped, newcomers): (Vec<AgentRecord>, Vec<AgentRecord>) = store
        .list_agents()?
        .into_iter()
        .filter(|record| record.session == name)
        .partition(|record| snapshot.contains(&record.id) && is_stopped(hub, record.id));
    let agents: Vec<(AgentId, Option<u32>)> =
        stopped.iter().map(|record| (record.id, changed_files(hub, record.id))).collect();
    if agents.is_empty() {
        return Err(std::io::Error::other(format!("stop the agents of {name} before deleting it")));
    }
    for record in &stopped {
        hub.settle_spend(record);
    }
    let put = trash::put(store, Some(session), &agents, now_ms()).map_err(std::io::Error::other)?;
    let count = put.moved;
    if put.problem.is_none() && newcomers.is_empty() {
        store.delete_session(name)?;
    } else if put.problem.is_none() {
        notice(reply, Tone::Warn, format!("session {name} was kept, agents are running in it"));
    }
    trashed(hub, put, name.to_string(), count, reply)
}

fn send_trash(hub: &Hub, reply: &Sender<Event>) {
    let _ = reply.send(Event::Reply(BridgeMsg::Trash { items: hub.trash_items() }));
}

fn restore_trash(hub: &Hub, id: u64, reply: &Sender<Event>) {
    match trash::restore(hub.store(), id, &hub.routine_session(), now_ms()) {
        Ok(restored) => {
            hub.nudge();
            match restored.problem {
                Some(problem) => notice(reply, Tone::Warn, problem),
                None => notice(reply, Tone::Success, format!("{} restored", restored.name)),
            }
        }
        Err(problem) => notice(reply, Tone::Error, problem),
    }
    send_trash(hub, reply);
}

fn purge_trash(hub: &Hub, claimed: Result<Vec<trash::Entry>, String>, reply: &Sender<Event>) {
    match claimed {
        Ok(claimed) if claimed.is_empty() => {}
        Ok(claimed) => {
            hub.purge_in_background(claimed, Some(reply.clone()));
            notice(reply, Tone::Info, "deleted for good");
        }
        Err(problem) => notice(reply, Tone::Error, problem),
    }
    send_trash(hub, reply);
}

pub(crate) fn rename_agent(hub: &Hub, agent: AgentId, name: &str) -> Result<Option<(String, String)>, String> {
    let name = validate_agent_name(name)?;
    let Ok(mut record) = hub.store().load_agent(agent) else { return Ok(None) };
    let old = std::mem::replace(&mut record.name, name.clone());
    hub.store().save_agent(&record).map_err(|err| format!("rename failed: {err}"))?;
    hub.nudge();
    Ok(Some((old, name)))
}

fn rename(hub: &Hub, agent: AgentId, name: &str, reply: &Sender<Event>) {
    match rename_agent(hub, agent, name) {
        Ok(Some((old, name))) => notice(reply, Tone::Success, format!("{old} is now {name}")),
        Ok(None) => {}
        Err(err) => notice(reply, Tone::Error, err),
    }
}

fn move_agent(hub: &Hub, agent: AgentId, session: &str, reply: &Sender<Event>) {
    match hub.store().move_agent(agent, session) {
        Ok(record) => {
            hub.nudge();
            notice(reply, Tone::Success, format!("{} moved to {session}", record.name));
        }
        Err(err) => notice(reply, Tone::Error, format!("could not move the agent: {err}")),
    }
}

pub fn resolve_dir(path: &str) -> PathBuf {
    let path = path.trim();
    if path.is_empty() {
        return user_home().unwrap_or_else(|| PathBuf::from("."));
    }
    let expanded = expand_tilde(path);
    let absolute = if expanded.is_relative() { user_home().unwrap_or_default().join(expanded) } else { expanded };
    absolute.components().collect()
}

pub fn resolve_attachments(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    if paths.len() > MAX_ATTACHMENTS {
        return Err(format!("a task takes up to {MAX_ATTACHMENTS} attached files"));
    }
    let mut files: Vec<PathBuf> = Vec::with_capacity(paths.len());
    for path in paths {
        let file = expand_tilde(path.trim());
        if path.chars().any(char::is_control) || !file.is_absolute() || !file.is_file() {
            return Err(format!("{} is not a file that can be attached", path.trim()));
        }
        if !files.contains(&file) {
            files.push(file);
        }
    }
    Ok(files)
}

pub fn task_with_attachments(task: &str, files: &[PathBuf]) -> String {
    if files.is_empty() {
        return task.to_string();
    }
    let listed: Vec<String> = files.iter().map(|file| format!("- {}", file.display())).collect();
    format!(
        "{}

{ATTACHMENTS_HEADING}
{}",
        task.trim_end(),
        listed.join(
            "
"
        )
    )
    .trim_start()
    .to_string()
}

pub(crate) struct Launch {
    pub(crate) draft: NewAgent,
    isolate: bool,
    bypass: bool,
    remote_control: bool,
    pub(crate) choice: ModelChoice,
}

impl Launch {
    pub(crate) fn describe(&self) -> String {
        let place = if self.isolate { " in a new worktree" } else { "" };
        let mode = if self.bypass { " with permissions bypassed" } else { "" };
        format!("starting {} {}{place}{mode}…", self.draft.kind.label(), self.draft.name)
    }

    pub(crate) fn run(self, hub: &Hub) -> std::io::Result<AgentRecord> {
        let Launch { draft, isolate, bypass, remote_control, choice } = self;
        let launched = hub.launcher().create(draft, DEFAULT_SIZE, isolate, bypass, remote_control, choice);
        hub.nudge();
        launched
    }
}

pub(crate) fn prepare(hub: &Hub, request: StartRequest) -> Result<Launch, String> {
    prepare_named(hub, request, None)
}

fn prepare_named(hub: &Hub, request: StartRequest, named: Option<String>) -> Result<Launch, String> {
    let StartRequest {
        kind,
        session,
        cwd,
        task,
        worktree,
        bypass,
        remote_control,
        model,
        effort,
        attachments,
        profile,
    } = request;
    if !hub.kinds().contains(&kind) {
        return Err(format!("{} is not installed on {}", kind.label(), hub.host()));
    }
    let cwd = resolve_dir(&cwd);
    if !cwd.is_dir() {
        return Err(format!("{} is not a folder", cwd.display()));
    }
    if !hub.store().load_sessions().is_ok_and(|sessions| sessions.iter().any(|s| s.name == session)) {
        return Err(format!("session {session} does not exist"));
    }
    let files = resolve_attachments(if kind.is_ai() { &attachments } else { &[] })?;
    let profile = match profile {
        Some(id) => Some(hub.profile(id).ok_or_else(|| "that profile no longer exists".to_string())?),
        None => None,
    };
    if let Some(profile) = profile.as_ref().filter(|profile| profile.agent != kind) {
        return Err(format!("the profile {} is for {}, not {}", profile.name, profile.agent.label(), kind.label()));
    }
    let model = model
        .filter(|model| !model.trim().is_empty())
        .or_else(|| profile.as_ref().and_then(|profile| profile.model.clone()));
    let effort = effort
        .filter(|effort| !effort.trim().is_empty())
        .or_else(|| profile.as_ref().and_then(|profile| profile.effort.clone()));
    let model = model.map(|model| model.trim().to_string()).filter(|model| !model.is_empty() && kind.is_ai());
    if model.as_deref().is_some_and(|model| !models::is_valid_id(model)) {
        return Err("that model name is not valid".to_string());
    }
    let effort = effort.map(|effort| effort.trim().to_string()).filter(|effort| !effort.is_empty() && kind.is_ai());
    if effort.as_deref().is_some_and(|effort| !models::is_valid_effort(effort)) {
        return Err("that effort level is not valid".to_string());
    }
    let name = named.unwrap_or_else(|| default_agent_name(kind, &task, |name| hub.name_taken(&session, name)));
    let task = task_with_attachments(&task, &files);
    Ok(Launch {
        draft: NewAgent { session, name, kind, cwd, task },
        isolate: worktree && kind.is_ai(),
        bypass: bypass && kind.is_ai(),
        remote_control: remote_control && kind == AgentKind::Claude,
        choice: ModelChoice { model, effort, profile: profile.map(|profile| profile.usage()), access: None },
    })
}

pub(crate) fn start_bot(hub: &Hub, bot: &Bot, at: u64) -> Result<AgentRecord, String> {
    let session = hub.routine_session();
    let name = routines::agent_name(&bot.name, at, local_offset_ms(at), |name| hub.name_taken(&session, name));
    launch_bot(hub, bot, session, name, bots::task(hub.store().home(), bot))
}

pub(crate) fn start_bot_chat(hub: &Hub, bot: &Bot, task: String) -> Result<AgentRecord, String> {
    let session = hub.routine_session();
    let name = botchat::agent_name(&bot.name, |name| hub.name_taken(&session, name));
    launch_bot(hub, bot, session, name, task)
}

fn launch_bot(hub: &Hub, bot: &Bot, session: String, name: String, task: String) -> Result<AgentRecord, String> {
    let level = bot.effective_autonomy();
    let request = StartRequest {
        kind: bot.agent,
        session,
        cwd: bot.folder.clone(),
        task,
        worktree: true,
        bypass: level == Autonomy::FullAccess,
        remote_control: false,
        model: bot.model.clone(),
        effort: bot.effort.clone(),
        attachments: Vec::new(),
        profile: None,
    };
    let mut launch = prepare_named(hub, request, Some(name))?;
    launch.choice.access = Some(BotAccess {
        level,
        memory: bot.memory.then(|| bot.memory_dir(hub.store().home())),
        connectors: bot.connectors.clone(),
        notes: Vec::new(),
    });
    launch.run(hub).map_err(|err| format!("could not start the agent: {err}"))
}

pub(crate) fn start(hub: &Arc<Hub>, request: StartRequest, reply: &Sender<Event>) {
    let launch = match prepare(hub, request) {
        Ok(launch) => launch,
        Err(err) => return notice(reply, Tone::Error, err),
    };
    notice(reply, Tone::Info, launch.describe());
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-launch", move || match launch.run(&hub) {
        Ok(record) => notice(&reply, Tone::Success, format!("{} {} started", record.kind.label(), record.name)),
        Err(err) => notice(&reply, Tone::Error, format!("could not start the agent: {err}")),
    });
}

fn recover(hub: &Arc<Hub>, session: &str, reply: &Sender<Event>) {
    let records = hub.lost_in(session);
    if records.is_empty() {
        return notice(reply, Tone::Info, "nothing to recover in this session");
    }
    notice(reply, Tone::Info, format!("recovering {} agent(s)…", records.len()));
    relaunch(hub, records, reply);
}

pub fn recover_all(hub: &Arc<Hub>, reply: &Sender<Event>) -> usize {
    let records = hub.lost();
    let count = records.len();
    if count > 0 {
        notice(reply, Tone::Info, format!("recovering {count} interrupted agent(s)…"));
        relaunch(hub, records, reply);
    }
    count
}

fn restart(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    if !is_stopped(hub, agent) {
        return notice(reply, Tone::Error, format!("{} is still running", record.name));
    }
    notice(reply, Tone::Info, format!("restarting {}…", record.name));
    relaunch(hub, vec![record], reply);
}

pub(crate) struct Continuation {
    pub draft: NewAgent,
    pub bypass: bool,
}

pub(crate) fn continuation(hub: &Hub, record: &AgentRecord, kind: AgentKind) -> Continuation {
    let (branch, files) = match &record.worktree {
        Some(worktree) => (Some(worktree.branch.clone()), worktree::files(worktree).unwrap_or_default()),
        None => match worktree::folder(&record.cwd) {
            Ok(folder) => (Some(folder.branch.clone()), worktree::pending(&folder).unwrap_or_default()),
            Err(_) => (None, Vec::new()),
        },
    };
    let screen = preview(hub.store(), record.id, handoff::SCREEN_LINES)
        .map(|preview| {
            let lines: Vec<String> =
                preview.lines.iter().map(|runs| runs.iter().map(|run| run.0.as_str()).collect()).collect();
            lines.join("\n")
        })
        .unwrap_or_default();
    let task = handoff::brief(&Handoff {
        from_id: record.id,
        from_name: &record.name,
        from_kind: record.kind,
        task: &record.task,
        branch: branch.as_deref(),
        files: &files,
        screen: &screen,
    });
    let name = handoff::continuation_name(&record.name, |name| hub.name_taken(&record.session, name));
    Continuation {
        draft: NewAgent { session: record.session.clone(), name, kind, cwd: record.cwd.clone(), task },
        bypass: record.bypass,
    }
}

pub(crate) fn continue_agent(hub: &Arc<Hub>, agent: AgentId, kind: Option<AgentKind>, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    if !record.kind.is_ai() {
        return notice(reply, Tone::Error, format!("{} is not an AI agent", record.name));
    }
    if let Some(next) = live_continuation(hub, &record) {
        return notice(reply, Tone::Warn, format!("{} already continues in #{next}", record.name));
    }
    let kind = match kind {
        Some(kind) if kind.is_ai() && kind != record.kind && hub.kinds().contains(&kind) => kind,
        Some(kind) => return notice(reply, Tone::Error, format!("{} cannot take over {}", kind.label(), record.name)),
        None => match hub.handoff_choices(record.kind).first() {
            Some(choice) => choice.kind,
            None => return notice(reply, Tone::Error, "no other agent has room in its plan"),
        },
    };
    notice(reply, Tone::Info, format!("continuing {} in {}…", record.name, kind.label()));
    let Continuation { draft, bypass } = continuation(hub, &record, kind);
    let name = draft.name.clone();
    match hub.launcher().create_continuing(draft, DEFAULT_SIZE, bypass && kind.is_ai(), false, &record) {
        Ok(started) => {
            mark_continued(hub.store(), agent, started.id);
            notice(
                reply,
                Tone::Success,
                format!("{} {name} continues {} in the same folder", kind.label(), record.name),
            );
        }
        Err(err) => {
            notice(reply, Tone::Error, format!("could not continue {} in {}: {err}", record.name, kind.label()))
        }
    }
    hub.nudge();
}

struct PrAnswer {
    commit: Option<String>,
    title: Option<String>,
    body: Option<String>,
    files: Option<Vec<String>>,
}

fn open_pr(hub: &Arc<Hub>, agent: AgentId, answer: PrAnswer, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    let Some(worktree) = record.worktree.clone() else {
        return notice(reply, Tone::Warn, "this agent does not run in its own worktree");
    };
    if refuse_while_continued(hub, &record, "open the pull request", reply) {
        return;
    }
    if matches!(hub.state(agent), Some(AgentState::Working | AgentState::Paused)) {
        return notice(
            reply,
            Tone::Warn,
            format!("wait for {} to finish (or stop it) before opening a pull request", record.name),
        );
    }
    let reviewing = answer.title.is_none() && answer.commit.is_none();
    if !reviewing {
        notice(reply, Tone::Info, format!("opening a pull request for {}…", worktree.branch));
    }
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-pr", move || {
        let runner = hub.runner();
        let title = pullrequest::title(&record);
        let proposed =
            || pullrequest::body(handoff::original_task(&record.task), &worktree::files(&worktree).unwrap_or_default());
        if reviewing {
            return match pullrequest::preview(runner.as_ref(), &worktree) {
                Ok(pullrequest::Preview::Existing(pr)) => {
                    linked(&hub, &reply, agent, &worktree, pullrequest::Opened { pr, created: false });
                }
                Ok(pullrequest::Preview::Ready(files)) => {
                    let _ = reply.send(Event::Reply(BridgeMsg::PrPreview {
                        agent,
                        message: title.clone(),
                        title,
                        body: proposed(),
                        files,
                    }));
                }
                Err(problem) => pr_problem(&reply, &problem),
            };
        }
        let reviewed = answer.title.is_some();
        let title =
            answer.title.as_deref().map_or(title, |edited| clipped(edited, pullrequest::MAX_EDITED_TITLE_CHARS));
        if title.is_empty() {
            return notice(&reply, Tone::Warn, "the pull request needs a title");
        }
        let body =
            answer.body.as_deref().map_or_else(proposed, |edited| clipped(edited, pullrequest::MAX_EDITED_BODY_CHARS));
        let request = Request {
            title: &title,
            body: &body,
            commit: answer.commit.as_deref(),
            files: answer.files.as_deref(),
            reviewed,
        };
        match pullrequest::open(runner.as_ref(), &worktree, &request) {
            Ok(opened) => linked(&hub, &reply, agent, &worktree, opened),
            Err(problem) => pr_problem(&reply, &problem),
        }
    });
}

fn clipped(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}

fn linked(hub: &Arc<Hub>, reply: &Sender<Event>, agent: AgentId, worktree: &Worktree, opened: pullrequest::Opened) {
    let number = opened.pr.number;
    if let Err(err) = save_pr(hub.store(), agent, opened.pr) {
        return notice(reply, Tone::Error, format!("the pull request #{number} was not recorded: {err}"));
    }
    let text = if opened.created {
        format!("pull request #{number} opened for {}", worktree.branch)
    } else {
        format!("{} already has pull request #{number}", worktree.branch)
    };
    notice(reply, Tone::Success, text);
    hub.check_pull_requests_now();
}

pub(crate) fn save_alerted(store: &Store, agent: AgentId, signature: &str) -> std::io::Result<()> {
    let mut record = store.load_agent(agent)?;
    let Some(pr) = record.pr.as_mut() else { return Ok(()) };
    let signature: String = signature.chars().take(MAX_ALERTED_CHARS).collect();
    let alerted = (!signature.is_empty()).then_some(signature);
    if pr.alerted == alerted {
        return Ok(());
    }
    pr.alerted = alerted;
    store.save_agent(&record)
}

fn pr_problem(reply: &Sender<Event>, problem: &Problem) {
    match problem {
        Problem::Missing | Problem::SignedOut => notice(reply, Tone::Warn, problem.to_string()),
        Problem::Failed(text) => notice(reply, Tone::Error, format!("could not open a pull request: {text}")),
    }
}

pub(crate) fn save_pr(store: &Store, agent: AgentId, pr: crate::model::PullRequest) -> std::io::Result<()> {
    let mut record = store.load_agent(agent)?;
    record.pr = Some(pr);
    store.save_agent(&record)
}

pub(crate) fn live_continuation(hub: &Hub, record: &AgentRecord) -> Option<AgentId> {
    handoff::live_continuation(record, |id| hub.state(id))
}

fn refuse_while_continued(hub: &Hub, record: &AgentRecord, action: &str, reply: &Sender<Event>) -> bool {
    let Some(next) = live_continuation(hub, record) else { return false };
    notice(
        reply,
        Tone::Warn,
        format!("{} continues in #{next}, which uses the same folder; {action} from #{next} instead", record.name),
    );
    true
}

pub fn mark_continued(store: &Store, from: AgentId, to: AgentId) {
    if let Ok(mut record) = store.load_agent(from) {
        record.continued_in = Some(to);
        let _ = store.save_agent(&record);
    }
}

fn relaunch(hub: &Arc<Hub>, records: Vec<AgentRecord>, reply: &Sender<Event>) {
    let mut claimed = Vec::new();
    for record in records {
        match hub.try_relaunch(record.id) {
            Some(guard) => claimed.push((record, guard)),
            None => notice(reply, Tone::Info, format!("{} is already starting", record.name)),
        }
    }
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-recover", move || {
        for (mut record, _guard) in claimed {
            if let Err(err) = hub.launcher().start(&mut record, LaunchMode::Resume, DEFAULT_SIZE) {
                notice(&reply, Tone::Error, format!("could not recover {}: {err}", record.name));
            }
        }
        hub.nudge();
    });
}

pub fn list_folders(path: &str, hidden: bool, with_places: bool, seq: u64) -> BridgeMsg {
    let dir = resolve_dir(path);
    let listing = crate::folders::list(&dir, hidden);
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    BridgeMsg::Folders {
        seq,
        path: text(&dir),
        parent: dir.parent().map(text),
        dirs: listing.dirs.into_iter().map(|(name, path, git)| Dir { path: text(&path), name, git }).collect(),
        repo: dir.ancestors().find(|folder| crate::folders::is_repo(folder)).map(text),
        missing: !dir.is_dir(),
        truncated: listing.truncated,
        places: with_places.then(|| {
            crate::folders::places()
                .into_iter()
                .map(|place| PlaceView { kind: place.kind, name: place.name, path: text(&place.path) })
                .collect()
        }),
    }
}

fn folders(path: &str, hidden: bool, places: bool, seq: u64, reply: &Sender<Event>) {
    let (path, reply) = (path.to_string(), reply.clone());
    spawn("orkai-pwa-folders", move || {
        let _ = reply.send(Event::Reply(list_folders(&path, hidden, places, seq)));
    });
}

fn folder_search(root: String, query: String, hidden: bool, seq: u64, reply: &Sender<Event>) {
    let reply = reply.clone();
    spawn("orkai-pwa-folder-search", move || {
        let dir = resolve_dir(&root);
        let (hits, truncated) = crate::folders::search(&dir, &query, hidden);
        let hits = hits
            .into_iter()
            .map(|hit| FolderHit {
                name: hit.name,
                path: hit.path.to_string_lossy().into_owned(),
                rel: hit.rel,
                git: hit.git,
                repo: hit.repo.map(|repo| repo.to_string_lossy().into_owned()),
            })
            .collect();
        let _ = reply.send(Event::Reply(BridgeMsg::FolderSearch {
            seq,
            root: dir.to_string_lossy().into_owned(),
            query,
            hits,
            truncated,
        }));
    });
}

pub fn made_folder(parent: &str, name: &str, seq: u64) -> BridgeMsg {
    let parent = resolve_dir(parent);
    let made = crate::folders::make(&parent, name);
    let path = made.as_ref().map_or_else(|_| parent.join(name), PathBuf::clone);
    BridgeMsg::FolderMade { seq, path: path.to_string_lossy().into_owned(), problem: made.err() }
}

fn make_folder(parent: &str, name: &str, seq: u64, reply: &Sender<Event>) {
    let (parent, name, reply) = (parent.to_string(), name.to_string(), reply.clone());
    spawn("orkai-pwa-make-folder", move || {
        let _ = reply.send(Event::Reply(made_folder(&parent, &name, seq)));
    });
}

fn pr_comments(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else {
        return notice(reply, Tone::Warn, "that agent no longer exists");
    };
    let Some(worktree) = record.worktree.clone() else {
        return notice(reply, Tone::Warn, "this agent does not run in its own worktree");
    };
    let Some(pr) = record.pr.clone() else {
        return notice(reply, Tone::Warn, "this agent has no open pull request");
    };
    if refuse_while_continued(hub, &record, "send review comments", reply) {
        return;
    }
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-pr-comments", move || {
        let runner = hub.runner();
        let comments = match pullrequest::review_comments(runner.as_ref(), &worktree.path, pr.number) {
            Ok(comments) => comments,
            Err(problem) => return pr_problem(&reply, &problem),
        };
        if comments.is_empty() {
            return notice(&reply, Tone::Info, format!("no open review comments on PR #{}", pr.number));
        }
        let task = pullrequest::review_task(pr.number, &comments);
        match queue::enqueue_unique(&hub, agent, &task) {
            Ok(true) => notice(
                &reply,
                Tone::Success,
                format!("asked {} to address {} review comments on PR #{}", record.name, comments.len(), pr.number),
            ),
            Ok(false) => {
                notice(&reply, Tone::Info, "these review comments are already queued or were just sent to this agent")
            }
            Err(problem) => notice(&reply, Tone::Warn, problem),
        }
    });
}

fn cross_review(hub: &Arc<Hub>, agent: AgentId, reviewer: &str, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    let Some(worktree) = record.worktree.as_ref() else {
        return notice(reply, Tone::Error, format!("{} has no worktree to review", record.name));
    };
    let reviewed = hub.live_status(agent).map_or(record.kind, |status| status.running_kind(record.kind));
    let kinds = hub.kinds();
    let kind = if reviewer.trim().is_empty() {
        match reviewer_for(reviewed, &kinds) {
            Some(kind) => kind,
            None => return notice(reply, Tone::Error, "install an AI agent to review the work"),
        }
    } else {
        match AgentKind::parse(reviewer).filter(|kind| kind.is_ai()) {
            Some(kind) => kind,
            None => return notice(reply, Tone::Error, format!("{reviewer} cannot review: name an AI agent")),
        }
    };
    start(
        hub,
        StartRequest {
            kind,
            session: record.session.clone(),
            cwd: record.cwd.to_string_lossy().into_owned(),
            task: review_task(worktree),
            worktree: false,
            bypass: false,
            remote_control: false,
            model: None,
            effort: None,
            attachments: Vec::new(),
            profile: None,
        },
        reply,
    );
}

struct SkillRun {
    kind: AgentKind,
    session: String,
    cwd: String,
    name: String,
    args: String,
    worktree: bool,
    bypass: bool,
    remote_control: bool,
    model: Option<String>,
    effort: Option<String>,
}

fn list_skills(kind: AgentKind, cwd: &str, reply: &Sender<Event>) {
    let (dir, cwd, reply) = (resolve_dir(cwd), cwd.to_string(), reply.clone());
    spawn("orkai-pwa-skills", move || {
        let skills = skills::discover(kind, &dir)
            .into_iter()
            .map(|skill| SkillView { name: skill.name, owner: skill.owner })
            .collect();
        let _ = reply.send(Event::Reply(BridgeMsg::Skills { kind, cwd, skills }));
    });
}

fn list_models(kind: AgentKind, reply: &Sender<Event>) {
    let reply = reply.clone();
    spawn("orkai-pwa-models", move || {
        let models = models::available(kind)
            .into_iter()
            .map(|model| ModelView {
                id: model.id,
                name: model.name,
                description: model.description,
                efforts: model
                    .efforts
                    .into_iter()
                    .map(|effort| EffortView { id: effort.id, name: effort.name, description: effort.description })
                    .collect(),
                default_effort: model.default_effort,
            })
            .collect();
        let _ = reply.send(Event::Reply(BridgeMsg::Models { kind, models }));
    });
}

fn run_skill(hub: &Arc<Hub>, run: SkillRun, reply: &Sender<Event>) {
    let found = skills::discover(run.kind, &resolve_dir(&run.cwd))
        .into_iter()
        .find(|skill| skill.name.eq_ignore_ascii_case(&run.name));
    let Some(skill) = found else {
        return notice(reply, Tone::Error, format!("unknown command /{} — try /help", run.name));
    };
    let task = skills::invocation(run.kind, &skill, &run.args);
    let request = StartRequest {
        kind: run.kind,
        session: run.session,
        cwd: run.cwd,
        task,
        worktree: run.worktree,
        bypass: run.bypass,
        remote_control: run.remote_control,
        model: run.model,
        effort: run.effort,
        attachments: Vec::new(),
        profile: None,
    };
    start(hub, request, reply);
}

pub fn race_kinds(kinds: &[AgentKind], installed: &[AgentKind]) -> Result<(), String> {
    if kinds.len() < 2 || kinds.len() > MAX_RACERS {
        return Err(format!("a race takes 2 to {MAX_RACERS} agents"));
    }
    match kinds.iter().find(|kind| !kind.is_ai() || !installed.contains(kind)) {
        Some(kind) => Err(format!("{} cannot race here", kind.label())),
        None => Ok(()),
    }
}

pub fn race_entries(
    known: &profiles::Profiles,
    racers: Vec<Racer>,
) -> Result<Vec<(AgentKind, Option<Profile>)>, String> {
    racers
        .into_iter()
        .map(|racer| match racer {
            Racer::Kind(kind) => Ok((kind, None)),
            Racer::Profile(name) => known
                .by_handle(&name)
                .map(|profile| (profile.agent, Some(profile.clone())))
                .ok_or_else(|| format!("there is no profile called @{name}")),
        })
        .collect()
}

fn race(
    hub: &Arc<Hub>,
    session: String,
    cwd: &str,
    line: &str,
    bypass: bool,
    remote_control: bool,
    reply: &Sender<Event>,
) {
    let racers = parse_racers(line)
        .or_else(|| parse_race(line).map(|(kinds, task)| (kinds.into_iter().map(Racer::Kind).collect(), task)));
    let Some((racers, task)) = racers else {
        return notice(
            reply,
            Tone::Error,
            format!("usage: /race <agent,agent…|@profile…> <task>, 2 to {MAX_RACERS} AI agents"),
        );
    };
    let entries = match race_entries(&hub.profiles(), racers) {
        Ok(entries) => entries,
        Err(err) => return notice(reply, Tone::Error, err),
    };
    let kinds: Vec<AgentKind> = entries.iter().map(|(kind, _)| *kind).collect();
    if let Err(err) = race_kinds(&kinds, &hub.kinds()) {
        return notice(reply, Tone::Error, err);
    }
    let cwd = resolve_dir(cwd);
    if let Err(err) = worktree::toplevel(&cwd) {
        return notice(reply, Tone::Error, format!("{err}; each agent of a race works in its own worktree"));
    }
    let race = now_ms();
    let mut chosen: Vec<String> = Vec::new();
    let mut drafts = Vec::new();
    for (kind, profile) in entries {
        let who = profile.as_ref().map_or_else(|| kind.label().to_string(), |profile| profile.name.clone());
        let text = format!("{who} {task}");
        let name =
            default_agent_name(kind, &text, |name| hub.name_taken(&session, name) || chosen.iter().any(|c| c == name));
        chosen.push(name.clone());
        let choice = ModelChoice {
            model: profile.as_ref().and_then(|profile| profile.model.clone()),
            effort: profile.as_ref().and_then(|profile| profile.effort.clone()),
            profile: profile.map(|profile| profile.usage()),
            access: None,
        };
        drafts.push((NewAgent { session: session.clone(), name, kind, cwd: cwd.clone(), task: task.clone() }, choice));
    }
    notice(reply, Tone::Info, format!("racing {} in their own worktrees…", chosen.join(", ")));
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-race", move || {
        for (draft, choice) in drafts {
            let bypass = bypass && draft.kind.is_ai();
            let remote_control = remote_control && draft.kind == AgentKind::Claude;
            let name = draft.name.clone();
            if let Err(err) = hub.launcher().create_in_race(draft, DEFAULT_SIZE, bypass, remote_control, race, choice) {
                notice(&reply, Tone::Error, format!("could not start {name}: {err}"));
            }
            hub.nudge();
        }
    });
}

fn compare(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let members = hub.race_members(agent);
    if members.len() < 2 {
        return notice(reply, Tone::Error, "this agent is not racing others (start a race with /race)");
    }
    let title =
        members.iter().find(|record| record.id == agent).map(|record| first_line(&record.task)).unwrap_or_default();
    let entries: Vec<(String, crate::model::Worktree)> = members
        .into_iter()
        .filter_map(|record| {
            let status = hub.live_status(record.id);
            let kind = status.as_ref().map_or(record.kind, |status| status.running_kind(record.kind));
            let state = hub.state(record.id).unwrap_or(AgentState::Idle);
            let header =
                race_header(record.id, &record.name, kind, state, status.as_ref().and_then(|s| s.test.as_deref()));
            Some((header, record.worktree?))
        })
        .collect();
    let reply = reply.clone();
    spawn("orkai-pwa-compare", move || {
        let mut out = Vec::new();
        for (header, worktree) in entries {
            out.extend_from_slice(header.as_bytes());
            match worktree::summary(&worktree) {
                Ok(summary) if summary.is_empty() => out.extend_from_slice(b" no changes yet\n"),
                Ok(summary) => out.extend_from_slice(&summary),
                Err(err) => out.extend_from_slice(format!(" could not read the changes: {err}\n").as_bytes()),
            }
            out.extend_from_slice(b"\n");
        }
        let (text, _) = clip(&out, MAX_DIFF_BYTES);
        let _ = reply.send(Event::Reply(BridgeMsg::Compare { agent, title, text }));
    });
}

fn pick(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let members = hub.race_members(agent);
    if members.len() < 2 {
        return notice(reply, Tone::Error, "this agent is not racing others (start a race with /race)");
    }
    let losers: Vec<AgentId> = members.iter().map(|record| record.id).filter(|id| *id != agent).collect();
    merge_then(hub, agent, reply, move |hub, reply| {
        for loser in losers {
            discard(hub, loser, reply);
        }
    });
}

fn discard(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    if matches!(hub.state(agent), Some(AgentState::Exited | AgentState::Lost)) {
        return remove(hub, agent, reply);
    }
    let _ = hub.send(agent, &ClientMsg::Kill);
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-discard-loser", move || {
        let deadline = std::time::Instant::now() + DISCARD_WAIT;
        while std::time::Instant::now() < deadline {
            if matches!(hub.state(agent), Some(AgentState::Exited | AgentState::Lost)) {
                return remove(&hub, agent, &reply);
            }
            thread::sleep(DISCARD_POLL);
        }
        notice(&reply, Tone::Warn, format!("#{agent} did not stop; remove it by hand"));
    });
}

fn trust(hub: &Hub, cwd: &str, confirmed: Option<String>, reply: &Sender<Event>) {
    let repo = match worktree::toplevel(&resolve_dir(cwd)) {
        Ok(repo) => repo,
        Err(err) => return notice(reply, Tone::Error, err.to_string()),
    };
    let shown = repo.display().to_string();
    let loaded = match project::load(&repo) {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return notice(reply, Tone::Info, format!("{shown} has no {}", project::FILE)),
        Err(err) => return notice(reply, Tone::Error, err.to_string()),
    };
    let Some(command) = loaded.config.test_command().map(str::to_string) else {
        return notice(reply, Tone::Info, format!("the {} of {shown} has no test command", project::FILE));
    };
    if project::is_trusted(hub.store().home(), &loaded) {
        return notice(reply, Tone::Info, format!("Octo already runs {command} for {shown}"));
    }
    match confirmed {
        None => {
            let _ = reply.send(Event::Reply(BridgeMsg::TrustAsk { cwd: cwd.to_string(), repo: shown, command }));
        }
        Some(asked) if asked != command => {
            notice(reply, Tone::Error, format!("the test command of {shown} changed; check it again"));
        }
        Some(_) => match project::trust(hub.store().home(), &loaded) {
            Ok(()) => notice(reply, Tone::Success, format!("agents in worktrees now run {command} after each turn")),
            Err(err) => notice(reply, Tone::Error, format!("could not trust {}: {err}", loaded.path.display())),
        },
    }
}

fn tests(hub: &Hub, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    let Some(test) = hub.live_status(agent).and_then(|status| status.test) else {
        return notice(reply, Tone::Info, format!("{} has not run tests yet", record.name));
    };
    let path = hub.store().home().test_log(agent);
    let (store_path, reply) = (path, reply.clone());
    spawn("orkai-pwa-tests", move || {
        let truncated = std::fs::metadata(&store_path).is_ok_and(|meta| meta.len() > MAX_DIFF_BYTES as u64);
        let text = String::from_utf8_lossy(&read_tail(&store_path, MAX_DIFF_BYTES)).into_owned();
        let _ = reply.send(Event::Reply(BridgeMsg::Tests {
            agent,
            command: test.command,
            state: test.state,
            text,
            truncated,
        }));
    });
}

pub fn overlaps_with(
    agent: AgentId,
    mine: &worktree::Changes,
    others: &[(AgentId, String, worktree::Changes)],
) -> Vec<OverlapView> {
    others
        .iter()
        .filter(|(id, _, _)| *id != agent)
        .filter_map(|(id, name, changes)| {
            let paths: Vec<String> = mine.paths.intersection(&changes.paths).cloned().collect();
            (!paths.is_empty()).then(|| OverlapView { agent: *id, name: name.clone(), paths })
        })
        .collect()
}

fn describe(hub: &Hub, record: &AgentRecord) -> Details {
    let agent = record.id;
    let status = hub.live_status(agent);
    let state = hub.state(agent).unwrap_or(AgentState::Idle);
    let kind = status.as_ref().map_or(record.kind, |status| status.running_kind(record.kind));
    let child_pid = hub.child_pid(agent);
    let parent =
        status.as_ref().and_then(|status| subagents::parent_of(record, kind, status.nested.as_ref(), state, child_pid));
    let subagents = parent
        .map(|parent| SubagentWatcher::new(launch::claude_home(), launch::codex_home()).scan(&[parent], now_ms()))
        .and_then(|mut found| found.remove(&agent))
        .unwrap_or_default()
        .into_iter()
        .map(|sub| SubagentView {
            role: sub.role,
            description: sub.description,
            activity: sub.activity,
            started_at: sub.started_at_ms,
        })
        .collect();
    let mut details = Details {
        agent,
        subagents,
        test: status.and_then(|status| status.test).map(|test| TestView {
            state: test.state,
            command: test.command,
            started_at: test.started_at_ms,
            finished_at: test.finished_at_ms,
            code: test.code,
        }),
        ..Details::default()
    };
    let Some(mine) = record.worktree.as_ref() else {
        let folder = worktree::folder(&record.cwd).ok();
        details.changes = folder.as_ref().and_then(|folder| worktree::pending(folder).ok()).map(file_views);
        details.commits = folder.and_then(|folder| worktree::log(&folder.repo, None).ok()).map(commit_views);
        return details;
    };
    details.commits = worktree::log(&mine.path, Some(&mine.base)).ok().map(commit_views);
    let Ok(files) = worktree::files(mine) else { return details };
    let changes = worktree::Changes {
        files: files.len(),
        insertions: files.iter().map(|file| file.insertions).sum(),
        deletions: files.iter().map(|file| file.deletions).sum(),
        paths: files.iter().flat_map(|file| file.renamed_from.iter().chain([&file.path])).cloned().collect(),
    };
    let repo = crate::paths::normalize_for_compare(&mine.repo);
    let others: Vec<(AgentId, String, worktree::Changes)> = hub
        .worktrees()
        .into_iter()
        .filter(|(id, _, worktree)| *id != agent && crate::paths::normalize_for_compare(&worktree.repo) == repo)
        .filter_map(|(id, name, worktree)| worktree::changes(&worktree).ok().map(|changes| (id, name, changes)))
        .collect();
    details.overlaps = overlaps_with(agent, &changes, &others);
    details.changes = Some(file_views(files));
    details
}

fn file_views(files: Vec<worktree::FileChange>) -> Vec<FileView> {
    files
        .into_iter()
        .map(|file| FileView { path: file.path, insertions: file.insertions, deletions: file.deletions })
        .collect()
}

fn commit_views(commits: Vec<worktree::Commit>) -> Vec<CommitView> {
    commits
        .into_iter()
        .map(|commit| CommitView {
            hash: commit.hash,
            subject: commit.subject,
            author: commit.author,
            at: commit.at_ms,
            on_branch: commit.on_branch,
        })
        .collect()
}

fn details(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-details", move || {
        let _ = reply.send(Event::Reply(BridgeMsg::Details(describe(&hub, &record))));
    });
}

pub(crate) fn claude_transcript_of(hub: &Hub, record: &AgentRecord) -> Option<(String, PathBuf)> {
    let status = hub.live_status(record.id);
    let kind = status.as_ref().map_or(record.kind, |status| status.running_kind(record.kind));
    if kind != AgentKind::Claude {
        return None;
    }
    let home = launch::claude_home()?;
    let nested = status.as_ref().and_then(|status| status.nested.as_ref());
    let pid = nested.map_or(hub.child_pid(record.id), |nested| Some(nested.pid));
    let session = pid
        .and_then(|pid| crate::holder::nested::claude_session(&home, pid))
        .or_else(|| nested.map_or(record.conversation_id.clone(), |nested| nested.conversation_id.clone()))?;
    let cwd = nested.and_then(|nested| nested.cwd.clone()).unwrap_or_else(|| record.cwd.clone());
    let path = chat::claude_transcript(&home, &cwd, &session)?;
    Some((session, path))
}

fn chat_page(hub: &Hub, record: &AgentRecord, known: Option<&str>, from: u64) -> Option<(String, ChatPage)> {
    let (session, path) = claude_transcript_of(hub, record)?;
    let from = if known == Some(session.as_str()) { from } else { 0 };
    Some((session, chat::read_claude(&path, from)))
}

fn chat(hub: &Arc<Hub>, agent: AgentId, session: Option<String>, from: u64, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-chat", move || {
        let message = match chat_page(&hub, &record, session.as_deref(), from) {
            Some((session, page)) => {
                BridgeMsg::Chat { agent, session: Some(session), next: page.next, reset: page.reset, items: page.items }
            }
            None => BridgeMsg::Chat { agent, session: None, next: 0, reset: true, items: Vec::new() },
        };
        let _ = reply.send(Event::Reply(message));
    });
}

pub fn peek_bounds(agents: Vec<AgentId>, rows: u16) -> (Vec<AgentId>, u16) {
    (agents.into_iter().take(MAX_PEEK_AGENTS).collect(), rows.clamp(1, MAX_PEEK_ROWS))
}

pub fn tail(screen: &vt100::Screen, rows: u16) -> Vec<Vec<Run>> {
    let (height, _) = screen.size();
    let lines: Vec<Vec<Run>> = (0..height).map(|row| screen::row(screen, row)).collect();
    let end = lines.iter().rposition(|runs| !runs.is_empty()).map_or(0, |last| last + 1);
    lines[end.saturating_sub(usize::from(rows))..end].to_vec()
}

pub(crate) fn preview(store: &Store, agent: AgentId, rows: u16) -> Option<Preview> {
    let runtime = store.read_runtime(agent).ok().flatten()?;
    let snapshot = client::peek(&runtime).ok()?;
    let mut parser = vt100::Parser::new(snapshot.size.rows, snapshot.size.cols, 0);
    parser.process(&snapshot.data);
    Some(Preview { agent, lines: tail(parser.screen(), rows) })
}

fn peek(hub: &Hub, agents: Vec<AgentId>, rows: u16, reply: &Sender<Event>) {
    let (agents, rows) = peek_bounds(agents, rows);
    let (store, reply) = (hub.store().clone(), reply.clone());
    spawn("orkai-pwa-peek", move || {
        let previews = thread::scope(|scope| {
            let jobs: Vec<_> = agents.iter().map(|agent| scope.spawn(|| preview(&store, *agent, rows))).collect();
            jobs.into_iter().filter_map(|job| job.join().ok().flatten()).collect()
        });
        let _ = reply.send(Event::Reply(BridgeMsg::Peek { previews }));
    });
}

fn screen_lines(store: &Store, agent: AgentId) -> Option<Vec<String>> {
    let runtime = store.read_runtime(agent).ok().flatten()?;
    Some(lines_of(&client::peek(&runtime).ok()?))
}

fn lines_of(snapshot: &Snapshot) -> Vec<String> {
    let mut parser = vt100::Parser::new(snapshot.size.rows, snapshot.size.cols, HOLDER_SCROLLBACK);
    parser.process(&snapshot.data);
    termfmt::transcript(parser.screen_mut())
}

fn search_screens(hub: &Hub, records: &[AgentRecord], stop: &dyn Fn() -> bool) -> search::Screens {
    let store = hub.store();
    let mut screens = search::Screens::new();
    for chunk in records.chunks(SEARCH_SCREENS_AT_ONCE) {
        if stop() {
            break;
        }
        let read: Vec<(AgentId, Option<Vec<String>>)> = thread::scope(|scope| {
            let jobs: Vec<_> =
                chunk.iter().map(|record| scope.spawn(|| (record.id, screen_lines(store, record.id)))).collect();
            jobs.into_iter().filter_map(|job| job.join().ok()).collect()
        });
        screens.extend(read.into_iter().filter_map(|(agent, lines)| Some((agent, lines?))));
    }
    screens
}

fn search_target(
    record: &AgentRecord,
    homes: (Option<&std::path::Path>, Option<&std::path::Path>),
    stop: &dyn Fn() -> bool,
) -> Target {
    let log = match (&record.conversation_id, tokens::has_text_log(record.kind)) {
        (Some(session), true) => tokens::known_file(&record.tokens, session).or_else(|| {
            (!stop())
                .then(|| tokens::locate(record.kind, &record.cwd, session, record.created_at_ms, homes.0, homes.1))
                .flatten()
        }),
        _ => None,
    };
    Target { agent: record.id, kind: record.kind, log }
}

fn send_spend(hub: &Arc<Hub>, from: Option<String>, to: Option<String>, days: Option<u32>, reply: &Sender<Event>) {
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-spend", move || {
        let home = hub.store().home();
        let today = spend::day_text(now_ms());
        let report = spendreport::resolve(from.as_deref(), to.as_deref(), days, &today).and_then(|(from, to)| {
            let mut alive: HashSet<AgentId> =
                hub.store().list_agents().unwrap_or_default().iter().map(|record| record.id).collect();
            alive.extend(trash::open_records(home, now_ms()).iter().map(|record| record.id));
            let names: HashMap<String, String> =
                hub.bots().bots().iter().map(|bot| (bot.id.to_string(), bot.name.clone())).collect();
            spendreport::build(home, &Prices::load(home), &from, &to, &alive, &names)
        });
        match report {
            Ok(report) => {
                let _ = reply.send(Event::Reply(BridgeMsg::Spend(Box::new(report))));
            }
            Err(err) => notice(&reply, Tone::Error, err.to_string()),
        }
    });
}

pub(crate) fn search(hub: &Arc<Hub>, client: u64, id: u64, query: String, want: Want, reply: &Sender<Event>) {
    let ticket = hub.begin_search(client, want, &query);
    let (hub, reply) = (Arc::clone(hub), reply.clone());
    spawn("orkai-pwa-search", move || {
        let deadline = Instant::now() + SEARCH_DEADLINE;
        let stop = || Instant::now() >= deadline || hub.search_superseded(client, want, ticket);
        let records = hub.recent_records(MAX_SEARCH_AGENTS);
        let screens = search_screens(&hub, &records, &stop);
        let (claude, codex) = (launch::claude_home(), launch::codex_home());
        let targets: Vec<Target> =
            records.iter().map(|record| search_target(record, (claude.as_deref(), codex.as_deref()), &stop)).collect();
        let found = search::run(&query, want.per_agent(), &targets, &screens, deadline, &|| {
            hub.search_superseded(client, want, ticket)
        });
        let _ = reply.send(Event::Reply(BridgeMsg::SearchResults {
            id,
            hits: found.hits,
            truncated: found.truncated,
            searched: if want == Want::Agents { found.searched } else { Vec::new() },
        }));
    });
}

pub fn clip(text: &[u8], limit: usize) -> (String, bool) {
    if text.len() <= limit {
        return (String::from_utf8_lossy(text).into_owned(), false);
    }
    let mut end = limit;
    while end > 0 && (text[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    (String::from_utf8_lossy(&text[..end]).into_owned(), true)
}

fn diff(hub: &Hub, agent: AgentId, reply: &Sender<Event>) {
    let Some(record) = hub.record(agent) else { return };
    let reply = reply.clone();
    spawn("orkai-pwa-diff", move || {
        let read = match record.worktree {
            Some(worktree) => worktree::diff(&worktree).map(|bytes| (worktree.branch, bytes)),
            None => worktree::folder(&record.cwd)
                .and_then(|folder| worktree::pending_diff(&folder).map(|bytes| (folder.branch, bytes))),
        };
        match read {
            Ok((branch, bytes)) => {
                let (text, truncated) = clip(&bytes, MAX_DIFF_BYTES);
                let _ = reply.send(Event::Reply(BridgeMsg::Diff { agent, branch, text, truncated }));
            }
            Err(err) => notice(&reply, Tone::Error, format!("could not read the changes: {err}")),
        }
    });
}

fn merge(hub: &Arc<Hub>, agent: AgentId, reply: &Sender<Event>) {
    match hub.record(agent) {
        Some(record) if record.worktree.is_none() => commit(hub, record, reply),
        _ => merge_then(hub, agent, reply, |_, _| {}),
    }
}

fn commit(hub: &Hub, record: AgentRecord, reply: &Sender<Event>) {
    if refuse_while_continued(hub, &record, "commit", reply) {
        return;
    }
    if matches!(hub.state(record.id), Some(AgentState::Working | AgentState::Paused)) {
        return notice(reply, Tone::Warn, format!("wait for {} to finish (or stop it) before committing", record.name));
    }
    notice(reply, Tone::Info, format!("committing what is pending in the folder of {}…", record.name));
    let (reply, message) = (reply.clone(), merge_message(&record));
    spawn("orkai-pwa-commit", move || {
        match worktree::folder(&record.cwd).and_then(|folder| worktree::commit(&folder, &message)) {
            Ok(Some(done)) => notice(&reply, Tone::Success, format!("committed to {} as {}", done.branch, done.tip)),
            Ok(None) => notice(&reply, Tone::Info, "nothing is pending to commit"),
            Err(err) => notice(&reply, Tone::Error, format!("commit failed: {err}")),
        }
    });
}

fn merge_then(
    hub: &Arc<Hub>,
    agent: AgentId,
    reply: &Sender<Event>,
    after: impl FnOnce(&Arc<Hub>, &Sender<Event>) + Send + 'static,
) {
    let Some(record) = hub.record(agent) else { return };
    let Some(worktree) = record.worktree.clone() else {
        return notice(reply, Tone::Warn, "this agent does not run in its own worktree");
    };
    if refuse_while_continued(hub, &record, "merge", reply) {
        return;
    }
    if matches!(hub.state(agent), Some(AgentState::Working | AgentState::Paused)) {
        return notice(reply, Tone::Warn, format!("wait for {} to finish (or stop it) before merging", record.name));
    }
    notice(reply, Tone::Info, format!("merging {}…", worktree.branch));
    let (hub, reply, message) = (Arc::clone(hub), reply.clone(), merge_message(&record));
    spawn("orkai-pwa-merge", move || {
        let merged = match worktree::merge(&worktree, &message) {
            Ok(merged) => merged,
            Err(err) => return notice(&reply, Tone::Error, format!("merge failed: {err}")),
        };
        let store = hub.store();
        let saved = store.load_agent(agent).and_then(|mut record| {
            if let Some(worktree) = record.worktree.as_mut() {
                worktree.base = merged.tip.clone();
            }
            store.save_agent(&record)
        });
        let text = match saved {
            Err(err) => {
                return notice(&reply, Tone::Error, format!("{} was merged, but not recorded: {err}", worktree.branch));
            }
            Ok(()) if merged.up_to_date => format!("{} had nothing new for {}", worktree.branch, merged.target),
            Ok(()) => format!("{} merged into {}", worktree.branch, merged.target),
        };
        notice(&reply, Tone::Success, text);
        hub.nudge();
        after(&hub, &reply);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_telegram_token_and_the_link_code_are_taken_from_this_computer_only() {
        let dir = std::env::temp_dir().join(format!(
            "octo-actions-telegram-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        let hub = Hub::open(&crate::paths::Home::at(dir.join("home"))).unwrap();
        for message in [PhoneMsg::SetTelegramToken { token: ApiKey::new("1:abc") }, PhoneMsg::TelegramLink] {
            let (reply, replies) = mpsc::channel();
            handle_from(&hub, message, &reply, Origin::Remote);
            drop(reply);
            let seen: Vec<Event> = replies.iter().collect();
            assert!(
                matches!(seen.as_slice(), [Event::Reply(BridgeMsg::Notice { tone: Tone::Warn, text })] if text == REMOTE_TELEGRAM)
            );
        }
        assert!(!crate::channels::path(hub.store().home()).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn texts(lines: &[Vec<Run>]) -> Vec<String> {
        lines.iter().map(|runs| runs.iter().map(|run| run.0.as_str()).collect()).collect()
    }

    #[test]
    fn a_preview_keeps_the_last_lines_and_drops_the_blank_rows_below_them() {
        let mut parser = vt100::Parser::new(10, 40, 0);
        parser.process(b"one\r\ntwo\r\n\r\nfour\r\nfive");
        assert_eq!(texts(&tail(parser.screen(), 3)), ["", "four", "five"]);
        assert_eq!(texts(&tail(parser.screen(), 9)), ["one", "two", "", "four", "five"]);
        assert!(tail(vt100::Parser::new(10, 40, 0).screen(), 4).is_empty());
    }

    #[test]
    fn what_scrolled_away_and_what_is_on_screen_are_searched_as_numbered_lines() {
        let mut parser = vt100::Parser::new(4, 30, HOLDER_SCROLLBACK);
        let said: Vec<String> = (0..12).map(|n| format!("line {n} stripe")).collect();
        parser.process(said.join("\r\n").as_bytes());
        let snapshot =
            Snapshot { size: crate::protocol::TermSize::new(4, 30), data: termfmt::snapshot(parser.screen_mut()) };
        let lines = lines_of(&snapshot);
        assert_eq!(lines, said, "the history and the screen, in order, one entry per row");
        let found = search::run(
            "line 3",
            1,
            &[Target { agent: 1, kind: AgentKind::Terminal, log: None }],
            &search::Screens::from([(1, lines)]),
            Instant::now() + Duration::from_secs(5),
            &|| false,
        );
        assert_eq!((found.hits[0].line, found.hits[0].snippet.as_str()), (Some(3), "line 3 stripe"));
    }

    #[test]
    fn a_peek_asks_for_a_bounded_number_of_agents_and_lines() {
        let (agents, rows) = peek_bounds((1..=100).collect(), 500);
        assert_eq!(agents.len(), MAX_PEEK_AGENTS);
        assert_eq!(rows, MAX_PEEK_ROWS);
        assert_eq!(peek_bounds(vec![7], 0), (vec![7], 1));
    }

    #[test]
    fn attached_files_are_checked_and_listed_after_the_task() {
        let dir =
            std::env::temp_dir().join(format!("orkai-pwa-attach-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let (shot, notes) = (dir.join("shot one.png"), dir.join("notes.pdf"));
        std::fs::write(&shot, b"png").unwrap();
        std::fs::write(&notes, b"pdf").unwrap();
        let path = |file: &PathBuf| file.to_string_lossy().into_owned();

        let files = resolve_attachments(&[path(&shot), format!(" {} ", path(&notes)), path(&shot)]).unwrap();
        assert_eq!(files, [shot.clone(), notes.clone()], "each file once, in the order chosen");
        assert_eq!(
            task_with_attachments(
                "fix the layout
",
                &files
            ),
            format!(
                "fix the layout

Attached files:
- {}
- {}",
                shot.display(),
                notes.display()
            )
        );
        assert_eq!(
            task_with_attachments("", &files[..1]),
            format!(
                "Attached files:
- {}",
                shot.display()
            ),
            "files alone are a task"
        );
        assert_eq!(task_with_attachments(" as typed ", &[]), " as typed ", "a task without files is left alone");
        assert_eq!(resolve_attachments(&[]).unwrap(), Vec::<PathBuf>::new());

        let missing = resolve_attachments(&[path(&dir.join("gone.txt"))]).unwrap_err();
        assert!(missing.contains("gone.txt") && missing.contains("not a file"), "{missing}");
        assert!(resolve_attachments(&[path(&dir)]).is_err(), "a folder is not a file");
        assert!(resolve_attachments(&["shot one.png".into()]).is_err(), "a relative path names no file");
        assert!(
            resolve_attachments(&[format!(
                "{}
rm -rf",
                path(&shot)
            )])
            .is_err(),
            "no line break is typed"
        );
        let many = vec![path(&shot); MAX_ATTACHMENTS + 1];
        assert!(resolve_attachments(&many).unwrap_err().contains("up to 20"));
        assert_eq!(resolve_attachments(&many[..MAX_ATTACHMENTS]).unwrap(), [shot]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_race_of_profiles_runs_each_racer_as_the_agent_of_its_profile_and_refuses_a_name_nobody_has() {
        let draft = |name: &str, agent: AgentKind| profiles::Draft {
            name: name.into(),
            agent,
            model: None,
            effort: None,
            instructions: format!("be {name}"),
        };
        let mut known = profiles::Profiles::default();
        known.add(&draft("Reviewer", AgentKind::Claude)).unwrap();
        known.add(&draft("Test Writer", AgentKind::Codex)).unwrap();
        let (racers, task) = parse_racers("@reviewer @test-writer,cc write the tests").unwrap();
        assert_eq!(task, "write the tests");
        let entries = race_entries(&known, racers).unwrap();
        let shown: Vec<(AgentKind, Option<&str>)> =
            entries.iter().map(|(kind, profile)| (*kind, profile.as_ref().map(|p| p.name.as_str()))).collect();
        assert_eq!(
            shown,
            [(AgentKind::Claude, Some("Reviewer")), (AgentKind::Codex, Some("Test Writer")), (AgentKind::Claude, None)]
        );
        let (racers, _) = parse_racers("@reviewer @nobody go").unwrap();
        assert_eq!(race_entries(&known, racers).unwrap_err(), "there is no profile called @nobody");
        let (racers, _) = parse_racers("@reviewer,codex go").unwrap();
        let kinds: Vec<AgentKind> = race_entries(&known, racers).unwrap().iter().map(|(kind, _)| *kind).collect();
        assert!(
            race_kinds(&kinds, &[AgentKind::Claude]).unwrap_err().contains("codex"),
            "an agent that is not installed"
        );
        assert!(parse_racers("cc,codex fix").is_none(), "the plain syntax is still parsed by parse_race");
        assert!(parse_race("cc,codex fix").is_some());
    }

    #[test]
    fn a_race_takes_two_to_four_installed_ai_agents() {
        let installed = [AgentKind::Claude, AgentKind::Codex, AgentKind::Terminal];
        assert!(race_kinds(&[AgentKind::Claude, AgentKind::Codex], &installed).is_ok());
        assert!(
            race_kinds(&[AgentKind::Claude, AgentKind::Claude], &installed).is_ok(),
            "the same agent can race itself"
        );
        assert!(race_kinds(&[AgentKind::Claude], &installed).unwrap_err().contains("2 to 4"));
        assert!(race_kinds(&[AgentKind::Claude; 5], &installed).is_err());
        assert!(race_kinds(&[AgentKind::Claude, AgentKind::Terminal], &installed).unwrap_err().contains("terminal"));
        assert!(race_kinds(&[AgentKind::Claude, AgentKind::Kimi], &installed).unwrap_err().contains("kimi"));
    }

    #[test]
    fn the_radar_names_the_agents_that_touch_the_same_files() {
        let changes = |paths: &[&str]| worktree::Changes {
            files: paths.len(),
            insertions: 0,
            deletions: 0,
            paths: paths.iter().map(|path| (*path).to_string()).collect(),
        };
        let mine = changes(&["src/engine.rs", "src/mod.rs"]);
        let others = [
            (1, "me".to_string(), changes(&["src/engine.rs"])),
            (2, "physics".to_string(), changes(&["src/engine.rs", "README.md"])),
            (3, "docs".to_string(), changes(&["README.md"])),
        ];
        assert_eq!(
            overlaps_with(1, &mine, &others),
            [OverlapView { agent: 2, name: "physics".into(), paths: vec!["src/engine.rs".into()] }],
            "the agent itself and agents on other files stay out"
        );
    }

    #[test]
    fn a_long_diff_is_cut_on_a_character_boundary() {
        let text = "aé".repeat(10);
        let (cut, truncated) = clip(text.as_bytes(), 4);
        assert!(truncated);
        assert_eq!(cut, "aéa");
        assert_eq!(clip(b"short", 10), ("short".to_string(), false));
    }

    #[test]
    fn an_empty_or_relative_folder_starts_at_home() {
        let home = user_home().unwrap();
        assert_eq!(resolve_dir(""), home);
        assert_eq!(resolve_dir("dev"), home.join("dev"));
        let absolute = std::env::temp_dir();
        assert_eq!(resolve_dir(&absolute.to_string_lossy()), absolute.components().collect::<PathBuf>());
        assert_eq!(resolve_dir("~/dev/app"), home.join("dev").join("app"));
    }

    #[test]
    fn the_folder_listing_names_the_subfolders_and_the_parent() {
        let dir =
            std::env::temp_dir().join(format!("orkai-pwa-folders-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir_all(dir.join("beta")).unwrap();
        std::fs::create_dir_all(dir.join("Alpha")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        std::fs::write(dir.join("file.txt"), "x").unwrap();
        std::fs::create_dir_all(dir.join("beta").join(".git")).unwrap();
        let BridgeMsg::Folders { seq, path, parent, dirs, repo, missing, .. } =
            list_folders(&dir.to_string_lossy(), false, false, 7)
        else {
            panic!()
        };
        assert_eq!(seq, 7, "the reply names the request it answers");
        assert_eq!(path, dir.to_string_lossy());
        assert!(!missing);
        assert_eq!(dirs.iter().map(|d| d.git).collect::<Vec<_>>(), [false, true], "only beta is a repository");
        assert_eq!(repo, None);
        let BridgeMsg::Folders { repo, .. } = list_folders(&dir.join("beta").to_string_lossy(), false, false, 0) else {
            panic!()
        };
        assert_eq!(repo.as_deref(), Some(&*dir.join("beta").to_string_lossy()));
        let BridgeMsg::Folders { missing, dirs: none, places, .. } =
            list_folders(&dir.join("gone").to_string_lossy(), false, true, 0)
        else {
            panic!()
        };
        assert!(missing && none.is_empty());
        assert!(places.is_some_and(|places| !places.is_empty()), "places come only when asked");
        assert_eq!(parent.as_deref(), dir.parent().map(|p| p.to_string_lossy()).as_deref());
        let names: Vec<&str> = dirs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta"]);
        assert_eq!(dirs[1].path, dir.join("beta").to_string_lossy());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_made_from_the_picker_lands_in_the_folder_on_screen_and_shows_in_its_listing() {
        let dir = std::env::temp_dir().join(format!("orkai-pwa-make-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let parent = dir.to_string_lossy().into_owned();
        let BridgeMsg::FolderMade { seq, path, problem } = made_folder(&parent, "app", 9) else { panic!() };
        assert_eq!((seq, problem), (9, None));
        assert_eq!(path, dir.join("app").to_string_lossy());
        let BridgeMsg::Folders { dirs, .. } = list_folders(&parent, false, false, 10) else { panic!() };
        assert!(dirs.iter().any(|d| d.path == path), "the listing that follows has the new folder");
        let BridgeMsg::FolderMade { problem, path: again, .. } = made_folder(&parent, "app", 11) else { panic!() };
        assert_eq!((problem, again), (Some(crate::folders::MakeProblem::Exists), path));
        let BridgeMsg::FolderMade { problem, .. } = made_folder(&parent, "../escape", 12) else { panic!() };
        assert_eq!(problem, Some(crate::folders::MakeProblem::Invalid));
        assert!(!dir.parent().unwrap().join("escape").exists(), "a name never climbs out of the folder");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_connector_has_one_sign_in_waiting_at_a_time_and_a_short_rest_after_it() {
        let now = Instant::now();
        let first = claim_login("guarded", now).unwrap();
        assert_eq!(claim_login("guarded", now).err(), Some(LOGIN_PENDING));
        assert!(claim_login("another", now).is_ok(), "other connectors are not held back");
        drop(first);
        assert_eq!(claim_login("guarded", now).err(), Some(LOGIN_COOLING));
        let later = now + LOGIN_COOLDOWN + Duration::from_secs(1);
        assert!(claim_login("guarded", later).is_ok());
    }
}
