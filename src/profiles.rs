use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::launch::takes_effort;
use crate::model::{AgentKind, ProfileUse};
use crate::models;
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::tui::app::MAX_RACERS;

pub const FILE: &str = "profiles.json";
const LOCK_FILE: &str = "profiles.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub type Stamp = Option<(SystemTime, u64)>;
pub const MAX_PROFILES: usize = 50;
pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_INSTRUCTIONS_CHARS: usize = 8_000;
const EMPTY_NAME: &str = "give the profile a name";
const NAME_TOO_LONG: &str = "a profile name can have up to 60 characters";
const NAME_WITH_COMMA: &str = "a profile name cannot have commas";
const NOT_AI: &str = "a profile needs an AI agent, not a terminal";
const BAD_MODEL: &str = "that model name is not valid";
const BAD_EFFORT: &str = "that effort level is not valid";
const NO_EFFORT: &str = "that agent has no effort setting";
const INSTRUCTIONS_TOO_LONG: &str = "the instructions can have up to 8000 characters";
const TAKEN: &str = "there is already a profile with that name";
const TOO_MANY: &str = "too many profiles; delete some first";
const UNKNOWN: &str = "that profile no longer exists";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub instructions: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: u64,
    pub name: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub instructions: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: u64,
    pub name: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub has_instructions: bool,
}

impl Profile {
    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id,
            name: self.name.clone(),
            agent: self.agent,
            model: self.model.clone(),
            effort: self.effort.clone(),
            has_instructions: !self.instructions.is_empty(),
        }
    }

    pub fn usage(&self) -> ProfileUse {
        ProfileUse { id: self.id, name: self.name.clone(), instructions: self.instructions.clone() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Profiles {
    profiles: Vec<Profile>,
    next: u64,
}

pub fn handle(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase()
}

fn clean(draft: &Draft) -> Result<Draft, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(EMPTY_NAME.to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NAME_TOO_LONG.to_string());
    }
    if name.contains(',') {
        return Err(NAME_WITH_COMMA.to_string());
    }
    if !draft.agent.is_ai() {
        return Err(NOT_AI.to_string());
    }
    let model = draft.model.as_deref().map(str::trim).filter(|model| !model.is_empty());
    if model.is_some_and(|model| !models::is_valid_id(model)) {
        return Err(BAD_MODEL.to_string());
    }
    let effort = draft.effort.as_deref().map(str::trim).filter(|effort| !effort.is_empty());
    if let Some(effort) = effort {
        if !models::is_valid_effort(effort) {
            return Err(BAD_EFFORT.to_string());
        }
        if !takes_effort(draft.agent) {
            return Err(NO_EFFORT.to_string());
        }
    }
    let instructions = draft.instructions.trim();
    if instructions.chars().count() > MAX_INSTRUCTIONS_CHARS {
        return Err(INSTRUCTIONS_TOO_LONG.to_string());
    }
    Ok(Draft {
        name: name.to_string(),
        agent: draft.agent,
        model: model.map(str::to_string),
        effort: effort.map(str::to_string),
        instructions: instructions.to_string(),
    })
}

impl Profiles {
    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn find(&self, id: u64) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn by_handle(&self, wanted: &str) -> Option<&Profile> {
        let wanted = handle(wanted);
        self.profiles.iter().find(|profile| handle(&profile.name) == wanted)
    }

    fn position(&self, id: u64) -> Result<usize, String> {
        self.profiles.iter().position(|profile| profile.id == id).ok_or_else(|| UNKNOWN.to_string())
    }

    fn free(&self, name: &str, except: Option<u64>) -> Result<(), String> {
        let wanted = handle(name);
        let taken = self.profiles.iter().any(|profile| Some(profile.id) != except && handle(&profile.name) == wanted);
        if taken { Err(TAKEN.to_string()) } else { Ok(()) }
    }

    pub fn add(&mut self, draft: &Draft) -> Result<u64, String> {
        let draft = clean(draft)?;
        self.free(&draft.name, None)?;
        if self.profiles.len() >= MAX_PROFILES {
            return Err(TOO_MANY.to_string());
        }
        let id = self.profiles.iter().map(|profile| profile.id).max().unwrap_or(0).max(self.next) + 1;
        self.next = id;
        self.profiles.push(Profile {
            id,
            name: draft.name,
            agent: draft.agent,
            model: draft.model,
            effort: draft.effort,
            instructions: draft.instructions,
        });
        Ok(id)
    }

    pub fn update(&mut self, id: u64, draft: &Draft) -> Result<(), String> {
        let at = self.position(id)?;
        let draft = clean(draft)?;
        self.free(&draft.name, Some(id))?;
        self.profiles[at] = Profile {
            id,
            name: draft.name,
            agent: draft.agent,
            model: draft.model,
            effort: draft.effort,
            instructions: draft.instructions,
        };
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let at = self.position(id)?;
        self.profiles.remove(at);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Racer {
    Kind(AgentKind),
    Profile(String),
}

pub fn parse_racers(arg: &str) -> Option<(Vec<Racer>, String)> {
    let mut rest = arg.trim();
    if !rest.starts_with('@') {
        return None;
    }
    let mut racers = Vec::new();
    while racers.is_empty() || rest.starts_with('@') {
        let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        for part in word.split(',') {
            racers.push(match part.strip_prefix('@') {
                Some(name) if !name.is_empty() => Racer::Profile(name.to_string()),
                Some(_) => return None,
                None => Racer::Kind(AgentKind::parse(part).filter(|kind| kind.is_ai())?),
            });
        }
        rest = tail.trim_start();
    }
    let task = rest.trim();
    (racers.len() >= 2 && racers.len() <= MAX_RACERS && !task.is_empty()).then(|| (racers, task.to_string()))
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = std::fs::metadata(path(home)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn edit<T>(home: &Home, change: impl FnOnce(&mut Profiles) -> Result<T, String>) -> Result<(Profiles, T), String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let mut profiles = load(home);
    let made = change(&mut profiles)?;
    save(home, &profiles).map_err(|err| format!("could not keep the profiles: {err}"))?;
    Ok((profiles, made))
}

pub fn load(home: &Home) -> Profiles {
    fsutil::read_json_opt::<Profiles>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn save(home: &Home, profiles: &Profiles) -> io::Result<()> {
    if profiles.profiles.is_empty() && profiles.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), profiles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::now_ms;

    fn draft(name: &str, agent: AgentKind) -> Draft {
        Draft { name: name.into(), agent, model: None, effort: None, instructions: String::new() }
    }

    fn reviewer() -> Draft {
        Draft {
            name: "  Reviewer  ".into(),
            agent: AgentKind::Claude,
            model: Some(" claude-opus-5-5 ".into()),
            effort: Some("high".into()),
            instructions: "  Review the diff, do not edit files.  ".into(),
        }
    }

    fn names(profiles: &Profiles) -> Vec<&str> {
        profiles.profiles().iter().map(|profile| profile.name.as_str()).collect()
    }

    #[test]
    fn a_profile_keeps_its_agent_model_effort_and_instructions_trimmed_with_a_new_id() {
        let mut profiles = Profiles::default();
        let first = profiles.add(&reviewer()).unwrap();
        let second = profiles.add(&draft("Tests", AgentKind::Codex)).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            profiles.profiles()[0],
            Profile {
                id: first,
                name: "Reviewer".into(),
                agent: AgentKind::Claude,
                model: Some("claude-opus-5-5".into()),
                effort: Some("high".into()),
                instructions: "Review the diff, do not edit files.".into(),
            }
        );
        assert_eq!(profiles.find(second).unwrap().model, None);
    }

    #[test]
    fn a_profile_is_refused_when_the_name_the_agent_the_model_the_effort_or_the_instructions_are_wrong() {
        let mut profiles = Profiles::default();
        let with = |change: &dyn Fn(&mut Draft)| {
            let mut draft = reviewer();
            change(&mut draft);
            draft
        };
        assert_eq!(profiles.add(&with(&|d| d.name = "   ".into())).unwrap_err(), EMPTY_NAME);
        assert_eq!(profiles.add(&with(&|d| d.name = "a".repeat(MAX_NAME_CHARS + 1))).unwrap_err(), NAME_TOO_LONG);
        assert_eq!(profiles.add(&with(&|d| d.name = "a,b".into())).unwrap_err(), NAME_WITH_COMMA);
        assert_eq!(profiles.add(&with(&|d| d.agent = AgentKind::Terminal)).unwrap_err(), NOT_AI);
        assert_eq!(profiles.add(&with(&|d| d.model = Some("--bypass".into()))).unwrap_err(), BAD_MODEL);
        assert_eq!(profiles.add(&with(&|d| d.effort = Some("a b".into()))).unwrap_err(), BAD_EFFORT);
        assert_eq!(
            profiles
                .add(&with(&|d| {
                    d.agent = AgentKind::Kilo;
                    d.effort = Some("high".into());
                }))
                .unwrap_err(),
            NO_EFFORT
        );
        assert_eq!(
            profiles.add(&with(&|d| d.instructions = "x".repeat(MAX_INSTRUCTIONS_CHARS + 1))).unwrap_err(),
            INSTRUCTIONS_TOO_LONG
        );
        assert!(profiles.profiles().is_empty());
        assert!(profiles.add(&with(&|d| d.name = "é".repeat(MAX_NAME_CHARS))).is_ok(), "the limit counts characters");
        assert!(
            profiles
                .add(&with(&|d| {
                    d.name = "Long".into();
                    d.instructions = "é".repeat(MAX_INSTRUCTIONS_CHARS);
                }))
                .is_ok()
        );
        let blank = Draft { model: Some("  ".into()), effort: Some("".into()), ..draft("Plain", AgentKind::Claude) };
        let id = profiles.add(&blank).unwrap();
        assert_eq!((profiles.find(id).unwrap().model.clone(), profiles.find(id).unwrap().effort.clone()), (None, None));
    }

    #[test]
    fn names_are_unique_by_the_handle_a_race_types_and_the_number_of_profiles_is_bounded() {
        let mut profiles = Profiles::default();
        profiles.add(&draft("Code Reviewer", AgentKind::Claude)).unwrap();
        assert_eq!(profiles.add(&draft("code reviewer", AgentKind::Claude)).unwrap_err(), TAKEN);
        assert_eq!(profiles.add(&draft("code-reviewer", AgentKind::Codex)).unwrap_err(), TAKEN);
        assert_eq!(handle("  Code   Reviewer "), "code-reviewer");
        assert_eq!(profiles.by_handle("CODE-reviewer").unwrap().name, "Code Reviewer");
        assert!(profiles.by_handle("nobody").is_none());
        for number in 1..MAX_PROFILES {
            profiles.add(&draft(&format!("profile {number}"), AgentKind::Claude)).unwrap();
        }
        assert_eq!(profiles.add(&draft("one more", AgentKind::Claude)).unwrap_err(), TOO_MANY);
        assert_eq!(profiles.profiles().len(), MAX_PROFILES);
    }

    #[test]
    fn updating_replaces_every_field_and_a_profile_may_keep_its_own_name() {
        let mut profiles = Profiles::default();
        let id = profiles.add(&reviewer()).unwrap();
        profiles.add(&draft("Tests", AgentKind::Codex)).unwrap();
        let changed = Draft {
            name: "reviewer".into(),
            agent: AgentKind::Codex,
            model: None,
            effort: None,
            instructions: "Only tests".into(),
        };
        profiles.update(id, &changed).unwrap();
        assert_eq!(profiles.find(id).unwrap().agent, AgentKind::Codex);
        assert_eq!(profiles.find(id).unwrap().model, None);
        assert_eq!(profiles.update(id, &draft("TESTS", AgentKind::Claude)).unwrap_err(), TAKEN);
        assert_eq!(profiles.update(99, &reviewer()).unwrap_err(), UNKNOWN);
        assert_eq!(names(&profiles), ["reviewer", "Tests"]);
    }

    #[test]
    fn deleting_never_reuses_an_id() {
        let mut profiles = Profiles::default();
        profiles.add(&draft("One", AgentKind::Claude)).unwrap();
        let last = profiles.add(&draft("Two", AgentKind::Claude)).unwrap();
        profiles.remove(last).unwrap();
        let again = profiles.add(&draft("Again", AgentKind::Claude)).unwrap();
        assert!(again > last);
        assert_eq!(profiles.remove(last).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn the_summary_is_short_and_says_whether_there_are_instructions_and_the_usage_carries_them() {
        let mut profiles = Profiles::default();
        let id = profiles.add(&reviewer()).unwrap();
        let profile = profiles.find(id).unwrap();
        let summary = profile.summary();
        assert!(summary.has_instructions);
        let text = serde_json::to_string(&summary).unwrap();
        assert_eq!(
            text,
            r#"{"id":1,"name":"Reviewer","agent":"claude","model":"claude-opus-5-5","effort":"high","hasInstructions":true}"#
        );
        assert!(!text.contains("Review the diff"));
        let usage = profile.usage();
        assert_eq!((usage.id, usage.name.as_str()), (1, "Reviewer"));
        assert_eq!(usage.instructions, "Review the diff, do not edit files.");
        let old: Profile = serde_json::from_str(r#"{"id":2,"name":"x","agent":"codex"}"#).unwrap();
        assert_eq!((old.model, old.effort, old.instructions.as_str()), (None, None, ""));
    }

    #[test]
    fn a_race_can_name_profiles_with_at_signs_and_mix_agents_and_a_plain_race_is_left_alone() {
        let profile = |name: &str| Racer::Profile(name.to_string());
        assert_eq!(
            parse_racers("@Reviewer @Tests fix the login"),
            Some((vec![profile("Reviewer"), profile("Tests")], "fix the login".to_string()))
        );
        assert_eq!(
            parse_racers("@Reviewer,codex fix @login"),
            Some((vec![profile("Reviewer"), Racer::Kind(AgentKind::Codex)], "fix @login".to_string()))
        );
        assert_eq!(
            parse_racers("  @a,@b @c do it  "),
            Some((vec![profile("a"), profile("b"), profile("c")], "do it".to_string()))
        );
        assert_eq!(parse_racers("cc,codex fix it"), None, "a race of agents is parsed elsewhere");
        assert_eq!(parse_racers("@Reviewer fix it"), None, "a race takes at least two");
        assert_eq!(parse_racers("@a @b"), None, "a race needs a task");
        assert_eq!(parse_racers("@a,terminal fix"), None);
        assert_eq!(parse_racers("@a,@ fix"), None);
        assert!(parse_racers("@a @b @c @d @e fix").is_none(), "more than the racers a race takes");
        assert!(parse_racers("@a @b @c @d fix").is_some());
    }

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-profiles-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    #[test]
    fn the_profiles_survive_a_restart_and_an_emptied_list_keeps_its_counter_so_an_id_is_never_reused() {
        let home = temp_home("persist");
        assert_eq!(load(&home), Profiles::default());
        let (kept, id) = edit(&home, |profiles| profiles.add(&reviewer())).unwrap();
        assert_eq!(load(&home), kept);
        edit(&home, |profiles| profiles.remove(id)).unwrap();
        assert!(load(&home).profiles().is_empty());
        let (again, new_id) = edit(&home, |profiles| profiles.add(&reviewer())).unwrap();
        assert!(new_id > id, "the new profile must not take the id of the deleted one");
        assert_eq!(again.profiles().len(), 1);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_failed_change_writes_nothing_and_each_edit_starts_from_the_file() {
        let home = temp_home("edit");
        edit(&home, |profiles| profiles.add(&draft("One", AgentKind::Claude))).unwrap();
        let before = std::fs::read(path(&home)).unwrap();
        assert!(edit(&home, |profiles| profiles.add(&draft("one", AgentKind::Claude))).is_err());
        assert_eq!(std::fs::read(path(&home)).unwrap(), before);
        let other = load(&home);
        edit(&home, |profiles| profiles.add(&draft("Two", AgentKind::Codex))).unwrap();
        let (merged, _) = edit(&home, |profiles| profiles.add(&draft("Three", AgentKind::Claude))).unwrap();
        assert_eq!(names(&merged), ["One", "Two", "Three"]);
        assert_eq!(other.profiles().len(), 1);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_damaged_file_means_no_profiles() {
        let home = temp_home("damaged");
        std::fs::write(path(&home), "{ not json").unwrap();
        assert_eq!(load(&home), Profiles::default());
        let _ = std::fs::remove_dir_all(home.root());
    }
}
