use std::path::PathBuf;

use orkai::config::Config;
use orkai::model::{AgentId, AgentKind, AgentState};
use orkai::mute::Channel;
use orkai::notify::{self, Alert, Cause, Facts, Notifier};
use orkai::pwa::push;
use orkai::sound::{Chime, Player};
use orkai::util::now_ms;
use serde::Deserialize;
use tauri::{AppHandle, State};
use tauri_plugin_notification::NotificationExt;

use crate::link::Link;

const NOTIFICATION_TITLE: &str = "Octo";
#[cfg(target_os = "macos")]
const MAIN_WINDOW: &str = "main";

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AlertView {
    pub id: AgentId,
    pub name: String,
    pub kind: AgentKind,
    pub state: AgentState,
    #[serde(default)]
    pub cause: Cause,
    pub session: String,
    #[serde(default)]
    pub project: String,
    pub cwd: String,
    pub activity: String,
    #[serde(default)]
    pub facts: Facts,
}

impl From<AlertView> for Alert {
    fn from(view: AlertView) -> Self {
        Alert {
            id: view.id,
            name: view.name,
            kind: view.kind,
            state: view.state,
            cause: view.cause,
            session: view.session,
            project: view.project,
            cwd: PathBuf::from(view.cwd),
            activity: view.activity,
            facts: view.facts,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Delivery {
    pub chime: Option<Chime>,
    pub notification: Option<String>,
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "pt-BR")]
    Portuguese,
}

pub fn summary(alerts: &[Alert], language: Language) -> Option<String> {
    if language == Language::English {
        return notify::summary(alerts);
    }
    match alerts {
        [] => None,
        [Alert { cause: Cause::Checks(pr), name, .. }] => Some(format!("{name}: checks falhando no PR #{pr}")),
        [Alert { cause: Cause::Routine, name, .. }] => Some(format!("{name}: rotina falhou")),
        [alert] if alert.state == AgentState::Paused => Some(format!("{} está esperando você", alert.name)),
        [alert] => Some(format!("{} terminou", alert.name)),
        many => Some(format!("{} agentes precisam de você", many.len())),
    }
}

pub fn for_the_phones(alerts: &[Alert]) -> Vec<Alert> {
    alerts.iter().filter(|alert| alert.cause != Cause::Routine).cloned().collect()
}

pub fn plan(config: &Config, alerts: &[Alert], language: Language) -> Delivery {
    if !config.notify {
        return Delivery { chime: None, notification: None };
    }
    let chime = if config.notify_sound && config.notify_volume > 0 { Chime::for_alerts(alerts) } else { None };
    Delivery { chime, notification: summary(alerts, language) }
}

#[cfg(target_os = "macos")]
fn bounce_in_the_dock(app: &AppHandle) {
    use tauri::{Manager, UserAttentionType};
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.request_user_attention(Some(UserAttentionType::Critical));
    }
}

#[cfg(not(target_os = "macos"))]
fn bounce_in_the_dock(_app: &AppHandle) {}

#[tauri::command(async)]
pub fn alert(
    app: AppHandle,
    link: State<'_, Link>,
    alerts: Vec<AlertView>,
    language: Option<Language>,
    remote: Option<bool>,
) {
    let hub = link.hub();
    let launcher = hub.launcher();
    let everything: Vec<Alert> = alerts.into_iter().map(Alert::from).collect();
    let remote = remote.unwrap_or(false);
    let mutes = hub.mutes();
    let alerts = mutes.deliver(hub.store().home(), &everything, Channel::Desktop, remote, now_ms());
    let delivery = plan(launcher.config(), &alerts, language.unwrap_or_default());
    if let Some(chime) = delivery.chime
        && let Some(player) = Player::new(hub.store().home(), launcher.config().notify_volume)
    {
        player.play(chime);
    }
    if let Some(body) = delivery.notification {
        let _ = app.notification().builder().title(NOTIFICATION_TITLE).body(body).show();
        bounce_in_the_dock(&app);
    }
    push::notify(hub.store().home(), &for_the_phones(&everything), remote);
    let notifier = Notifier::start(launcher.config());
    for alert in alerts {
        notifier.send(alert);
    }
}

#[cfg(test)]
mod tests {
    use orkai::mute::{Mutes, Target};

    use super::*;

    fn alert(name: &str, state: AgentState) -> Alert {
        AlertView {
            id: 1,
            name: name.into(),
            kind: AgentKind::Claude,
            state,
            cause: Cause::Agent,
            session: "default".into(),
            project: "dev/work".into(),
            cwd: "/work".into(),
            activity: String::new(),
            facts: Facts::default(),
        }
        .into()
    }

    #[test]
    fn the_window_sends_alerts_the_core_understands() {
        let view: AlertView = serde_json::from_str(
            r#"{"id":4,"name":"fix-login","kind":"claude","state":"paused","session":"s","cwd":"/w","activity":"Edit"}"#,
        )
        .unwrap();
        let alert = Alert::from(view);
        assert_eq!(alert.state, AgentState::Paused);
        assert_eq!(alert.message(), "fix-login is waiting for you");
        assert_eq!(alert.cwd, PathBuf::from("/w"));
    }

    #[test]
    fn failing_checks_come_from_the_window_as_checks_and_read_that_way_in_both_languages() {
        let view: AlertView = serde_json::from_str(
            r#"{"id":4,"name":"fix-login","kind":"claude","state":"done","cause":{"checks":17},"session":"s","cwd":"/w","activity":"x"}"#,
        )
        .unwrap();
        let alert = Alert::from(view);
        assert_eq!(alert.cause, Cause::Checks(17));
        let english = plan(&Config::default(), std::slice::from_ref(&alert), Language::English);
        assert_eq!(english.notification.as_deref(), Some("fix-login: checks failing on PR #17"));
        assert_eq!(english.chime, Some(Chime::Done), "not the waiting chime");
        let portuguese = plan(&Config::default(), &[alert], Language::Portuguese);
        assert_eq!(portuguese.notification.as_deref(), Some("fix-login: checks falhando no PR #17"));
        let old: AlertView = serde_json::from_str(
            r#"{"id":4,"name":"a","kind":"claude","state":"paused","session":"s","cwd":"/w","activity":"x"}"#,
        )
        .unwrap();
        assert_eq!(Alert::from(old).cause, Cause::Agent, "a window without the field still works");
    }

    #[test]
    fn a_failed_routine_reads_in_both_languages_and_rings_as_waiting() {
        let view: AlertView = serde_json::from_str(
            r#"{"id":4,"name":"nightly 2026-12-05","kind":"claude","state":"done","cause":"routine","session":"s","cwd":"/w","activity":"x"}"#,
        )
        .unwrap();
        let alert = Alert::from(view);
        assert_eq!(alert.cause, Cause::Routine);
        let english = plan(&Config::default(), std::slice::from_ref(&alert), Language::English);
        assert_eq!(english.notification.as_deref(), Some("nightly 2026-12-05: routine failed"));
        assert_eq!(english.chime, Some(Chime::Waiting));
        let portuguese = plan(&Config::default(), &[alert], Language::Portuguese);
        assert_eq!(portuguese.notification.as_deref(), Some("nightly 2026-12-05: rotina falhou"));
    }

    #[test]
    fn the_facts_of_an_agent_come_from_the_window_and_an_old_window_sends_none() {
        let view: AlertView = serde_json::from_str(
            r#"{"id":4,"name":"a","kind":"claude","state":"done","session":"s","cwd":"/w","activity":"x","facts":{"worktree":true,"testFailed":true,"usage":86}}"#,
        )
        .unwrap();
        let facts = Alert::from(view).facts;
        assert_eq!(facts, Facts { worktree: true, test_failed: true, usage: Some(86), ..Facts::default() });
        let old: AlertView = serde_json::from_str(
            r#"{"id":4,"name":"a","kind":"claude","state":"done","session":"s","cwd":"/w","activity":"x"}"#,
        )
        .unwrap();
        assert_eq!(Alert::from(old).facts, Facts::default());
    }

    #[test]
    fn alerts_chime_and_notify_unless_they_are_turned_off() {
        let waiting = [alert("a", AgentState::Paused), alert("b", AgentState::Done)];
        let on = plan(&Config::default(), &waiting, Language::English);
        assert_eq!(on, Delivery { chime: Some(Chime::Waiting), notification: Some("2 agents need you".into()) });
        let done = plan(&Config::default(), &[alert("b", AgentState::Done)], Language::English);
        assert_eq!(done.chime, Some(Chime::Done));
        assert_eq!(done.notification.as_deref(), Some("b finished"));
        let silent = plan(&Config { notify_sound: false, ..Config::default() }, &waiting, Language::English);
        assert_eq!(silent.chime, None, "without the chime the notification still comes");
        assert!(silent.notification.is_some());
        let off = plan(&Config { notify: false, ..Config::default() }, &waiting, Language::English);
        assert_eq!(off, Delivery { chime: None, notification: None });
        assert_eq!(plan(&Config::default(), &[], Language::English), Delivery { chime: None, notification: None });
    }

    #[test]
    fn with_the_sound_off_nothing_plays_and_the_notification_still_comes() {
        let waiting = [alert("a", AgentState::Paused)];
        let muted = plan(&Config { notify_sound: false, ..Config::default() }, &waiting, Language::English);
        assert_eq!(muted, Delivery { chime: None, notification: Some("a is waiting for you".into()) });
        let code = include_str!("alerts.rs").split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains("terminal_sequence"), "the window has no bell to fall back to");
        assert!(!code.contains(".sound("), "a notification without a sound name is silent on Windows and macOS");
        assert!(code.contains("notifier.send(alert)"), "the notify command runs whatever the sound does");
    }

    #[test]
    fn a_failed_routine_is_not_pushed_again_because_the_hub_already_pushed_it() {
        let failed = Alert { cause: Cause::Routine, ..alert("nightly", AgentState::Done) };
        let finished = alert("fix-login", AgentState::Done);
        let pushed = for_the_phones(&[failed, finished.clone()]);
        assert_eq!(pushed, vec![finished]);
    }

    #[test]
    fn every_alert_also_reaches_the_paired_phones_whatever_the_desktop_settings() {
        let code = include_str!("alerts.rs").split("#[cfg(test)]").next().unwrap();
        let command = code.split("pub fn alert(").nth(1).unwrap();
        assert!(
            command.contains("push::notify(hub.store().home(), &for_the_phones(&everything), remote);"),
            "the alert command pushes"
        );
        let notified =
            command.split("if let Some(body) = delivery.notification {").nth(1).unwrap().split('}').next().unwrap();
        assert!(!notified.contains("push::"), "turning the desktop notifications off keeps the phone ones");
        let pushed = command.find("push::notify").unwrap();
        assert!(
            pushed < command.find("for alert in alerts").unwrap(),
            "the alerts are pushed before the notify command takes them"
        );
    }

    #[test]
    fn the_dock_bounces_with_every_notification_until_the_app_is_opened() {
        let code = include_str!("alerts.rs").split("#[cfg(test)]").next().unwrap();
        let notified =
            code.split("if let Some(body) = delivery.notification {").nth(1).unwrap().split('}').next().unwrap();
        assert!(notified.contains("bounce_in_the_dock(&app);"), "alerts turned off in Settings do not bounce either");
        assert!(code.contains("UserAttentionType::Critical"), "Informational bounces only once");
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["app"]["windows"][0]["label"], "main");
    }

    #[test]
    fn volume_zero_is_silent_and_the_notification_still_comes() {
        let waiting = [alert("a", AgentState::Paused)];
        let silent = plan(&Config { notify_volume: 0, ..Config::default() }, &waiting, Language::English);
        assert_eq!(silent, Delivery { chime: None, notification: Some("a is waiting for you".into()) });
        let quiet = plan(&Config { notify_volume: 1, ..Config::default() }, &waiting, Language::English);
        assert_eq!(quiet.chime, Some(Chime::Waiting));
    }

    #[test]
    fn a_config_written_before_the_sound_button_keeps_playing() {
        let old: Config = serde_json::from_str(r#"{"claude_command":"claude","notify":true}"#).unwrap();
        let waiting = [alert("a", AgentState::Paused)];
        assert_eq!(plan(&old, &waiting, Language::English).chime, Some(Chime::Waiting));
    }

    #[test]
    fn the_desktop_notification_speaks_the_language_the_window_picked() {
        let waiting = [alert("fix-login", AgentState::Paused)];
        let pt = |alerts: &[Alert]| summary(alerts, Language::Portuguese);
        assert_eq!(pt(&waiting).as_deref(), Some("fix-login está esperando você"));
        assert_eq!(pt(&[alert("b", AgentState::Done)]).as_deref(), Some("b terminou"));
        assert_eq!(
            pt(&[alert("a", AgentState::Paused), alert("b", AgentState::Done)]).as_deref(),
            Some("2 agentes precisam de você")
        );
        assert_eq!(pt(&[]), None);
        assert_eq!(summary(&waiting, Language::English).as_deref(), Some("fix-login is waiting for you"));
        let language: Language = serde_json::from_str("\"pt-BR\"").unwrap();
        assert_eq!(language, Language::Portuguese);
        assert_eq!(serde_json::from_str::<Language>("\"en\"").unwrap(), Language::English);
    }

    #[test]
    fn a_muted_project_stays_quiet_on_this_computer_but_a_question_still_rings() {
        let mut mutes = Mutes::default();
        mutes.set(Target::Project("dev/work".into()), None, 1).unwrap();
        let heard = mutes.allowed(
            &[alert("done-one", AgentState::Done), alert("asks", AgentState::Paused)],
            Channel::Desktop,
            2,
        );
        let delivery = plan(&Config::default(), &heard, Language::English);
        assert_eq!(
            delivery,
            Delivery { chime: Some(Chime::Waiting), notification: Some("asks is waiting for you".into()) }
        );
        let quiet = mutes.allowed(&[alert("done-one", AgentState::Done)], Channel::Desktop, 2);
        assert_eq!(plan(&Config::default(), &quiet, Language::English), Delivery { chime: None, notification: None });
    }

    #[test]
    fn outside_the_focus_there_is_no_chime_and_no_notification_but_a_question_still_rings() {
        use orkai::mute::FocusOn;
        use orkai::paths::Home;

        let dir = std::env::temp_dir().join(format!("orkai-alerts-focus-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        let mut mutes = Mutes::default();
        mutes.set_focus(FocusOn::Filter("project:dev/other".into()), None, 1, &[]).unwrap();
        let finished = [alert("done-one", AgentState::Done)];
        let quiet = mutes.deliver(&home, &finished, Channel::Desktop, false, 2);
        assert_eq!(plan(&Config::default(), &quiet, Language::English), Delivery { chime: None, notification: None });
        let asking = [alert("asks", AgentState::Paused)];
        let rings = mutes.deliver(&home, &asking, Channel::Desktop, false, 2);
        assert_eq!(plan(&Config::default(), &rings, Language::English).chime, Some(Chime::Waiting));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_alert_command_filters_this_computer_with_the_rules_and_hands_the_phones_every_alert() {
        let code = include_str!("alerts.rs").split("#[cfg(test)]").next().unwrap();
        let command = code.split("pub fn alert(").nth(1).unwrap();
        assert!(
            command.contains("mutes.deliver(hub.store().home(), &everything, Channel::Desktop, remote, now_ms())"),
            "the rules and the focus decide, and the agents of another computer only follow the channel rules"
        );
        assert!(command.contains("plan(launcher.config(), &alerts,"), "the chime and the toast use the unmuted ones");
        assert!(command.contains("for alert in alerts"), "so does the notify command");
        assert!(
            command.contains("push::notify(hub.store().home(), &for_the_phones(&everything), remote)"),
            "the phones apply their own rules"
        );
    }
}
