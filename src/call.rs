use std::error::Error;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::botchat::{Author, Message, Status};
use crate::bots::{self, Autonomy};
use crate::channels::TelegramView;
use crate::chat::ChatItem;
use crate::cli::print_json;
use crate::commands::manage::describe;
use crate::connectors::connections::ConnectionView;
use crate::groupchat;
use crate::prices::format_usd;
use crate::pwa::actions;
use crate::pwa::hub::{Event, Hub};
use crate::pwa::protocol::{BotView, BridgeMsg, GroupView, PhoneMsg, RunView, Tone, UsageEntry};
use crate::routines::{RunResult, RunTrigger};
use crate::spendreport::{DayRow, SpendReport, Use};
use crate::templates::Template;
use crate::tui::format::duration_short;
use crate::util::now_ms;

pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub struct Reported;

impl fmt::Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the request reported a problem")
    }
}

impl Error for Reported {}

pub fn is_reported(err: &io::Error) -> bool {
    err.get_ref().is_some_and(|inner| inner.is::<Reported>())
}

pub fn call(hub: &Arc<Hub>, message: PhoneMsg, timeout: Duration) -> io::Result<Vec<BridgeMsg>> {
    hub.snapshot();
    let (reply, replies) = mpsc::channel();
    let hub = Arc::clone(hub);
    thread::Builder::new().name("octo-call".into()).spawn(move || actions::handle(&hub, message, &reply))?;
    collect(&replies, timeout)
}

fn collect(replies: &Receiver<Event>, timeout: Duration) -> io::Result<Vec<BridgeMsg>> {
    let deadline = Instant::now() + timeout;
    let mut received = Vec::new();
    loop {
        match replies.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Event::Reply(reply)) => received.push(reply),
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(received),
            Err(RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("no answer within {timeout:?}")));
            }
        }
    }
}

fn is_problem(reply: &BridgeMsg) -> bool {
    matches!(reply, BridgeMsg::Notice { tone: Tone::Error | Tone::Warn, .. })
}

fn describe_usage(entry: &UsageEntry) -> String {
    let mut parts: Vec<String> =
        entry.windows.iter().map(|window| format!("{} {:.0}% used", window.label, window.used)).collect();
    if let Some(credits) = entry.credits {
        parts.push(format!("{credits} credits"));
    }
    if let Some(problem) = &entry.problem {
        parts.push(problem.clone());
    }
    if parts.is_empty() {
        parts.push("no usage reported".to_string());
    }
    format!("{}: {}", entry.kind.label(), parts.join(", "))
}

fn describe_item(item: &ChatItem) -> String {
    match item {
        ChatItem::User { text } => format!("> {text}"),
        ChatItem::Text { text } => text.clone(),
        ChatItem::Step { tool, detail, .. } => format!("[{tool}] {detail}"),
        ChatItem::Result { failed: true, summary, .. } => format!("  failed: {summary}"),
        ChatItem::Result { summary, .. } => format!("  {summary}"),
    }
}

const SPARK: [char; 8] = [' ', '.', ':', '-', '=', '+', '*', '#'];
const SPEND_TOP: usize = 5;
const UNKNOWN_MODEL: &str = "(unknown)";

fn dollars(total: &Use) -> String {
    let shown = format_usd(total.cost);
    if total.unpriced { format!("{shown}+ (some unpriced)") } else { shown }
}

fn model_label(model: &str) -> &str {
    if model.is_empty() { UNKNOWN_MODEL } else { model }
}

fn sparkline(days: &[DayRow]) -> String {
    let by_cost = days.iter().any(|day| day.total.cost > 0);
    let weight = |day: &DayRow| {
        if by_cost {
            day.total.cost
        } else {
            let tokens = &day.total.tokens;
            tokens
                .input
                .saturating_add(tokens.output)
                .saturating_add(tokens.cache_read)
                .saturating_add(tokens.cache_write)
        }
    };
    let peak = days.iter().map(weight).max().unwrap_or(0);
    days.iter()
        .map(|day| match weight(day) {
            0 => SPARK[0],
            value => SPARK[1 + (u128::from(value) * (SPARK.len() as u128 - 2) / u128::from(peak.max(1))) as usize],
        })
        .collect()
}

fn print_spend(report: &SpendReport) {
    let totals = &report.totals;
    let tokens = &totals.total.tokens;
    println!("spend {} to {}: {}", report.from, report.to, dollars(&totals.total));
    println!(
        "tokens: input {}, output {}, cache read {}, cache write {}; {} agents, {} records",
        tokens.input, tokens.output, tokens.cache_read, tokens.cache_write, totals.total.runs, totals.lines
    );
    if !totals.unpriced_models.is_empty() {
        let names: Vec<&str> = totals.unpriced_models.iter().map(|model| model_label(model)).collect();
        println!("no price for: {}", names.join(", "));
    }
    println!("per day [{}]", sparkline(&report.days));
    if let Some(peak) = report.days.iter().max_by_key(|day| (day.total.cost, day.total.tokens.input)) {
        println!("busiest day {}: {}", peak.day, dollars(&peak.total));
    }
    println!("models");
    for row in report.models.rows.iter().take(SPEND_TOP) {
        let name = model_label(&row.model);
        let shown = if row.total.unpriced { "unpriced".to_string() } else { dollars(&row.total) };
        println!("  {name}: {shown}");
    }
    println!("agents");
    for row in report.agents.rows.iter().take(SPEND_TOP) {
        let gone = if row.deleted { " (deleted)" } else { "" };
        println!("  #{} {} {}{gone}: {}", row.id, row.kind.label(), row.name, dollars(&row.total));
    }
    println!("projects");
    for row in report.projects.rows.iter().take(SPEND_TOP) {
        println!("  {}: {}", row.project, dollars(&row.total));
    }
}

fn autonomy_label(level: Autonomy) -> &'static str {
    match level {
        Autonomy::FolderOnly => "folder",
        Autonomy::AskBefore => "ask",
        Autonomy::FullAccess => "full",
    }
}

pub(crate) fn result_label(result: RunResult) -> &'static str {
    match result {
        RunResult::Running => "running",
        RunResult::Done => "done",
        RunResult::Passed => "passed",
        RunResult::TestsFailed => "tests failed",
        RunResult::Failed => "failed",
        RunResult::SkippedRunning => "skipped, still running",
        RunResult::SkippedCap => "skipped, over the daily cap",
        RunResult::SkippedCheck => "skipped, nothing new",
    }
}

fn describe_run(run: &RunView, now: u64) -> String {
    let mut parts = vec![format!("{} {} ago", result_label(run.result), duration_short(now.saturating_sub(run.at)))];
    if let Some(duration) = run.duration {
        parts.push(duration_short(duration));
    }
    if run.unpriced {
        parts.push("unpriced".to_string());
    } else if let Some(cost) = run.cost {
        parts.push(format_usd(cost));
    }
    match run.trigger {
        Some(RunTrigger::Webhook) => parts.push("webhook".to_string()),
        Some(RunTrigger::Telegram) => parts.push("telegram".to_string()),
        _ => {}
    }
    if let Some(agent) = run.agent {
        parts.push(format!("agent #{agent}"));
    }
    let said = if run.summary.is_empty() { &run.note } else { &run.summary };
    let line = parts.join(", ");
    if said.is_empty() { line } else { format!("{line}: {said}") }
}

fn describe_message(message: &Message) {
    match (message.author, message.status) {
        (Author::User, _) => println!("> {}", message.text),
        (Author::Bot, Status::Done) => match message.cost {
            Some(cost) => println!("{} ({})", message.text, format_usd(cost)),
            None => println!("{}", message.text),
        },
        (Author::Bot, Status::Thinking) => println!("..."),
        (Author::Bot, Status::Failed) => println!("failed: {}", message.text),
    }
}

fn describe_group_message(message: &groupchat::Message) {
    let who = message.bot.as_ref().map_or("bot", |bot| bot.name.as_str());
    match (message.author, message.status) {
        (groupchat::Author::User, _) => println!("> {}", message.text),
        (groupchat::Author::Coordinator, _) => println!("[coordinator] {}", message.text),
        (groupchat::Author::Bot, groupchat::Status::Done) => match message.cost {
            Some(cost) => println!("{who}: {} ({})", message.text, format_usd(cost)),
            None => println!("{who}: {}", message.text),
        },
        (groupchat::Author::Bot, groupchat::Status::Queued) => println!("{who}: waiting for its turn"),
        (groupchat::Author::Bot, groupchat::Status::Thinking) => println!("{who}: ..."),
        (groupchat::Author::Bot, groupchat::Status::Failed) => println!("{who} failed: {}", message.text),
    }
}

fn describe_group(group: &GroupView) -> String {
    let members: Vec<String> = group.members.iter().map(|member| format!("#{member}")).collect();
    let mut line = format!("#{} {} ({})", group.id, group.name, members.join(", "));
    if let Some(lead) = group.lead {
        line.push_str(&format!(", lead #{lead}"));
    }
    if group.archived {
        line.push_str(", archived");
    }
    if group.spent_today > 0 {
        line.push_str(&format!("; today {}", format_usd(group.spent_today)));
    }
    if !group.working.is_empty() || group.queued > 0 {
        line.push_str(&format!("; {} working, {} waiting", group.working.len(), group.queued));
    }
    line
}

fn describe_bot(bot: &BotView, now: u64) -> String {
    let state = if !bot.enabled {
        "paused"
    } else if bot.paused_until.is_some() {
        "over its cap"
    } else {
        "on"
    };
    let mut when: Vec<String> = bot.triggers.schedules.iter().map(describe).collect();
    if bot.triggers.manual {
        when.push("manual".to_string());
    }
    let mut line = format!(
        "#{} {} ({}, {}, {}): {}",
        bot.id,
        bot.name,
        bot.agent.label(),
        state,
        autonomy_label(bot.effective_autonomy),
        when.join(", ")
    );
    if let Some(last) = &bot.last {
        line.push_str(&format!("; last {}", describe_run(last, now)));
    }
    match bot.daily_cap {
        Some(cap) => line.push_str(&format!("; today {} of {}", format_usd(bot.spent_today), format_usd(cap))),
        None if bot.spent_today > 0 => line.push_str(&format!("; today {}", format_usd(bot.spent_today))),
        None => {}
    }
    if bot.unpriced_today {
        line.push_str(&format!("; {}", bots::UNPRICED));
    }
    match (bot.waiting, bot.running) {
        (Some(agent), _) => line.push_str(&format!("; waiting for approval in agent #{agent}")),
        (None, true) => line.push_str("; running"),
        (None, false) => {}
    }
    line
}

fn print_bot(bot: &BotView, now: u64) {
    println!("{}", describe_bot(bot, now));
    println!(
        "folder {}, model {}, effort {}, memory {}",
        bot.folder,
        bot.model.as_deref().unwrap_or("default"),
        bot.effort.as_deref().unwrap_or("default"),
        if bot.memory { "on" } else { "off" }
    );
    if let Some(due) = bot.next_due {
        println!("next run in {}", duration_short(due.saturating_sub(now)));
    }
    if let Some(check) = &bot.check {
        println!("check (up to {}s): {}", check.timeout_secs, check.command);
    }
    match &bot.webhook {
        Some(webhook) => match &webhook.url {
            Some(url) => println!("webhook on: {url}"),
            None => println!("webhook on: start remote access to use webhooks (local path {})", webhook.path),
        },
        None => println!("webhook off"),
    }
    println!("instructions:");
    bot.instructions.lines().for_each(|line| println!("  {line}"));
    println!("history:");
    if bot.history.is_empty() {
        println!("  no runs yet");
    }
    bot.history.iter().for_each(|run| println!("  {}", describe_run(run, now)));
}

fn print_draft(draft: &bots::Draft, notes: &[String]) {
    let mut when: Vec<String> = draft.triggers.schedules.iter().map(describe).collect();
    if draft.triggers.manual {
        when.push("manual".to_string());
    }
    println!("draft {} ({}, {}): {}", draft.name, draft.agent.label(), autonomy_label(draft.autonomy), when.join(", "));
    println!("folder {}, memory {}", draft.folder, if draft.memory { "on" } else { "off" });
    if !draft.connectors.is_empty() {
        println!("connectors: {}", draft.connectors.join(", "));
    }
    println!("instructions:");
    draft.instructions.lines().for_each(|line| println!("  {line}"));
    notes.iter().for_each(|note| println!("note: {note}"));
}

fn describe_template(template: &Template) -> String {
    let when = template.schedule.as_ref().map_or_else(|| "manual".to_string(), describe);
    format!(
        "{:<24} {:<12} {:<6} {:<18} {}",
        template.id,
        template.category.label(),
        autonomy_label(template.autonomy),
        when,
        template.description
    )
}

fn describe_connection(connection: &ConnectionView) -> String {
    format!(
        "{:<14} {:<12} {:<8} {} {}",
        connection.id,
        connection.status.label(),
        connection.auth.label(),
        connection.name,
        connection.url
    )
}

fn print_telegram(view: &TelegramView, now: u64) {
    let state = match (view.configured, view.enabled) {
        (false, _) => "no bot token",
        (true, false) => "off",
        (true, true) => "on",
    };
    let bot = if view.username.is_empty() { String::new() } else { format!(" (@{})", view.username) };
    println!("telegram{bot}: {state}");
    match view.default_bot {
        Some(id) => println!("default bot: #{id}"),
        None => println!("default bot: none"),
    }
    println!("send approvals for every bot: {}", if view.approvals { "on" } else { "off" });
    if let Some(until) = view.linking_until {
        println!("a link code is waiting, for {} more", duration_short(until.saturating_sub(now)));
    }
    if view.problem.is_empty() {
        println!("problem: none");
    } else {
        println!("problem: {}", view.problem);
    }
    if view.contacts.is_empty() {
        println!("no linked contacts");
    }
    view.contacts.iter().for_each(|contact| println!("contact {}: {}", contact.id, contact.name));
}

fn print_readable(reply: &BridgeMsg) -> bool {
    match reply {
        BridgeMsg::Bots { bots } => {
            if bots.is_empty() {
                println!("no bots");
            }
            let now = now_ms();
            bots.iter().for_each(|bot| println!("{}", describe_bot(bot, now)));
        }
        BridgeMsg::Bot(bot) => print_bot(bot, now_ms()),
        BridgeMsg::BotTemplates { templates } => {
            templates.iter().for_each(|template| println!("{}", describe_template(template)))
        }
        BridgeMsg::BotDraft { draft, notes } => print_draft(draft, notes),
        BridgeMsg::Groups { groups } => {
            if groups.is_empty() {
                println!("no groups");
            }
            groups.iter().for_each(|group| println!("{}", describe_group(group)));
        }
        BridgeMsg::Group(group) => {
            println!("{}", describe_group(group));
            if !group.instructions.is_empty() {
                println!("instructions:");
                group.instructions.lines().for_each(|line| println!("  {line}"));
            }
        }
        BridgeMsg::GroupChat { messages, .. } => {
            if messages.is_empty() {
                println!("no messages yet");
            }
            messages.iter().for_each(describe_group_message);
        }
        BridgeMsg::BotChat { messages, .. } => {
            if messages.is_empty() {
                println!("no messages yet");
            }
            messages.iter().for_each(describe_message);
        }
        BridgeMsg::Connectors { connections, .. } => {
            if connections.is_empty() {
                println!("no connectors are connected");
            }
            connections.iter().for_each(|connection| println!("{}", describe_connection(connection)));
        }
        BridgeMsg::ConnectorLogin { url, .. } => println!(
            "sign in at this address:
{url}"
        ),
        BridgeMsg::ConnectorTest { id, tools } => println!("{id}: {tools} tools"),
        BridgeMsg::Telegram(view) => print_telegram(view, now_ms()),
        BridgeMsg::TelegramLink { code, expires_at } => println!(
            "send this to your bot on Telegram within {}:
/link {code}",
            duration_short(expires_at.saturating_sub(now_ms()))
        ),
        BridgeMsg::BotWebhook { token, warnings, .. } => {
            println!(
                "webhook token, shown only now; paste it as the bearer token or as the webhook secret:
{}",
                token.expose()
            );
            warnings.iter().for_each(|warning| eprintln!("warning: {warning}"));
        }
        BridgeMsg::Usage { entries } => {
            if entries.is_empty() {
                println!("no provider is signed in");
            }
            entries.iter().for_each(|entry| println!("{}", describe_usage(entry)));
        }
        BridgeMsg::Consumption(breakdown) => {
            println!("tokens today {}, this week {}", breakdown.today, breakdown.week);
            for agent in &breakdown.agents {
                println!(
                    "#{} {} {} ({}): today {}, week {}",
                    agent.id,
                    agent.kind.label(),
                    agent.name,
                    agent.project,
                    agent.today,
                    agent.week
                );
            }
            for project in &breakdown.projects {
                println!("{}: today {}, week {}", project.project, project.today, project.week);
            }
        }
        BridgeMsg::Spend(report) => print_spend(report),
        BridgeMsg::Trash { items } => {
            if items.is_empty() {
                println!("the trash is empty");
            }
            for item in items {
                println!("{} {:?} {} ({}, {} agents)", item.id, item.kind, item.name, item.project, item.agents);
            }
        }
        BridgeMsg::Peek { previews } => {
            if previews.is_empty() {
                println!("no screen to show");
            }
            for preview in previews {
                println!("#{}", preview.agent);
                for runs in &preview.lines {
                    let line: String = runs.iter().map(|run| run.0.as_str()).collect();
                    println!("{}", line.trim_end());
                }
            }
        }
        BridgeMsg::Started { agent } => println!("agent #{agent}"),
        BridgeMsg::Chat { agent, next, items, .. } => {
            if items.is_empty() {
                println!("agent {agent} has no conversation yet");
            }
            items.iter().for_each(|item| println!("{}", describe_item(item)));
            if !items.is_empty() {
                println!("(read up to item {next}; continue with --from {next})");
            }
        }
        _ => return false,
    }
    true
}

fn failures_shown(reply: &BridgeMsg) -> Vec<&str> {
    match reply {
        BridgeMsg::GroupChat { messages, .. } => messages
            .iter()
            .filter(|message| message.status == groupchat::Status::Failed)
            .map(|message| message.text.as_str())
            .collect(),
        BridgeMsg::BotChat { messages, .. } => messages
            .iter()
            .filter(|message| message.status == Status::Failed)
            .map(|message| message.text.as_str())
            .collect(),
        _ => Vec::new(),
    }
}

fn already_shown(shown: &[&str], text: &str) -> bool {
    shown.iter().any(|failed| text == *failed || text.ends_with(&format!(": {failed}")))
}

fn print_replies(replies: &[BridgeMsg], readable: bool) -> io::Result<()> {
    let shown: Vec<&str> = if readable { replies.iter().flat_map(failures_shown).collect() } else { Vec::new() };
    for reply in replies {
        match reply {
            BridgeMsg::Notice { text, tone: Tone::Error | Tone::Warn } if already_shown(&shown, text) => {}
            BridgeMsg::Notice { text, tone: Tone::Error | Tone::Warn } => eprintln!("{text}"),
            BridgeMsg::Notice { text, .. } => println!("{text}"),
            other if readable && print_readable(other) => {}
            other => print_json(other)?,
        }
    }
    Ok(())
}

pub fn report(replies: &[BridgeMsg], json: bool) -> io::Result<()> {
    show(replies, json, true)
}

pub fn report_raw(replies: &[BridgeMsg], json: bool) -> io::Result<()> {
    show(replies, json, false)
}

fn show(replies: &[BridgeMsg], json: bool, readable: bool) -> io::Result<()> {
    if json {
        print_json(&replies)?;
        for reply in replies {
            if let BridgeMsg::Notice { text, tone: Tone::Error | Tone::Warn } = reply {
                eprintln!("{text}");
            }
        }
    } else {
        print_replies(replies, readable)?;
    }
    if replies.iter().any(is_problem) { Err(io::Error::other(Reported)) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Home;
    use crate::util::now_ms;

    fn notice(tone: Tone) -> BridgeMsg {
        BridgeMsg::Notice { text: "x".into(), tone }
    }

    fn hub(tag: &str) -> (Arc<Hub>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("octo-call-{tag}-{}-{}", std::process::id(), now_ms()));
        let hub = Hub::open(&Home::at(dir.join("home"))).unwrap();
        (hub, dir)
    }

    #[test]
    fn a_model_without_a_name_is_called_unknown_everywhere_it_is_listed() {
        assert_eq!(model_label(""), "(unknown)");
        assert_eq!(model_label("foo"), "foo");
    }

    #[test]
    fn warnings_and_errors_make_the_command_fail_and_the_rest_does_not() {
        assert!(report(&[notice(Tone::Success), notice(Tone::Info)], true).is_ok());
        assert!(is_reported(&report(&[notice(Tone::Warn)], true).unwrap_err()));
        assert!(is_reported(&report(&[notice(Tone::Success), notice(Tone::Error)], false).unwrap_err()));
        assert!(report(&[], false).is_ok());
    }

    #[test]
    fn other_errors_are_not_mistaken_for_reported_ones() {
        assert!(!is_reported(&io::Error::other("boom")));
        assert!(!is_reported(&io::Error::new(io::ErrorKind::TimedOut, "slow")));
    }

    #[test]
    fn a_request_collects_every_reply_until_the_work_is_done() {
        let (hub, dir) = hub("collects");
        let replies = call(&hub, PhoneMsg::Session { name: "team".into() }, CALL_TIMEOUT).unwrap();
        assert!(matches!(replies.as_slice(), [BridgeMsg::Notice { tone: Tone::Success, .. }]));
        let replies = call(&hub, PhoneMsg::Session { name: "team".into() }, CALL_TIMEOUT).unwrap();
        assert!(matches!(replies.as_slice(), [BridgeMsg::Notice { tone: Tone::Error, .. }]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_request_with_no_reply_returns_an_empty_list() {
        let (hub, dir) = hub("silent");
        assert!(call(&hub, PhoneMsg::Seen { agent: 999 }, CALL_TIMEOUT).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn until_done(replies: &Receiver<Event>) -> Vec<BridgeMsg> {
        let mut seen = Vec::new();
        while let Ok(Event::Reply(reply)) = replies.recv_timeout(Duration::from_secs(10)) {
            let done = matches!(reply, BridgeMsg::Done { .. });
            seen.push(reply);
            if done {
                break;
            }
        }
        seen
    }

    #[test]
    fn a_failure_already_printed_with_the_chat_is_not_printed_again_as_a_notice() {
        let chat = |status| BridgeMsg::GroupChat {
            id: 1,
            messages: vec![groupchat::Message {
                id: 1,
                at: 1,
                author: groupchat::Author::Bot,
                bot: None,
                text: "the bot is over its cap".into(),
                status,
                cost: None,
                root: None,
                reply_to: None,
                handoff: false,
            }],
        };
        assert_eq!(failures_shown(&chat(groupchat::Status::Failed)), ["the bot is over its cap"]);
        assert!(failures_shown(&chat(groupchat::Status::Done)).is_empty());
        let shown = ["the bot is over its cap"];
        assert!(already_shown(&shown, "the bot is over its cap"));
        assert!(already_shown(&shown, "Ana: the bot is over its cap"));
        assert!(!already_shown(&shown, "the group is still answering"));
        assert!(!already_shown(&[], "the bot is over its cap"));
    }

    #[test]
    fn a_wrapped_request_answers_and_then_says_it_is_done() {
        let (hub, dir) = hub("wrapped");
        let (reply, replies) = mpsc::channel();
        let running = Arc::default();
        actions::call(&hub, 3, PhoneMsg::Session { name: "team".into() }, &reply, &running, actions::Origin::Local);
        let seen = until_done(&replies);
        let [BridgeMsg::Reply { id: 3, message }, BridgeMsg::Done { id: 3, tagged: true }] = seen.as_slice() else {
            panic!("{seen:?}")
        };
        assert!(matches!(**message, BridgeMsg::Notice { tone: Tone::Success, .. }));
        actions::call(&hub, 4, PhoneMsg::Seen { agent: 999 }, &reply, &running, actions::Origin::Local);
        assert_eq!(
            until_done(&replies),
            vec![BridgeMsg::Done { id: 4, tagged: true }],
            "a request with no reply still ends"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_call_cannot_hold_another_call_and_a_connection_runs_only_a_few_at_once() {
        let (hub, dir) = hub("bounded");
        let (reply, replies) = mpsc::channel();
        let running = Arc::default();
        let nested = PhoneMsg::Call { id: 9, message: Box::new(PhoneMsg::Sync) };
        actions::call(&hub, 5, nested, &reply, &running, actions::Origin::Local);
        let seen = until_done(&replies);
        let [BridgeMsg::Reply { id: 5, message }, BridgeMsg::Done { id: 5, tagged: true }] = seen.as_slice() else {
            panic!("{seen:?}")
        };
        assert!(matches!(**message, BridgeMsg::Notice { tone: Tone::Warn, .. }));

        running.store(actions::MAX_CALLS, std::sync::atomic::Ordering::SeqCst);
        actions::call(&hub, 6, PhoneMsg::Sync, &reply, &running, actions::Origin::Local);
        let seen = until_done(&replies);
        let [BridgeMsg::Reply { message, .. }, BridgeMsg::Done { id: 6, .. }] = seen.as_slice() else {
            panic!("{seen:?}")
        };
        assert!(matches!(&**message, BridgeMsg::Notice { text, .. } if text == actions::TOO_MANY_CALLS));
        assert_eq!(running.load(std::sync::atomic::Ordering::SeqCst), actions::MAX_CALLS, "a refusal holds no slot");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_request_that_never_finishes_times_out_and_keeps_nothing() {
        let (held, replies) = mpsc::channel();
        held.send(Event::Reply(notice(Tone::Info))).unwrap();
        let err = collect(&replies, Duration::from_millis(50)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert_eq!(err.to_string(), "no answer within 50ms");
        drop(held);
    }

    #[test]
    fn replies_are_collected_in_order_and_other_events_are_ignored() {
        let (sender, replies) = mpsc::channel();
        sender.send(Event::Reply(notice(Tone::Info))).unwrap();
        sender.send(Event::Broadcast(Arc::new(Vec::new()))).unwrap();
        sender.send(Event::Reply(notice(Tone::Success))).unwrap();
        drop(sender);
        let received = collect(&replies, CALL_TIMEOUT).unwrap();
        assert_eq!(received, vec![notice(Tone::Info), notice(Tone::Success)]);
    }
}
