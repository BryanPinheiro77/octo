use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::bots::{self, Autonomy, Draft, Triggers};
use crate::commands::manage::describe;
use crate::connectors;
use crate::model::AgentKind;
use crate::routines::Schedule;

const CATALOG_JSON: &str = include_str!("templates/catalog.json");
const PLACEHOLDER_FOLDER: &str = "/placeholder";
const MAX_ID_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 120;

const UNKNOWN: &str = "that template does not exist";
const OFF_NOTE: &str = "The bot is created off: it does not run by itself until you review it and turn it on.";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Engineering,
    Ops,
    Research,
    Personal,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Engineering => "engineering",
            Category::Ops => "ops",
            Category::Research => "research",
            Category::Personal => "personal",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub description: String,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    pub autonomy: Autonomy,
    #[serde(default)]
    pub connectors: Vec<String>,
    pub avatar_seed: String,
    pub avatar_color: String,
}

fn clean_id(id: &str) -> Result<(), String> {
    let valid = !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if valid { Ok(()) } else { Err(format!("template id \"{id}\" must be 1-64 lowercase letters, digits or dashes")) }
}

impl Template {
    fn base(&self, folder: &str, agent: AgentKind) -> Draft {
        let mut draft = Draft::new(&self.name, &self.instructions, agent, folder);
        draft.autonomy = self.autonomy;
        draft.triggers = Triggers { manual: true, schedules: self.schedule.iter().cloned().collect() };
        draft.connectors = self.connectors.clone();
        draft
    }

    fn validate(&self, connector_ids: &HashSet<&str>) -> Result<(), String> {
        let id = &self.id;
        clean_id(id)?;
        if self.description.trim().is_empty()
            || self.description.contains('\n')
            || self.description.chars().count() > MAX_DESCRIPTION_CHARS
        {
            return Err(format!(
                "template \"{id}\" needs a one-line description of up to {MAX_DESCRIPTION_CHARS} characters"
            ));
        }
        if self.autonomy == Autonomy::FullAccess {
            return Err(format!("template \"{id}\" must not default to full access"));
        }
        if let Some(unknown) = self.connectors.iter().find(|connector| !connector_ids.contains(connector.as_str())) {
            return Err(format!("template \"{id}\" names the connector \"{unknown}\", which is not in the catalog"));
        }
        if !bots::valid_avatar_seed(&self.avatar_seed) {
            return Err(format!("template \"{id}\" has an invalid avatar seed"));
        }
        bots::clean_avatar_color(&self.avatar_color).map_err(|error| format!("template \"{id}\": {error}"))?;
        self.base(PLACEHOLDER_FOLDER, AgentKind::Claude)
            .validate()
            .map_err(|error| format!("template \"{id}\": {error}"))
    }

    pub fn draft(&self, folder: &str, agent: AgentKind) -> Result<(Draft, Vec<String>), String> {
        let draft = self.base(folder, agent);
        draft.validate()?;
        let mut notes = vec![OFF_NOTE.to_string()];
        if let Some(schedule) = &self.schedule {
            notes.push(format!("Suggested schedule: {}.", describe(schedule)));
        }
        Ok((Draft { triggers: Triggers::default(), ..draft }, notes))
    }
}

pub fn parse(json: &str) -> Result<Vec<Template>, String> {
    let templates: Vec<Template> = serde_json::from_str(json).map_err(|error| format!("invalid templates: {error}"))?;
    let catalog = connectors::load()?;
    let connector_ids: HashSet<&str> = catalog.iter().map(|entry| entry.id.as_str()).collect();
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for template in &templates {
        template.validate(&connector_ids)?;
        if !ids.insert(template.id.as_str()) {
            return Err(format!("duplicate template id \"{}\"", template.id));
        }
        if !names.insert(template.name.to_lowercase()) {
            return Err(format!("duplicate template name \"{}\"", template.name));
        }
    }
    Ok(templates)
}

pub fn load() -> Result<Vec<Template>, String> {
    parse(CATALOG_JSON)
}

pub fn find(id: &str) -> Result<Template, String> {
    let wanted = id.trim().to_lowercase();
    load()?.into_iter().find(|template| template.id == wanted).ok_or_else(|| UNKNOWN.to_string())
}

pub fn install(id: &str, folder: &str, agent: AgentKind) -> Result<(Draft, Vec<String>), String> {
    find(id)?.draft(folder, agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Template> {
        load().unwrap()
    }

    #[test]
    fn every_template_loads_and_passes_the_bot_validation() {
        let templates = all();
        assert!((12..=16).contains(&templates.len()), "{}", templates.len());
        let ids: HashSet<&str> = templates.iter().map(|template| template.id.as_str()).collect();
        assert_eq!(ids.len(), templates.len(), "ids are unique");
        let catalog = connectors::load().unwrap();
        for template in &templates {
            for connector in &template.connectors {
                assert!(catalog.iter().any(|entry| &entry.id == connector), "{}: {connector}", template.id);
            }
            assert_ne!(template.autonomy, Autonomy::FullAccess, "{}", template.id);
            assert!(template.draft("/work", AgentKind::Codex).is_ok(), "{}", template.id);
        }
    }

    #[test]
    fn the_gallery_covers_the_categories_and_the_schedules_are_sensible() {
        let templates = all();
        for category in [Category::Engineering, Category::Ops, Category::Research, Category::Personal] {
            assert!(templates.iter().any(|template| template.category == category), "{category:?}");
        }
        assert!(templates.iter().any(|template| template.schedule.is_none()), "some are manual");
        assert!(templates.iter().any(|template| template.schedule.is_some()), "some are scheduled");
    }

    #[test]
    fn installing_a_template_gives_an_unsaved_draft_in_the_chosen_folder_and_agent_that_is_manual() {
        let template = find("pr-review-digest").unwrap();
        assert!(template.schedule.is_some());
        let (draft, notes) = install("pr-review-digest", " /srv/app ", AgentKind::Codex).unwrap();
        assert_eq!((draft.folder.as_str(), draft.agent), (" /srv/app ", AgentKind::Codex));
        assert_eq!(draft.name, template.name);
        assert_eq!(draft.instructions, template.instructions);
        assert_eq!(draft.connectors, template.connectors);
        assert_eq!(draft.triggers, Triggers::default(), "no schedule until the user turns it on");
        assert_eq!(draft.check, None);
        assert!(notes[0].contains("off") && notes[1].contains("daily at 09:00"), "{notes:?}");
        let (manual, notes) = install("flaky-test-triage", "/srv/app", AgentKind::Claude).unwrap();
        assert_eq!((manual.triggers, notes.len()), (Triggers::default(), 1));
    }

    #[test]
    fn installing_refuses_an_unknown_template_a_missing_folder_and_a_terminal() {
        assert_eq!(install("nope", "/w", AgentKind::Claude).unwrap_err(), UNKNOWN);
        assert!(install("PR-review-digest", "/w", AgentKind::Claude).is_ok(), "the id ignores case");
        assert!(install("pr-review-digest", "  ", AgentKind::Claude).is_err());
        assert!(install("pr-review-digest", "/w", AgentKind::Terminal).is_err());
    }

    fn entry(id: &str, patch: impl Fn(&mut serde_json::Value)) -> String {
        let mut template = serde_json::json!({
            "id": id, "name": id, "category": "ops", "description": "does a thing", "instructions": "do it",
            "autonomy": "folderOnly", "avatarSeed": "seed", "avatarColor": "#112233"
        });
        patch(&mut template);
        template.to_string()
    }

    #[test]
    fn a_bad_template_is_refused_with_the_reason() {
        let one = |patch: &dyn Fn(&mut serde_json::Value)| parse(&format!("[{}]", entry("good", patch)));
        assert!(one(&|_| {}).is_ok());
        assert!(one(&|t| t["autonomy"] = "fullAccess".into()).unwrap_err().contains("full access"));
        assert!(one(&|t| t["connectors"] = serde_json::json!(["nowhere"])).unwrap_err().contains("not in the catalog"));
        assert!(one(&|t| t["description"] = "two\nlines".into()).unwrap_err().contains("one-line"));
        assert!(one(&|t| t["instructions"] = "  ".into()).is_err());
        assert!(one(&|t| t["avatarColor"] = "red".into()).is_err());
        assert!(one(&|t| t["avatarSeed"] = "a b".into()).is_err());
        assert!(one(&|t| t["id"] = "Bad Id".into()).is_err());
        assert!(one(&|t| t["schedule"] = serde_json::json!({"kind": "every", "hours": 0})).is_err());
        assert!(one(&|t| t["extra"] = true.into()).is_err());
        let twice = format!("[{}, {}]", entry("a", |_| {}), entry("a", |t| t["name"] = "other".into()));
        assert!(parse(&twice).unwrap_err().contains("duplicate template id"));
        let same_name = format!("[{}, {}]", entry("a", |_| {}), entry("b", |t| t["name"] = "A".into()));
        assert!(parse(&same_name).unwrap_err().contains("duplicate template name"));
    }
}
