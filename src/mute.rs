use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::focus;
use crate::fsutil;
use crate::model::{AgentId, AgentState};
use crate::notify::{Alert, Cause};
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::views::{self, SavedView};

pub const FILE: &str = "mutes.json";
const LOCK_FILE: &str = "mutes.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub type Stamp = Option<(SystemTime, u64)>;
pub const MAX_RULES: usize = 200;
pub const MAX_MUTE_MS: u64 = 31 * 24 * 60 * 60 * 1000;
const PAST: &str = "that time has already passed";
const TOO_FAR: &str = "alerts can be muted for up to 31 days, or until unmuted";
const TOO_MANY: &str = "too many muted agents and projects; unmute some first";
const FOCUS_EMPTY: &str = "set a filter before turning focus on";
const FOCUS_UNKNOWN: &str = "that view no longer exists";
const FOCUS_TOO_LONG: &str = "that filter is too long to focus on";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    Desktop,
    Phone,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Target {
    Project(String),
    Agent(AgentId),
    Channel(Channel),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

impl Rule {
    pub fn active(&self, now: u64) -> bool {
        self.until.is_none_or(|until| until > now)
    }

    fn covers(&self, alert: &Alert, channel: Channel) -> bool {
        match &self.target {
            Target::Project(project) => *project == alert.project,
            Target::Agent(agent) => *agent == alert.id,
            Target::Channel(muted) => *muted == channel,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum FocusOn {
    Filter(String),
    View(u64),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Focus {
    pub on: FocusOn,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

impl Focus {
    pub fn active(&self, now: u64) -> bool {
        self.until.is_none_or(|until| until > now)
    }

    fn filter(&self, views: impl FnOnce() -> Vec<SavedView>) -> Option<focus::Filter> {
        let text = match &self.on {
            FocusOn::Filter(text) => text.clone(),
            FocusOn::View(id) => views().into_iter().find(|view| view.id == *id)?.filter,
        };
        Some(focus::Filter::parse(&text))
    }
}

pub fn asks_for_you(alert: &Alert) -> bool {
    alert.cause == Cause::Routine || (alert.state != AgentState::Done && alert.cause == Cause::Agent)
}

pub fn fires(rules: &[Rule], alert: &Alert, channel: Channel, now: u64) -> bool {
    asks_for_you(alert) || !rules.iter().any(|rule| rule.active(now) && rule.covers(alert, channel))
}

pub fn fires_remote(rules: &[Rule], alert: &Alert, channel: Channel, now: u64) -> bool {
    asks_for_you(alert)
        || !rules
            .iter()
            .any(|rule| rule.active(now) && matches!(&rule.target, Target::Channel(muted) if *muted == channel))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Mutes {
    rules: Vec<Rule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus: Option<Focus>,
}

impl Mutes {
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn active(&self, now: u64) -> Vec<Rule> {
        self.rules.iter().filter(|rule| rule.active(now)).cloned().collect()
    }

    pub fn set(&mut self, target: Target, until: Option<u64>, now: u64) -> Result<(), String> {
        check_until(until, now)?;
        self.rules.retain(|rule| rule.active(now) && rule.target != target);
        if self.rules.len() >= MAX_RULES {
            return Err(TOO_MANY.to_string());
        }
        self.rules.push(Rule { target, until });
        Ok(())
    }

    pub fn clear(&mut self, target: &Target, now: u64) {
        self.rules.retain(|rule| rule.active(now) && rule.target != *target);
    }

    pub fn allowed(&self, alerts: &[Alert], channel: Channel, now: u64) -> Vec<Alert> {
        alerts.iter().filter(|alert| fires(&self.rules, alert, channel, now)).cloned().collect()
    }

    pub fn allowed_remote(&self, alerts: &[Alert], channel: Channel, now: u64) -> Vec<Alert> {
        alerts.iter().filter(|alert| fires_remote(&self.rules, alert, channel, now)).cloned().collect()
    }

    pub fn focus(&self, now: u64) -> Option<Focus> {
        self.focus.clone().filter(|focus| focus.active(now))
    }

    pub fn set_focus(&mut self, on: FocusOn, until: Option<u64>, now: u64, views: &[SavedView]) -> Result<(), String> {
        check_until(until, now)?;
        match &on {
            FocusOn::Filter(text) if text.trim().is_empty() => return Err(FOCUS_EMPTY.to_string()),
            FocusOn::Filter(text) if text.chars().count() > views::MAX_FILTER_CHARS => {
                return Err(FOCUS_TOO_LONG.to_string());
            }
            FocusOn::View(id) if !views.iter().any(|view| view.id == *id) => return Err(FOCUS_UNKNOWN.to_string()),
            _ => {}
        }
        self.focus = Some(Focus { on, until });
        Ok(())
    }

    pub fn clear_focus(&mut self) {
        self.focus = None;
    }

    pub fn end_focus_on_view(&mut self, id: u64) {
        if self.focus.as_ref().is_some_and(|focus| focus.on == FocusOn::View(id)) {
            self.focus = None;
        }
    }

    pub fn deliver(&self, home: &Home, alerts: &[Alert], channel: Channel, remote: bool, now: u64) -> Vec<Alert> {
        if remote {
            return self.allowed_remote(alerts, channel, now);
        }
        let allowed = self.allowed(alerts, channel, now);
        let focus = self.focus(now).and_then(|focus| focus.filter(|| views::load(home).views().to_vec()));
        match focus {
            Some(filter) => allowed.into_iter().filter(|alert| asks_for_you(alert) || filter.matches(alert)).collect(),
            None => allowed,
        }
    }

    pub fn move_agent_rules(&mut self, from: AgentId, to: AgentId) -> bool {
        let moved = self.rules.iter().any(|rule| rule.target == Target::Agent(from));
        if moved {
            self.rules.retain(|rule| rule.target != Target::Agent(to));
            for rule in self.rules.iter_mut().filter(|rule| rule.target == Target::Agent(from)) {
                rule.target = Target::Agent(to);
            }
        }
        moved
    }

    pub fn forget(&mut self, agent: AgentId) -> bool {
        let before = self.rules.len();
        self.rules.retain(|rule| rule.target != Target::Agent(agent));
        self.rules.len() != before
    }
}

fn check_until(until: Option<u64>, now: u64) -> Result<(), String> {
    let Some(until) = until else { return Ok(()) };
    if until <= now {
        return Err(PAST.to_string());
    }
    if until - now > MAX_MUTE_MS {
        return Err(TOO_FAR.to_string());
    }
    Ok(())
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = std::fs::metadata(path(home)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn edit(home: &Home, change: impl FnOnce(&mut Mutes) -> Result<(), String>) -> Result<Mutes, String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let mut mutes = load(home);
    change(&mut mutes)?;
    save(home, &mutes).map_err(|err| format!("could not keep the muted alerts: {err}"))?;
    Ok(mutes)
}

pub fn load(home: &Home) -> Mutes {
    fsutil::read_json_opt::<Mutes>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn forget_agent(home: &Home, agent: AgentId) -> Result<(), String> {
    edit(home, |mutes| {
        mutes.forget(agent);
        Ok(())
    })
    .map(|_| ())
}

pub fn forget_agents(home: &Home, agents: &[AgentId]) -> Result<(), String> {
    edit(home, |mutes| {
        for agent in agents {
            mutes.forget(*agent);
        }
        Ok(())
    })
    .map(|_| ())
}

pub fn move_agent_rules(home: &Home, from: AgentId, to: AgentId) -> Result<(), String> {
    edit(home, |mutes| {
        mutes.move_agent_rules(from, to);
        Ok(())
    })
    .map(|_| ())
}

pub fn save(home: &Home, mutes: &Mutes) -> io::Result<()> {
    if mutes.rules.is_empty() && mutes.focus.is_none() {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), mutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentKind;
    use crate::notify::Facts;
    use crate::util::now_ms;

    const NOW: u64 = 1_000_000;
    const HOUR: u64 = 60 * 60 * 1000;

    fn alert(id: AgentId, project: &str, state: AgentState) -> Alert {
        Alert {
            id,
            name: format!("agent-{id}"),
            kind: AgentKind::Claude,
            state,
            cause: Cause::Agent,
            session: "default".into(),
            project: project.into(),
            cwd: "/work".into(),
            activity: String::new(),
            facts: Facts::default(),
        }
    }

    fn done(id: AgentId, project: &str) -> Alert {
        alert(id, project, AgentState::Done)
    }

    fn asking(id: AgentId, project: &str) -> Alert {
        alert(id, project, AgentState::Paused)
    }

    fn rule(target: Target, until: Option<u64>) -> Rule {
        Rule { target, until }
    }

    #[test]
    fn without_rules_everything_alerts_on_every_channel() {
        for channel in [Channel::Desktop, Channel::Phone] {
            assert!(fires(&[], &done(1, "dev/app"), channel, NOW));
            assert!(fires(&[], &asking(1, "dev/app"), channel, NOW));
        }
    }

    #[test]
    fn muting_an_agent_silences_only_its_finished_alerts() {
        let rules = [rule(Target::Agent(1), None)];
        for channel in [Channel::Desktop, Channel::Phone] {
            assert!(!fires(&rules, &done(1, "dev/app"), channel, NOW));
            assert!(fires(&rules, &done(2, "dev/app"), channel, NOW), "another agent of the same project");
        }
    }

    #[test]
    fn muting_a_project_silences_every_agent_in_it() {
        let rules = [rule(Target::Project("dev/app".into()), None)];
        assert!(!fires(&rules, &done(1, "dev/app"), Channel::Desktop, NOW));
        assert!(!fires(&rules, &done(2, "dev/app"), Channel::Phone, NOW));
        assert!(fires(&rules, &done(3, "dev/other"), Channel::Desktop, NOW));
    }

    #[test]
    fn muting_a_channel_silences_only_that_channel() {
        let phone = [rule(Target::Channel(Channel::Phone), None)];
        assert!(!fires(&phone, &done(1, "dev/app"), Channel::Phone, NOW));
        assert!(fires(&phone, &done(1, "dev/app"), Channel::Desktop, NOW), "this computer still alerts");
        let desktop = [rule(Target::Channel(Channel::Desktop), None)];
        assert!(!fires(&desktop, &done(1, "dev/app"), Channel::Desktop, NOW));
        assert!(fires(&desktop, &done(1, "dev/app"), Channel::Phone, NOW), "the phone still alerts");
    }

    #[test]
    fn questions_and_approvals_alert_whatever_is_muted() {
        let rules = [
            rule(Target::Agent(1), None),
            rule(Target::Project("dev/app".into()), None),
            rule(Target::Channel(Channel::Desktop), None),
            rule(Target::Channel(Channel::Phone), None),
        ];
        for channel in [Channel::Desktop, Channel::Phone] {
            assert!(fires(&rules, &asking(1, "dev/app"), channel, NOW));
            assert!(!fires(&rules, &done(1, "dev/app"), channel, NOW));
        }
    }

    #[test]
    fn failing_checks_are_news_not_a_question_so_every_kind_of_mute_silences_them() {
        let checks = Alert { cause: Cause::Checks(17), ..done(1, "dev/app") };
        let waiting_checks = Alert { cause: Cause::Checks(17), ..asking(1, "dev/app") };
        for channel in [Channel::Desktop, Channel::Phone] {
            assert!(fires(&[], &checks, channel, NOW));
            for target in [Target::Agent(1), Target::Project("dev/app".into()), Target::Channel(channel)] {
                assert!(!fires(&[rule(target.clone(), None)], &checks, channel, NOW), "{target:?}");
                assert!(!fires(&[rule(target, None)], &waiting_checks, channel, NOW));
            }
            assert!(!asks_for_you(&checks));
            assert!(asks_for_you(&asking(1, "dev/app")));
        }
        assert!(!fires_remote(&[rule(Target::Channel(Channel::Phone), None)], &checks, Channel::Phone, NOW));
    }

    #[test]
    fn a_failed_routine_is_a_call_for_you_so_no_mute_and_no_focus_silences_it() {
        let home = temp_home("routine-failed");
        let failed = Alert { cause: Cause::Routine, ..done(1, "dev/app") };
        assert!(asks_for_you(&failed));
        let everything = [
            rule(Target::Agent(1), None),
            rule(Target::Project("dev/app".into()), None),
            rule(Target::Channel(Channel::Desktop), None),
            rule(Target::Channel(Channel::Phone), None),
        ];
        for channel in [Channel::Desktop, Channel::Phone] {
            assert!(fires(&everything, &failed, channel, NOW), "{channel:?}");
            assert!(fires_remote(&everything, &failed, channel, NOW), "{channel:?}");
        }
        let mut mutes = focused("project:dev/other", None);
        mutes.set(Target::Agent(1), None, NOW).unwrap();
        let normal = done(1, "dev/app");
        assert_eq!(ids(mutes.deliver(&home, &[failed, normal], Channel::Desktop, false, NOW)), [1]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_timed_rule_stops_applying_when_it_expires() {
        let rules = [rule(Target::Agent(1), Some(NOW + HOUR))];
        assert!(!fires(&rules, &done(1, "p"), Channel::Desktop, NOW));
        assert!(!fires(&rules, &done(1, "p"), Channel::Desktop, NOW + HOUR - 1));
        assert!(fires(&rules, &done(1, "p"), Channel::Desktop, NOW + HOUR), "it ends at the stated millisecond");
        assert!(fires(&rules, &done(1, "p"), Channel::Desktop, NOW + 5 * HOUR));
    }

    #[test]
    fn the_alerts_of_another_computer_only_follow_the_channel_rules() {
        let rules = [rule(Target::Agent(3), None), rule(Target::Project("dev/app".into()), None)];
        assert!(!fires(&rules, &done(3, "dev/app"), Channel::Desktop, NOW), "this computer's own agent 3");
        for channel in [Channel::Desktop, Channel::Phone] {
            assert!(fires_remote(&rules, &done(3, "dev/app"), channel, NOW), "agent 3 of the other computer is not it");
            assert!(fires_remote(&rules, &done(7, "dev/app"), channel, NOW), "nor is its project");
        }
        let phone = [rule(Target::Channel(Channel::Phone), Some(NOW + HOUR))];
        assert!(!fires_remote(&phone, &done(3, "p"), Channel::Phone, NOW));
        assert!(fires_remote(&phone, &done(3, "p"), Channel::Desktop, NOW));
        assert!(fires_remote(&phone, &done(3, "p"), Channel::Phone, NOW + HOUR), "an expired rule is gone");
        let everything = [rule(Target::Channel(Channel::Desktop), None)];
        assert!(fires_remote(&everything, &asking(3, "p"), Channel::Desktop, NOW), "a question still rings");
        let mut mutes = Mutes::default();
        mutes.set(Target::Agent(3), None, NOW).unwrap();
        mutes.set(Target::Channel(Channel::Phone), None, NOW).unwrap();
        let alerts = [done(3, "p"), asking(3, "p")];
        assert_eq!(mutes.allowed_remote(&alerts, Channel::Desktop, NOW).len(), 2);
        assert_eq!(mutes.allowed_remote(&alerts, Channel::Phone, NOW), [asking(3, "p")]);
        assert_eq!(mutes.allowed(&alerts, Channel::Desktop, NOW), [asking(3, "p")]);
    }

    #[test]
    fn forgetting_an_agent_drops_only_its_own_rules() {
        let mut mutes = Mutes::default();
        mutes.set(Target::Agent(1), None, NOW).unwrap();
        mutes.set(Target::Agent(2), Some(NOW + HOUR), NOW).unwrap();
        mutes.set(Target::Project("p".into()), None, NOW).unwrap();
        mutes.set(Target::Channel(Channel::Phone), None, NOW).unwrap();
        assert!(mutes.forget(1));
        assert!(!mutes.forget(1), "nothing left to forget");
        assert!(!mutes.forget(9));
        assert_eq!(mutes.rules().len(), 3);
        assert!(!mutes.rules().iter().any(|rule| rule.target == Target::Agent(1)));
    }

    #[test]
    fn an_always_rule_never_expires() {
        let rules = [rule(Target::Agent(1), None)];
        assert!(!fires(&rules, &done(1, "p"), Channel::Desktop, NOW + 400 * 24 * HOUR));
    }

    #[test]
    fn any_matching_rule_is_enough_and_an_expired_one_does_not_hide_a_live_one() {
        let rules = [rule(Target::Agent(1), Some(NOW - 1)), rule(Target::Project("p".into()), None)];
        assert!(!fires(&rules, &done(1, "p"), Channel::Phone, NOW));
        assert!(fires(&rules, &done(1, "q"), Channel::Phone, NOW));
    }

    #[test]
    fn setting_a_rule_replaces_the_one_for_the_same_target() {
        let mut mutes = Mutes::default();
        mutes.set(Target::Agent(1), Some(NOW + HOUR), NOW).unwrap();
        mutes.set(Target::Project("p".into()), None, NOW).unwrap();
        mutes.set(Target::Agent(1), None, NOW).unwrap();
        assert_eq!(mutes.rules().len(), 2);
        assert!(mutes.rules().contains(&rule(Target::Agent(1), None)));
        mutes.clear(&Target::Agent(1), NOW);
        assert_eq!(mutes.rules(), [rule(Target::Project("p".into()), None)]);
        mutes.clear(&Target::Agent(9), NOW);
        assert_eq!(mutes.rules().len(), 1);
    }

    #[test]
    fn expired_rules_are_dropped_when_the_rules_change_and_left_out_of_the_active_list() {
        let mut mutes = Mutes::default();
        mutes.set(Target::Agent(1), Some(NOW + HOUR), NOW).unwrap();
        mutes.set(Target::Agent(2), None, NOW).unwrap();
        assert_eq!(mutes.active(NOW + 2 * HOUR), [rule(Target::Agent(2), None)]);
        assert_eq!(mutes.rules().len(), 2, "reading never rewrites");
        mutes.set(Target::Agent(3), None, NOW + 2 * HOUR).unwrap();
        assert_eq!(mutes.rules().len(), 2, "the expired rule went away with the change");
    }

    #[test]
    fn a_time_in_the_past_or_too_far_ahead_is_refused() {
        let mut mutes = Mutes::default();
        assert_eq!(mutes.set(Target::Agent(1), Some(NOW), NOW).unwrap_err(), PAST);
        assert_eq!(mutes.set(Target::Agent(1), Some(NOW - 5), NOW).unwrap_err(), PAST);
        assert_eq!(mutes.set(Target::Agent(1), Some(NOW + MAX_MUTE_MS + 1), NOW).unwrap_err(), TOO_FAR);
        assert!(mutes.set(Target::Agent(1), Some(NOW + MAX_MUTE_MS), NOW).is_ok());
    }

    #[test]
    fn the_number_of_rules_is_bounded() {
        let mut mutes = Mutes::default();
        for id in 0..MAX_RULES as AgentId {
            mutes.set(Target::Agent(id), None, NOW).unwrap();
        }
        assert_eq!(mutes.set(Target::Agent(MAX_RULES as AgentId), None, NOW).unwrap_err(), TOO_MANY);
        assert!(mutes.set(Target::Agent(0), Some(NOW + HOUR), NOW).is_ok(), "changing a rule is not adding one");
        assert_eq!(mutes.rules().len(), MAX_RULES);
    }

    #[test]
    fn allowed_keeps_questions_and_the_alerts_that_are_not_muted_in_order() {
        let mut mutes = Mutes::default();
        mutes.set(Target::Project("p".into()), None, NOW).unwrap();
        let alerts = [done(1, "p"), asking(2, "p"), done(3, "q")];
        let ids = |list: Vec<Alert>| list.iter().map(|alert| alert.id).collect::<Vec<_>>();
        assert_eq!(ids(mutes.allowed(&alerts, Channel::Desktop, NOW)), [2, 3]);
        assert_eq!(ids(Mutes::default().allowed(&alerts, Channel::Phone, NOW)), [1, 2, 3]);
    }

    #[test]
    fn the_wire_format_is_stable_for_the_phone() {
        let rules = vec![
            rule(Target::Agent(4), Some(9)),
            rule(Target::Project("dev/app".into()), None),
            rule(Target::Channel(Channel::Phone), None),
        ];
        let text = serde_json::to_string(&rules).unwrap();
        assert_eq!(
            text,
            r#"[{"target":{"kind":"agent","value":4},"until":9},{"target":{"kind":"project","value":"dev/app"}},{"target":{"kind":"channel","value":"phone"}}]"#
        );
        assert_eq!(serde_json::from_str::<Vec<Rule>>(&text).unwrap(), rules);
    }

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-mute-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    #[test]
    fn the_rules_survive_a_restart_and_an_empty_set_leaves_no_file() {
        let home = temp_home("persist");
        assert_eq!(load(&home), Mutes::default());
        let mut mutes = Mutes::default();
        mutes.set(Target::Agent(1), Some(NOW + HOUR), NOW).unwrap();
        mutes.set(Target::Channel(Channel::Phone), None, NOW).unwrap();
        save(&home, &mutes).unwrap();
        assert_eq!(load(&home), mutes);
        mutes.clear(&Target::Agent(1), NOW);
        mutes.clear(&Target::Channel(Channel::Phone), NOW);
        save(&home, &mutes).unwrap();
        assert!(!path(&home).exists());
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_damaged_file_means_no_rules_rather_than_no_alerts() {
        let home = temp_home("damaged");
        std::fs::write(path(&home), "{ not json").unwrap();
        assert_eq!(load(&home), Mutes::default());
        let _ = std::fs::remove_dir_all(home.root());
    }

    fn focused(text: &str, until: Option<u64>) -> Mutes {
        let mut mutes = Mutes::default();
        mutes.set_focus(FocusOn::Filter(text.into()), until, NOW, &[]).unwrap();
        mutes
    }

    fn ids(list: Vec<Alert>) -> Vec<AgentId> {
        list.iter().map(|alert| alert.id).collect()
    }

    #[test]
    fn in_focus_only_the_agents_that_match_alert_when_they_finish() {
        let home = temp_home("focus-match");
        let mutes = focused("project:dev/app", None);
        let alerts = [done(1, "dev/app"), done(2, "dev/other")];
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW)), [1]);
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Phone, false, NOW)), [1], "every channel");
        assert_eq!(ids(Mutes::default().deliver(&home, &alerts, Channel::Desktop, false, NOW)), [1, 2]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_question_or_an_approval_alerts_even_outside_the_focus() {
        let home = temp_home("focus-question");
        let mutes = focused("project:dev/app", None);
        let alerts = [asking(2, "dev/other"), done(3, "dev/other")];
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW)), [2]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn failing_checks_outside_the_focus_stay_quiet_and_inside_it_still_alert() {
        let home = temp_home("focus-checks");
        let mutes = focused("project:dev/app", None);
        let inside = Alert { cause: Cause::Checks(5), ..done(1, "dev/app") };
        let outside = Alert { cause: Cause::Checks(6), ..done(2, "dev/other") };
        let waiting_outside = Alert { cause: Cause::Checks(6), ..asking(3, "dev/other") };
        let all = [inside, outside, waiting_outside];
        assert_eq!(ids(mutes.deliver(&home, &all, Channel::Phone, false, NOW)), [1]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_focus_uses_the_facts_the_window_sent_with_the_alert() {
        let home = temp_home("focus-facts");
        let mutes = focused("tests:fail", None);
        let failing = Alert { facts: Facts { test_failed: true, ..Facts::default() }, ..done(1, "p") };
        assert_eq!(ids(mutes.deliver(&home, &[failing, done(2, "p")], Channel::Desktop, false, NOW)), [1]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn muting_still_applies_inside_the_focus() {
        let home = temp_home("focus-and-mute");
        let mut mutes = focused("project:dev/app", None);
        mutes.set(Target::Agent(1), None, NOW).unwrap();
        let alerts = [done(1, "dev/app"), done(2, "dev/app")];
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW)), [2]);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_timed_focus_ends_at_the_stated_millisecond() {
        let home = temp_home("focus-expiry");
        let mutes = focused("project:dev/app", Some(NOW + HOUR));
        let alerts = [done(2, "dev/other")];
        assert!(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW + HOUR - 1).is_empty());
        assert_eq!(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW + HOUR).len(), 1);
        assert!(mutes.focus(NOW + HOUR - 1).is_some());
        assert!(mutes.focus(NOW + HOUR).is_none(), "an ended focus is not shown");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_alerts_of_another_computer_ignore_the_focus() {
        let home = temp_home("focus-remote");
        let mutes = focused("project:dev/app", None);
        assert_eq!(mutes.deliver(&home, &[done(2, "dev/other")], Channel::Desktop, true, NOW).len(), 1);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_focus_on_a_view_follows_the_edits_of_the_view_and_a_deleted_view_means_no_focus() {
        let home = temp_home("focus-view");
        let id =
            views::edit(&home, |views| views.add("Work", "project:dev/app", "manual").map(|_| ())).unwrap().views()[0]
                .id;
        let mut mutes = Mutes::default();
        mutes.set_focus(FocusOn::View(id), None, NOW, views::load(&home).views()).unwrap();
        let alerts = [done(1, "dev/app"), done(2, "dev/other")];
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW)), [1]);
        views::edit(&home, |views| views.update(id, "project:dev/other", "manual")).unwrap();
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW)), [2], "the later edit counts");
        views::edit(&home, |views| views.remove(id)).unwrap();
        assert_eq!(ids(mutes.deliver(&home, &alerts, Channel::Desktop, false, NOW)), [1, 2], "nothing to focus on");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_focus_needs_a_filter_or_a_view_that_exists_and_a_sane_time() {
        let mut mutes = Mutes::default();
        let none: &[SavedView] = &[];
        assert_eq!(mutes.set_focus(FocusOn::Filter("  ".into()), None, NOW, none).unwrap_err(), FOCUS_EMPTY);
        assert_eq!(mutes.set_focus(FocusOn::View(4), None, NOW, none).unwrap_err(), FOCUS_UNKNOWN);
        let long = "a".repeat(views::MAX_FILTER_CHARS + 1);
        assert_eq!(mutes.set_focus(FocusOn::Filter(long), None, NOW, none).unwrap_err(), FOCUS_TOO_LONG);
        let on = FocusOn::Filter("x".into());
        assert_eq!(mutes.set_focus(on.clone(), Some(NOW), NOW, none).unwrap_err(), PAST);
        assert_eq!(mutes.set_focus(on.clone(), Some(NOW + MAX_MUTE_MS + 1), NOW, none).unwrap_err(), TOO_FAR);
        assert!(mutes.focus(NOW).is_none());
        assert!(mutes.set_focus(on, Some(NOW + HOUR), NOW, none).is_ok());
        mutes.clear_focus();
        assert!(mutes.focus(NOW).is_none());
    }

    #[test]
    fn deleting_the_view_a_focus_points_at_ends_that_focus_and_nothing_else() {
        let views = [SavedView { id: 4, name: "Work".into(), filter: "is:done".into(), sort: "manual".into() }];
        let mut mutes = Mutes::default();
        mutes.set_focus(FocusOn::View(4), None, NOW, &views).unwrap();
        mutes.end_focus_on_view(5);
        assert!(mutes.focus(NOW).is_some(), "another view was deleted");
        mutes.end_focus_on_view(4);
        assert!(mutes.focus(NOW).is_none());
        let mut text = focused("is:done", None);
        text.end_focus_on_view(4);
        assert!(text.focus(NOW).is_some(), "a focus on a filter is not a view");
    }

    #[test]
    fn the_focus_survives_a_restart_and_a_file_with_only_rules_still_reads() {
        let home = temp_home("focus-persist");
        let mutes = focused("is:done", Some(NOW + HOUR));
        save(&home, &mutes).unwrap();
        assert_eq!(load(&home), mutes);
        assert_eq!(load(&home).focus(NOW).unwrap().on, FocusOn::Filter("is:done".into()));
        let mut cleared = load(&home);
        cleared.clear_focus();
        save(&home, &cleared).unwrap();
        assert!(!path(&home).exists(), "no rules and no focus leaves no file");
        std::fs::write(path(&home), r#"{"rules":[{"target":{"kind":"agent","value":1}}]}"#).unwrap();
        assert!(load(&home).focus(NOW).is_none());
        assert_eq!(load(&home).rules().len(), 1);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn the_focus_wire_format_is_stable_for_the_phone() {
        let focus = Focus { on: FocusOn::View(3), until: Some(9) };
        let text = serde_json::to_string(&focus).unwrap();
        assert_eq!(text, r#"{"on":{"kind":"view","value":3},"until":9}"#);
        assert_eq!(serde_json::from_str::<Focus>(&text).unwrap(), focus);
        let typed = Focus { on: FocusOn::Filter("is:done".into()), until: None };
        assert_eq!(serde_json::to_string(&typed).unwrap(), r#"{"on":{"kind":"filter","value":"is:done"}}"#);
    }
}
