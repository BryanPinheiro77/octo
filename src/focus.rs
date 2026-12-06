use crate::model::AgentState;
use crate::notify::Alert;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Facet {
    Is,
    Agent,
    Project,
    Device,
    Has,
    Tests,
    Usage,
    Race,
}

const FACETS: [(Facet, &str); 8] = [
    (Facet::Is, "is"),
    (Facet::Agent, "agent"),
    (Facet::Project, "project"),
    (Facet::Device, "device"),
    (Facet::Has, "has"),
    (Facet::Tests, "tests"),
    (Facet::Usage, "usage"),
    (Facet::Race, "race"),
];

const STATE_WORDS: [&str; 4] = ["waiting", "working", "done", "idle"];
const HAS_WORDS: [&str; 2] = ["worktree", "diff"];
const TESTS_WORD: &str = "fail";
const RACE_WORD: &str = "open";
const MAX_PERCENT: u32 = 100;
const MAX_PERCENT_DIGITS: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    words: Vec<String>,
    terms: Vec<(Facet, String)>,
}

fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for char in text.chars() {
        if let Some(open) = quote {
            if char == open {
                quote = None;
            } else {
                current.push(char);
            }
        } else if char == '"' || char == '\'' {
            quote = Some(char);
            started = true;
        } else if char.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut current));
            }
            current.clear();
            started = false;
        } else {
            current.push(char);
            started = true;
        }
    }
    if started {
        args.push(current);
    }
    args
}

fn usage_threshold(raw: &str) -> Option<String> {
    let digits = raw.strip_prefix('>').unwrap_or(raw);
    let digits = digits.strip_suffix('%').unwrap_or(digits);
    let valid = (1..=MAX_PERCENT_DIGITS).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit());
    let percent: u32 = digits.parse().ok().filter(|_| valid)?;
    (percent <= MAX_PERCENT).then(|| format!(">{percent}%"))
}

fn facet_value(facet: Facet, raw: &str) -> Option<String> {
    let value = raw.to_lowercase();
    match facet {
        Facet::Usage => usage_threshold(&value),
        Facet::Tests => (value == TESTS_WORD).then_some(value),
        Facet::Race => (value == RACE_WORD).then_some(value),
        Facet::Is if value == "needs" => Some("waiting".to_string()),
        Facet::Is => STATE_WORDS.contains(&value.as_str()).then_some(value),
        Facet::Has => HAS_WORDS.contains(&value.as_str()).then_some(value),
        Facet::Agent => Some(value),
        Facet::Project | Facet::Device => Some(raw.to_string()),
    }
}

fn column(state: AgentState) -> &'static str {
    match state {
        AgentState::Paused => "waiting",
        AgentState::Working => "working",
        AgentState::Done => "done",
        _ => "idle",
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn term_matches(facet: Facet, value: &str, alert: &Alert) -> bool {
    match facet {
        Facet::Is => column(alert.state) == value,
        Facet::Agent => value == format!("{:?}", alert.kind).to_lowercase() || value == alert.kind.label(),
        Facet::Project => same(&alert.project, value) || same(alert.project.rsplit('/').next().unwrap_or(""), value),
        Facet::Device => false,
        Facet::Has => (value == "worktree" && alert.facts.worktree) || (value == "diff" && alert.facts.diff),
        Facet::Tests => alert.facts.test_failed,
        Facet::Usage => {
            let threshold: u32 = value.trim_start_matches('>').trim_end_matches('%').parse().unwrap_or(MAX_PERCENT);
            alert.facts.usage.is_some_and(|used| used > threshold)
        }
        Facet::Race => alert.facts.race_open,
    }
}

impl Filter {
    pub fn parse(text: &str) -> Self {
        let mut filter = Self::default();
        for token in split_args(text) {
            let colon = token.find(':').filter(|at| *at > 0);
            let facet = colon.and_then(|at| {
                let key = token[..at].to_lowercase();
                FACETS.iter().find(|(_, name)| *name == key).map(|(facet, _)| (*facet, at))
            });
            let Some((facet, at)) = facet else {
                filter.words.push(token);
                continue;
            };
            let raw = &token[at + 1..];
            if raw.is_empty() {
                continue;
            }
            match facet_value(facet, raw) {
                None => filter.words.push(token),
                Some(value) => {
                    if !filter.terms.contains(&(facet, value.clone())) {
                        filter.terms.push((facet, value));
                    }
                }
            }
        }
        filter
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.terms.is_empty()
    }

    fn words_match(&self, alert: &Alert) -> bool {
        let text = format!("{} {} {}", alert.name, alert.session, alert.project).to_lowercase();
        self.words.iter().all(|word| text.contains(&word.to_lowercase()))
    }

    fn facet_matches(&self, facet: Facet, alert: &Alert) -> bool {
        let mut values = self.terms.iter().filter(|(other, _)| *other == facet).peekable();
        values.peek().is_none() || values.any(|(_, value)| term_matches(facet, value, alert))
    }

    pub fn matches(&self, alert: &Alert) -> bool {
        self.words_match(alert) && FACETS.iter().all(|(facet, _)| self.facet_matches(*facet, alert))
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;
    use crate::model::AgentKind;
    use crate::notify::{Cause, Facts};

    const VECTORS: &str = include_str!("../tests/focus-vectors.json");

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        id: String,
        alert: Shown,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Shown {
        name: String,
        kind: AgentKind,
        state: AgentState,
        session: String,
        project: String,
        facts: Facts,
    }

    #[derive(Deserialize)]
    struct Case {
        filter: String,
        matches: Vec<String>,
    }

    #[derive(Deserialize)]
    struct Vectors {
        agents: Vec<Entry>,
        cases: Vec<Case>,
    }

    fn alert_of(shown: &Shown) -> Alert {
        Alert {
            id: 1,
            name: shown.name.clone(),
            kind: shown.kind,
            state: shown.state,
            cause: Cause::Agent,
            session: shown.session.clone(),
            project: shown.project.clone(),
            cwd: "/work".into(),
            activity: String::new(),
            facts: shown.facts,
        }
    }

    #[test]
    fn the_rust_matcher_agrees_with_the_shared_vectors_the_ui_runs_too() {
        let vectors: Vectors = serde_json::from_str(VECTORS).unwrap();
        assert!(vectors.cases.len() >= 20);
        for case in &vectors.cases {
            let filter = Filter::parse(&case.filter);
            let found: Vec<&str> = vectors
                .agents
                .iter()
                .filter(|entry| filter.matches(&alert_of(&entry.alert)))
                .map(|entry| entry.id.as_str())
                .collect();
            assert_eq!(found, case.matches, "filter {:?}", case.filter);
        }
    }

    #[test]
    fn an_empty_filter_matches_everything_and_says_so() {
        assert!(Filter::parse("").is_empty());
        assert!(Filter::parse("   ").is_empty());
        assert!(Filter::parse("agent:").is_empty());
        assert!(!Filter::parse("fix").is_empty());
    }

    #[test]
    fn quotes_group_words_like_the_ui_does() {
        assert_eq!(
            split_args(r#"fix "login bug" project:"My App" 'a b'c"#),
            ["fix", "login bug", "project:My App", "a bc"]
        );
        assert_eq!(split_args(r#""""#), [""]);
        assert!(split_args("  ").is_empty());
    }

    #[test]
    fn unknown_facet_values_fall_back_to_words() {
        let filter = Filter::parse("is:nope usage:>101% usage:<3 tests:pass");
        assert!(filter.terms.is_empty());
        assert_eq!(filter.words.len(), 4);
    }
}
