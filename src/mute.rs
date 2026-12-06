use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::model::{AgentId, AgentState};
use crate::notify::{Alert, Cause};
use crate::orchestrator::relay;
use crate::paths::Home;

pub const FILE: &str = "mutes.json";
const LOCK_FILE: &str = "mutes.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub type Stamp = Option<(SystemTime, u64)>;
pub const MAX_RULES: usize = 200;
pub const MAX_MUTE_MS: u64 = 31 * 24 * 60 * 60 * 1000;
const PAST: &str = "that time has already passed";
const TOO_FAR: &str = "alerts can be muted for up to 31 days, or until unmuted";
const TOO_MANY: &str = "too many muted agents and projects; unmute some first";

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

pub fn asks_for_you(alert: &Alert) -> bool {
    alert.state != AgentState::Done && alert.cause == Cause::Agent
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
}

impl Mutes {
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn active(&self, now: u64) -> Vec<Rule> {
        self.rules.iter().filter(|rule| rule.active(now)).cloned().collect()
    }

    pub fn set(&mut self, target: Target, until: Option<u64>, now: u64) -> Result<(), String> {
        if let Some(until) = until {
            if until <= now {
                return Err(PAST.to_string());
            }
            if until - now > MAX_MUTE_MS {
                return Err(TOO_FAR.to_string());
            }
        }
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

    pub fn forget(&mut self, agent: AgentId) -> bool {
        let before = self.rules.len();
        self.rules.retain(|rule| rule.target != Target::Agent(agent));
        self.rules.len() != before
    }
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

pub fn save(home: &Home, mutes: &Mutes) -> io::Result<()> {
    if mutes.rules.is_empty() {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), mutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentKind;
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
}
