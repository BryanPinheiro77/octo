use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::fsutil;
use crate::launch::{claude_home, codex_home};
use crate::model::AgentKind;

pub const MAX_MODELS: usize = 32;
pub const MAX_MODEL_ID_CHARS: usize = 128;
pub const MAX_EFFORTS: usize = 12;
pub const MAX_EFFORT_ID_CHARS: usize = 32;
const CLAUDE_CATALOG_DIR: &str = "cache/model-catalog";
const CLAUDE_CATALOG_SUFFIX: &str = "-cc.json";
const CLAUDE_MAIN_SECTION: &str = "main";
const CODEX_MODELS_CACHE: &str = "models_cache.json";
const CODEX_LISTED: &str = "list";
const CODEX_EXTRA_HIGH: &str = "xhigh";
const CODEX_EXTRA_HIGH_NAME: &str = "Extra high";
const MODEL_ID_PUNCTUATION: &[char] = &['-', '.', '_', ':', '/', '@', '[', ']'];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub efforts: Vec<Effort>,
    pub default_effort: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effort {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ClaudeCatalogFile {
    fetched_at: u64,
    catalog: ClaudeCatalog,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeCatalog {
    config: ClaudeCatalogConfig,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeCatalogConfig {
    models: Vec<ClaudeModel>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeModel {
    id: String,
    name: String,
    description: Option<String>,
    section: Option<String>,
    thinking: Option<ClaudeThinking>,
    runtime: Option<ClaudeRuntime>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeThinking {
    effort_options: Vec<ClaudeEffort>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeEffort {
    id: String,
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeRuntime {
    default_effort: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CodexModelsCache {
    models: Vec<CodexModel>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CodexModel {
    slug: String,
    display_name: Option<String>,
    description: Option<String>,
    visibility: String,
    priority: i64,
    default_reasoning_level: Option<String>,
    supported_reasoning_levels: Vec<CodexEffort>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CodexEffort {
    effort: String,
    description: Option<String>,
}

pub fn available(kind: AgentKind) -> Vec<Model> {
    match kind {
        AgentKind::Claude => claude_home().map(|home| claude_models(&home)).unwrap_or_default(),
        AgentKind::Codex => codex_home().map(|home| codex_models(&home)).unwrap_or_default(),
        AgentKind::Kilo
        | AgentKind::Opencode
        | AgentKind::Antigravity
        | AgentKind::Grok
        | AgentKind::Qwen
        | AgentKind::Kimi
        | AgentKind::Pi
        | AgentKind::Cursor
        | AgentKind::Kiro
        | AgentKind::Terminal => Vec::new(),
    }
}

pub fn is_valid_effort(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_EFFORT_ID_CHARS
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_MODEL_ID_CHARS
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || MODEL_ID_PUNCTUATION.contains(&c))
}

fn claude_models(claude_home: &Path) -> Vec<Model> {
    let Ok(entries) = fs::read_dir(claude_home.join(CLAUDE_CATALOG_DIR)) else { return Vec::new() };
    let newest = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(CLAUDE_CATALOG_SUFFIX))
        })
        .filter_map(|path| fsutil::read_json_opt::<ClaudeCatalogFile>(&path).ok().flatten())
        .max_by_key(|file| file.fetched_at);
    let Some(file) = newest else { return Vec::new() };
    let models = file
        .catalog
        .config
        .models
        .into_iter()
        .filter(|model| model.section.as_deref() == Some(CLAUDE_MAIN_SECTION))
        .map(|model| {
            let efforts =
                model.thinking.map(|thinking| thinking.effort_options).unwrap_or_default().into_iter().map(|effort| {
                    Effort { name: named(effort.name, &effort.id), description: String::new(), id: effort.id }
                });
            Model {
                name: named(model.name, &model.id),
                description: model.description.unwrap_or_default(),
                efforts: efforts_listed(efforts),
                default_effort: model.runtime.and_then(|runtime| runtime.default_effort),
                id: model.id,
            }
        });
    listed(models)
}

fn codex_models(codex_home: &Path) -> Vec<Model> {
    let Some(cache) = fsutil::read_json_opt::<CodexModelsCache>(&codex_home.join(CODEX_MODELS_CACHE)).ok().flatten()
    else {
        return Vec::new();
    };
    let mut models: Vec<CodexModel> =
        cache.models.into_iter().filter(|model| model.visibility == CODEX_LISTED).collect();
    models.sort_by_key(|model| model.priority);
    listed(models.into_iter().map(|model| {
        let efforts = model.supported_reasoning_levels.into_iter().map(|level| Effort {
            name: effort_name(&level.effort),
            description: level.description.unwrap_or_default(),
            id: level.effort,
        });
        Model {
            name: named(model.display_name.unwrap_or_default(), &model.slug),
            description: model.description.unwrap_or_default(),
            efforts: efforts_listed(efforts),
            default_effort: model.default_reasoning_level,
            id: model.slug,
        }
    }))
}

fn effort_name(id: &str) -> String {
    if id == CODEX_EXTRA_HIGH {
        return CODEX_EXTRA_HIGH_NAME.to_string();
    }
    let mut chars = id.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn efforts_listed(efforts: impl Iterator<Item = Effort>) -> Vec<Effort> {
    let mut found: Vec<Effort> = Vec::new();
    for effort in efforts.filter(|effort| is_valid_effort(&effort.id)) {
        if found.len() >= MAX_EFFORTS {
            break;
        }
        if !found.iter().any(|known| known.id == effort.id) {
            found.push(effort);
        }
    }
    found
}

fn named(name: String, id: &str) -> String {
    if name.trim().is_empty() { id.to_string() } else { name.trim().to_string() }
}

fn listed(models: impl Iterator<Item = Model>) -> Vec<Model> {
    let mut found: Vec<Model> = Vec::new();
    for mut model in models.filter(|model| is_valid_id(&model.id)) {
        model.default_effort =
            model.default_effort.filter(|effort| model.efforts.iter().any(|known| &known.id == effort));
        if found.len() >= MAX_MODELS {
            break;
        }
        if !found.iter().any(|known| known.id == model.id) {
            found.push(model);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    struct Tree(PathBuf);

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tree(tag: &str) -> Tree {
        let dir =
            std::env::temp_dir().join(format!("orkai-models-{tag}-{}-{}", std::process::id(), crate::util::now_ms()));
        fs::create_dir_all(&dir).unwrap();
        Tree(dir)
    }

    fn write(path: &Path, value: serde_json::Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    fn claude_catalog(fetched_at: u64, models: serde_json::Value) -> serde_json::Value {
        json!({ "version": 2, "fetchedAt": fetched_at, "catalog": { "surface": "cc", "config": { "id": "cc", "models": models } } })
    }

    fn ids(models: &[Model]) -> Vec<&str> {
        models.iter().map(|model| model.id.as_str()).collect()
    }

    #[test]
    fn claude_lists_the_main_models_of_its_newest_code_catalog() {
        let home = tree("claude");
        let catalogs = home.0.join(CLAUDE_CATALOG_DIR);
        write(
            &catalogs.join("org-account-cc.json"),
            claude_catalog(
                2_000,
                json!([
                    { "id": "claude-opus-5-5", "name": "Opus 5.5", "description": "For complex work", "section": "main" },
                    { "id": "claude-haiku-5-5", "name": "Haiku 5.5", "section": "main" },
                    { "id": "claude-opus-4-6", "name": "Opus 4.6", "section": "overflow" },
                    { "id": "--settings", "name": "Not a model", "section": "main" }
                ]),
            ),
        );
        write(
            &catalogs.join("old-account-cc.json"),
            claude_catalog(1_000, json!([{ "id": "claude-old", "section": "main" }])),
        );
        write(
            &catalogs.join("org-account-ccd.json"),
            claude_catalog(9_000, json!([{ "id": "desktop-only", "section": "main" }])),
        );
        fs::write(catalogs.join("broken-cc.json"), "{ not json").unwrap();
        let models = claude_models(&home.0);
        assert_eq!(ids(&models), ["claude-opus-5-5", "claude-haiku-5-5"]);
        assert_eq!(models[0].name, "Opus 5.5");
        assert_eq!(models[0].description, "For complex work");
        assert_eq!(models[1].description, "");
    }

    #[test]
    fn codex_lists_the_models_its_cli_shows_in_its_own_order() {
        let home = tree("codex");
        write(
            &home.0.join(CODEX_MODELS_CACHE),
            json!({ "fetched_at": "2026-11-07", "models": [
                { "slug": "gpt-reserve", "display_name": "GPT-Reserve", "visibility": "hide", "priority": 1 },
                { "slug": "gpt-5.6-luna", "display_name": "GPT-5.6-Luna", "visibility": "list", "priority": 4 },
                { "slug": "gpt-6-luna", "display_name": "GPT-6-Luna", "description": "Newest", "visibility": "list", "priority": 2 },
                { "slug": "gpt-5.6-terra", "display_name": "", "visibility": "list", "priority": 3 }
            ] }),
        );
        let models = codex_models(&home.0);
        assert_eq!(ids(&models), ["gpt-6-luna", "gpt-5.6-terra", "gpt-5.6-luna"]);
        assert_eq!(models[0].description, "Newest");
        assert_eq!(models[1].name, "gpt-5.6-terra", "a model without a name shows its id");
    }

    #[test]
    fn a_long_catalog_is_cut_and_repeated_models_are_listed_once() {
        let home = tree("long");
        let many: Vec<serde_json::Value> = (0..MAX_MODELS + 10)
            .map(|n| json!({ "slug": format!("model-{}", n % (MAX_MODELS + 5)), "visibility": "list", "priority": n }))
            .collect();
        write(&home.0.join(CODEX_MODELS_CACHE), json!({ "models": many }));
        let models = codex_models(&home.0);
        assert_eq!(models.len(), MAX_MODELS);
        assert_eq!(ids(&models).iter().filter(|id| **id == "model-0").count(), 1);
    }

    #[test]
    fn missing_or_unreadable_catalogs_list_nothing() {
        let home = tree("missing");
        assert!(claude_models(&home.0).is_empty());
        assert!(codex_models(&home.0).is_empty());
        fs::write(home.0.join(CODEX_MODELS_CACHE), "[]").unwrap();
        assert!(codex_models(&home.0).is_empty());
        assert!(available(AgentKind::Terminal).is_empty());
        assert!(available(AgentKind::Kimi).is_empty());
    }

    #[test]
    fn only_plain_model_ids_reach_the_command_line() {
        for id in [
            "claude-opus-5-5",
            "claude-fable-5-1[1m]",
            "gpt-5.6-terra",
            "opus",
            "us.anthropic.claude:1",
            "org/model@v2",
        ] {
            assert!(is_valid_id(id), "{id}");
        }
        let too_long = "a".repeat(MAX_MODEL_ID_CHARS + 1);
        for id in ["", "-m", "--dangerously-skip-permissions", "opus sonnet", "opus;rm", "modelo-é", too_long.as_str()]
        {
            assert!(!is_valid_id(id), "{id}");
        }
    }

    fn effort_ids(model: &Model) -> Vec<&str> {
        model.efforts.iter().map(|effort| effort.id.as_str()).collect()
    }

    #[test]
    fn claude_models_carry_the_effort_levels_of_their_catalog() {
        let home = tree("claude-effort");
        write(
            &home.0.join(CLAUDE_CATALOG_DIR).join("org-account-cc.json"),
            claude_catalog(
                1_000,
                json!([
                    {
                        "id": "claude-opus-5-5", "name": "Opus 5.5", "section": "main",
                        "thinking": { "type": "effort", "effort_options": [
                            { "id": "low", "name": "Low" },
                            { "id": "medium", "name": "Medium" },
                            { "id": "xhigh", "name": "Extra" },
                            { "id": "max", "name": "" },
                            { "id": "--settings", "name": "Forged" },
                            { "id": "low", "name": "Again" }
                        ] },
                        "runtime": { "effort_levels": ["low", "medium", "xhigh", "max"], "default_effort": "medium" }
                    },
                    { "id": "claude-haiku-5-5", "name": "Haiku 5.5", "section": "main", "runtime": { "default_effort": "high" } }
                ]),
            ),
        );
        let models = claude_models(&home.0);
        assert_eq!(effort_ids(&models[0]), ["low", "medium", "xhigh", "max"]);
        assert_eq!(models[0].efforts[2].name, "Extra");
        assert_eq!(models[0].efforts[3].name, "max", "an effort without a name shows its id");
        assert_eq!(models[0].default_effort.as_deref(), Some("medium"));
        assert!(models[1].efforts.is_empty());
        assert_eq!(models[1].default_effort, None, "a default the model does not offer is dropped");
    }

    #[test]
    fn codex_models_carry_their_reasoning_levels() {
        let home = tree("codex-effort");
        write(
            &home.0.join(CODEX_MODELS_CACHE),
            json!({ "models": [
                {
                    "slug": "gpt-6.2-sol", "display_name": "GPT-6.2-Sol", "visibility": "list", "priority": 1,
                    "default_reasoning_level": "low",
                    "supported_reasoning_levels": [
                        { "effort": "low", "description": "Fast responses" },
                        { "effort": "xhigh" },
                        { "effort": "ultra", "description": "Maximum reasoning with delegation" },
                        { "effort": "a b" }
                    ]
                },
                { "slug": "gpt-6-luna", "visibility": "list", "priority": 2, "default_reasoning_level": "medium" }
            ] }),
        );
        let models = codex_models(&home.0);
        assert_eq!(effort_ids(&models[0]), ["low", "xhigh", "ultra"]);
        assert_eq!(models[0].efforts[0].name, "Low");
        assert_eq!(models[0].efforts[1].name, "Extra high");
        assert_eq!(models[0].efforts[2].description, "Maximum reasoning with delegation");
        assert_eq!(models[0].default_effort.as_deref(), Some("low"));
        assert!(models[1].efforts.is_empty());
        assert_eq!(models[1].default_effort, None);
    }

    #[test]
    fn a_long_effort_list_is_cut() {
        let home = tree("many-efforts");
        let levels: Vec<serde_json::Value> =
            (0..MAX_EFFORTS + 5).map(|n| json!({ "effort": format!("e{n}") })).collect();
        write(
            &home.0.join(CODEX_MODELS_CACHE),
            json!({ "models": [{ "slug": "m", "visibility": "list", "supported_reasoning_levels": levels }] }),
        );
        assert_eq!(codex_models(&home.0)[0].efforts.len(), MAX_EFFORTS);
    }

    #[test]
    fn only_plain_effort_ids_reach_the_command_line() {
        for id in ["low", "xhigh", "max", "ultra", "extra_high", "x-1"] {
            assert!(is_valid_effort(id), "{id}");
        }
        let too_long = "a".repeat(MAX_EFFORT_ID_CHARS + 1);
        for id in ["", "high low", "high;rm", "a=b", "--effort", "-x", too_long.as_str()] {
            assert!(!is_valid_effort(id), "{id}");
        }
    }
}
