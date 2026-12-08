use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::fsutil;
use crate::paths::Home;
use crate::tokens::Counts;

const MICROS_PER_USD: f64 = 1_000_000.0;
const TOKENS_PER_MILLION: u128 = 1_000_000;
const MAX_RATE_USD: f64 = 10_000.0;
const FINEST_MICROS: u64 = 100;
const CENT_MICROS: u64 = 10_000;
const MODELS_KEY: &str = "models";
const CLAUDE_PREFIX: &str = "claude-";
const BEDROCK_PROVIDER: &str = "anthropic.";
const LATEST_SUFFIX: &str = "-latest";
const DATE_COMPACT_LEN: usize = 8;
const DATE_DASHED_LEN: usize = 10;

#[derive(Clone, Copy, Debug)]
pub struct Rate {
    pub model: &'static str,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub provider: &'static str,
    pub url: &'static str,
    pub fetched: &'static str,
    pub rates: &'static [Rate],
}

const fn rate(model: &'static str, input: f64, output: f64, cache_read: f64, cache_write: f64) -> Rate {
    Rate { model, input, output, cache_read, cache_write }
}

const ANTHROPIC_RATES: &[Rate] = &[
    rate("claude-fable-5-2", 8.0, 40.0, 0.20, 10.0),
    rate("claude-opus-5-5", 4.0, 20.0, 0.20, 5.0),
    rate("claude-sonnet-5-5", 2.0, 10.0, 0.10, 2.50),
    rate("claude-haiku-5-5", 0.10, 0.50, 0.01, 0.125),
    rate("claude-mythos-5-2", 8.0, 40.0, 0.20, 10.0),
    rate("claude-fable-5-1", 10.0, 50.0, 0.25, 12.50),
    rate("claude-mythos-5-1", 10.0, 50.0, 0.25, 12.50),
    rate("claude-fable-5", 10.0, 50.0, 1.0, 12.50),
    rate("claude-mythos-5", 10.0, 50.0, 1.0, 12.50),
    rate("claude-opus-5", 5.0, 25.0, 0.50, 6.25),
    rate("claude-opus-4-8", 5.0, 25.0, 0.50, 6.25),
    rate("claude-opus-4-7", 5.0, 25.0, 0.50, 6.25),
    rate("claude-opus-4-6", 5.0, 25.0, 0.50, 6.25),
    rate("claude-opus-4-5", 5.0, 25.0, 0.50, 6.25),
    rate("claude-opus-4-1", 15.0, 75.0, 1.50, 18.75),
    rate("claude-opus-4", 15.0, 75.0, 1.50, 18.75),
    rate("claude-sonnet-5", 2.0, 10.0, 0.20, 2.50),
    rate("claude-sonnet-4-6", 3.0, 15.0, 0.30, 3.75),
    rate("claude-sonnet-4-5", 3.0, 15.0, 0.30, 3.75),
    rate("claude-sonnet-4", 3.0, 15.0, 0.30, 3.75),
    rate("claude-haiku-4-5", 1.0, 5.0, 0.10, 1.25),
];

const OPENAI_RATES: &[Rate] = &[
    rate("gpt-6.2-astra", 8.0, 40.0, 0.40, 10.0),
    rate("gpt-6.2-sol", 2.0, 10.0, 0.10, 2.50),
    rate("gpt-6-astra", 10.0, 50.0, 1.0, 12.50),
    rate("gpt-6.1-sol", 2.0, 10.0, 0.10, 2.50),
    rate("gpt-6.1-terra", 1.0, 5.0, 0.05, 1.25),
    rate("gpt-6-luna", 0.10, 0.50, 0.01, 0.125),
    rate("gpt-6-sol", 2.0, 10.0, 0.20, 2.50),
    rate("gpt-5.6-sol", 5.0, 30.0, 0.50, 6.25),
    rate("gpt-5.6-terra", 2.0, 12.0, 0.20, 2.50),
    rate("gpt-5.6-luna", 0.20, 1.20, 0.02, 0.25),
    rate("gpt-5.5", 5.0, 30.0, 0.50, 5.0),
    rate("gpt-5.4", 2.50, 15.0, 0.25, 2.50),
    rate("gpt-5.4-mini", 0.75, 4.50, 0.075, 0.75),
    rate("gpt-5.4-nano", 0.20, 1.25, 0.02, 0.20),
    rate("gpt-5.3-codex", 1.75, 14.0, 0.175, 1.75),
    rate("gpt-5.2", 1.75, 14.0, 0.175, 1.75),
    rate("gpt-5.1", 1.25, 10.0, 0.125, 1.25),
    rate("gpt-5", 1.25, 10.0, 0.125, 1.25),
    rate("gpt-5-mini", 0.25, 2.0, 0.025, 0.25),
    rate("gpt-5-nano", 0.05, 0.40, 0.005, 0.05),
];

const GOOGLE_RATES: &[Rate] = &[
    rate("gemini-4-carbon", 4.0, 20.0, 0.20, 4.0),
    rate("gemini-4-neon", 3.0, 15.0, 0.15, 3.0),
    rate("gemini-4-hydrogen", 1.50, 7.50, 0.075, 1.50),
    rate("gemini-3.1-pro-preview", 2.0, 12.0, 0.20, 2.0),
    rate("gemini-3.1-flash-lite", 0.25, 1.50, 0.025, 0.25),
    rate("gemini-3.5-flash-lite", 0.30, 2.50, 0.03, 0.30),
    rate("gemini-3-flash-preview", 0.50, 3.0, 0.05, 0.50),
    rate("gemini-2.5-flash-lite", 0.10, 0.40, 0.01, 0.10),
];

const XAI_RATES: &[Rate] = &[
    rate("grok-4.7", 2.0, 6.0, 0.50, 2.0),
    rate("grok-4.6", 2.0, 6.0, 0.50, 2.0),
    rate("grok-4.5", 2.0, 6.0, 0.30, 2.0),
    rate("grok-4.3", 1.25, 2.50, 0.20, 1.25),
    rate("grok-4.20-0309-reasoning", 1.25, 2.50, 0.20, 1.25),
    rate("grok-4.20-0309-non-reasoning", 1.25, 2.50, 0.20, 1.25),
    rate("grok-4.20-multi-agent-0309", 1.25, 2.50, 0.20, 1.25),
];

const MOONSHOT_RATES: &[Rate] = &[
    rate("kimi-k3.1-pro", 2.0, 10.0, 0.20, 2.0),
    rate("kimi-k3.1-pro-highspeed", 4.0, 20.0, 0.20, 4.0),
    rate("kimi-k3", 3.0, 15.0, 0.30, 3.0),
];

pub const SOURCES: &[Source] = &[
    Source {
        provider: "Anthropic",
        url: "https://platform.claude.com/docs/en/about-claude/pricing",
        fetched: "2026-12-08",
        rates: ANTHROPIC_RATES,
    },
    Source {
        provider: "OpenAI",
        url: "https://developers.openai.com/api/docs/pricing",
        fetched: "2026-12-08",
        rates: OPENAI_RATES,
    },
    Source {
        provider: "Google",
        url: "https://ai.google.dev/gemini-api/docs/pricing",
        fetched: "2026-12-08",
        rates: GOOGLE_RATES,
    },
    Source { provider: "xAI", url: "https://docs.x.ai/docs/models", fetched: "2026-12-08", rates: XAI_RATES },
    Source {
        provider: "Moonshot",
        url: "https://platform.moonshot.ai/docs/pricing/chat",
        fetched: "2026-12-08",
        rates: MOONSHOT_RATES,
    },
];

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Price {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Price {
    pub fn cost(&self, tokens: &Counts) -> Cost {
        price_tokens(self, tokens)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Cost {
    pub fn total(&self) -> u64 {
        self.input.saturating_add(self.output).saturating_add(self.cache_read).saturating_add(self.cache_write)
    }

    fn add(&mut self, other: &Cost) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
    }
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Spend {
    pub cost: Cost,
    pub unpriced: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prices {
    overrides: BTreeMap<String, Price>,
    ignored: usize,
}

impl Prices {
    pub fn builtin() -> Self {
        Self::default()
    }

    pub fn load(home: &Home) -> Self {
        match fsutil::read_json_opt::<Value>(&home.prices_file()) {
            Ok(Some(document)) => Self::from_document(&document),
            Ok(None) => Self::builtin(),
            Err(_) => Self { overrides: BTreeMap::new(), ignored: 1 },
        }
    }

    pub fn from_document(document: &Value) -> Self {
        let Some(models) = document.get(MODELS_KEY).and_then(Value::as_object) else {
            return Self { overrides: BTreeMap::new(), ignored: 1 };
        };
        let mut prices = Self::builtin();
        for (model, entry) in models {
            let key = normalize(model);
            match (key.is_empty(), parse_price(entry)) {
                (false, Some(price)) => {
                    prices.overrides.insert(key, price);
                }
                _ => prices.ignored += 1,
            }
        }
        prices
    }

    pub fn ignored(&self) -> usize {
        self.ignored
    }

    pub fn price_of(&self, model: &str) -> Option<Price> {
        let key = normalize(model);
        self.overrides.get(&key).copied().or_else(|| builtin_price(&key))
    }

    pub fn cost(&self, model: &str, tokens: &Counts) -> Option<Cost> {
        self.price_of(model).map(|price| price_tokens(&price, tokens))
    }

    pub fn spend<'a>(&self, uses: impl IntoIterator<Item = (&'a str, Counts)>) -> Spend {
        let mut spend = Spend::default();
        for (model, tokens) in uses {
            match self.cost(model, &tokens) {
                Some(cost) => spend.cost.add(&cost),
                None => spend.unpriced.push(model.to_string()),
            }
        }
        spend.unpriced.sort();
        spend.unpriced.dedup();
        spend
    }
}

pub fn price_of(model: &str) -> Option<Price> {
    builtin_price(&normalize(model))
}

pub fn cost(model: &str, tokens: &Counts) -> Option<Cost> {
    price_of(model).map(|price| price_tokens(&price, tokens))
}

fn grouped(whole: u64) -> String {
    let digits = whole.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub fn format_usd(micros: u64) -> String {
    if micros == 0 {
        return "$0.00".to_string();
    }
    if micros < FINEST_MICROS {
        return "<$0.0001".to_string();
    }
    if micros < CENT_MICROS {
        return format!("$0.{:04}", micros.saturating_add(FINEST_MICROS / 2) / FINEST_MICROS);
    }
    let cents = micros.saturating_add(CENT_MICROS / 2) / CENT_MICROS;
    format!("${}.{:02}", grouped(cents / 100), cents % 100)
}

pub fn normalize(model: &str) -> String {
    let lowered = model.trim().to_lowercase();
    let mut id = lowered.rsplit('/').next().unwrap_or_default();
    if let Some((_, rest)) = id.rsplit_once(BEDROCK_PROVIDER) {
        id = rest;
    }
    id = id.split(['[', '@', ':']).next().unwrap_or_default();
    id = strip_bedrock_version(id);
    id = id.strip_suffix(LATEST_SUFFIX).unwrap_or(id);
    id = strip_date(id);
    if id.starts_with(CLAUDE_PREFIX) {
        return id.replace('.', "-");
    }
    id.to_string()
}

fn strip_bedrock_version(id: &str) -> &str {
    match id.rsplit_once("-v") {
        Some((head, version)) if !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()) => head,
        _ => id,
    }
}

fn strip_date(id: &str) -> &str {
    let compact = id.len() > DATE_COMPACT_LEN && id.is_char_boundary(id.len() - DATE_COMPACT_LEN - 1);
    if compact {
        let (head, tail) = id.split_at(id.len() - DATE_COMPACT_LEN - 1);
        if tail.starts_with('-') && tail[1..].bytes().all(|byte| byte.is_ascii_digit()) {
            return head;
        }
    }
    let dashed = id.len() > DATE_DASHED_LEN && id.is_char_boundary(id.len() - DATE_DASHED_LEN - 1);
    if dashed {
        let (head, tail) = id.split_at(id.len() - DATE_DASHED_LEN - 1);
        let digits = tail.as_bytes();
        let shaped = digits[0] == b'-'
            && digits[5] == b'-'
            && digits[8] == b'-'
            && [1, 2, 3, 4, 6, 7, 9, 10].iter().all(|at| digits[*at].is_ascii_digit());
        if shaped {
            return head;
        }
    }
    id
}

fn builtin_price(key: &str) -> Option<Price> {
    SOURCES.iter().flat_map(|source| source.rates.iter()).find(|rate| rate.model == key).map(|rate| Price {
        input: micros(rate.input),
        output: micros(rate.output),
        cache_read: micros(rate.cache_read),
        cache_write: micros(rate.cache_write),
    })
}

fn micros(usd: f64) -> u64 {
    (usd * MICROS_PER_USD).round() as u64
}

fn parse_price(entry: &Value) -> Option<Price> {
    let field = |name: &str| {
        let usd = entry.get(name)?.as_f64()?;
        (usd.is_finite() && (0.0..=MAX_RATE_USD).contains(&usd)).then(|| micros(usd))
    };
    Some(Price {
        input: field("input")?,
        output: field("output")?,
        cache_read: field("cacheRead")?,
        cache_write: field("cacheWrite")?,
    })
}

fn price_tokens(price: &Price, tokens: &Counts) -> Cost {
    Cost {
        input: charge(tokens.input, price.input),
        output: charge(tokens.output, price.output),
        cache_read: charge(tokens.cache_read, price.cache_read),
        cache_write: charge(tokens.cache_write, price.cache_write),
    }
}

fn charge(tokens: u64, micros_per_million: u64) -> u64 {
    let scaled = u128::from(tokens) * u128::from(micros_per_million) + TOKENS_PER_MILLION / 2;
    u64::try_from(scaled / TOKENS_PER_MILLION).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;

    struct Fixture {
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("orkai-prices-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Fixture { dir }
    }

    fn counts(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Counts {
        Counts { input, output, cache_read, cache_write }
    }

    #[test]
    fn a_model_with_all_four_token_kinds_costs_the_exact_table_amount() {
        let tokens = counts(1_500_000, 200_000, 3_000_000, 400_000);

        let cost = cost("claude-opus-5-5", &tokens).unwrap();

        assert_eq!(cost.input, 6_000_000);
        assert_eq!(cost.output, 4_000_000);
        assert_eq!(cost.cache_read, 600_000);
        assert_eq!(cost.cache_write, 2_000_000);
        assert_eq!(cost.total(), 12_600_000);
        assert_eq!(format_usd(cost.total()), "$12.60");
    }

    #[test]
    fn the_table_holds_the_published_price_of_every_provider() {
        let sonnet = price_of("claude-sonnet-4-5").unwrap();
        assert_eq!(sonnet, Price { input: 3_000_000, output: 15_000_000, cache_read: 300_000, cache_write: 3_750_000 });
        let luna = price_of("gpt-6-luna").unwrap();
        assert_eq!(luna, Price { input: 100_000, output: 500_000, cache_read: 10_000, cache_write: 125_000 });
        assert_eq!(price_of("gemini-4-neon").unwrap().output, 15_000_000);
        assert_eq!(price_of("grok-4.7").unwrap().cache_read, 500_000);
        assert_eq!(price_of("kimi-k3").unwrap().input, 3_000_000);
        assert_eq!(SOURCES.len(), 5);
        assert!(SOURCES.iter().all(|source| source.url.starts_with("https://") && source.fetched == "2026-12-08"));
    }

    #[test]
    fn every_table_key_is_already_normalized_and_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for source in SOURCES {
            for rate in source.rates {
                assert_eq!(normalize(rate.model), rate.model, "{}", rate.model);
                assert!(seen.insert(rate.model), "duplicate {}", rate.model);
            }
        }
    }

    #[test]
    fn small_amounts_round_to_the_nearest_micro_dollar() {
        assert_eq!(charge(15, 100_000), 2);
        assert_eq!(charge(14, 100_000), 1);
        assert_eq!(charge(0, 100_000), 0);
        assert_eq!(charge(u64::MAX, u64::MAX), u64::MAX);
    }

    #[test]
    fn an_unknown_model_has_no_price_and_is_not_zero() {
        assert_eq!(price_of("totally-unknown-model"), None);
        assert_eq!(cost("totally-unknown-model", &counts(10, 10, 10, 10)), None);
        assert_eq!(price_of(""), None);
        assert_eq!(price_of("<synthetic>"), None);
    }

    #[test]
    fn the_sum_leaves_out_unpriced_models_and_names_them_once() {
        let uses = [
            ("claude-opus-5-5", counts(1_000_000, 0, 0, 0)),
            ("mystery-model", counts(5_000_000, 5_000_000, 0, 0)),
            ("gpt-6-luna", counts(0, 1_000_000, 0, 0)),
            ("mystery-model", counts(1, 1, 1, 1)),
            ("", counts(1, 1, 1, 1)),
        ];

        let spend = Prices::builtin().spend(uses);

        assert_eq!(spend.cost.input, 4_000_000);
        assert_eq!(spend.cost.output, 500_000);
        assert_eq!(spend.cost.total(), 4_500_000);
        assert_eq!(spend.unpriced, ["", "mystery-model"]);
    }

    #[test]
    fn ids_are_normalized_for_case_prefixes_dates_and_suffixes() {
        let want = price_of("claude-sonnet-4-5");
        assert!(want.is_some());
        for id in [
            "claude-sonnet-4-5-20250929",
            "CLAUDE-SONNET-4-5",
            "anthropic/claude-sonnet-4-5",
            "anthropic/claude-sonnet-4.5",
            "claude-sonnet-4-5[1m]",
            "claude-sonnet-4-5-20250929[1m]",
            "claude-sonnet-4-5@20250929",
            "anthropic.claude-sonnet-4-5-20250929-v1:0",
            "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
            "global.anthropic.claude-sonnet-4-5-v1:0",
            "  claude-sonnet-4-5-latest ",
            "publishers/anthropic/models/claude-sonnet-4-5",
        ] {
            assert_eq!(price_of(id), want, "{id}");
        }
        assert_eq!(price_of("claude-opus-4-20250514"), price_of("claude-opus-4"));
        assert_eq!(normalize("claude-opus-4-1-20250805"), "claude-opus-4-1");
        assert_ne!(normalize("claude-opus-4-20250514"), normalize("claude-opus-4-1"));
        assert_eq!(price_of("openai/GPT-5.4-mini-2026-03-17"), price_of("gpt-5.4-mini"));
        assert_eq!(price_of("gpt-5.4-mini-2026-03-17").unwrap().input, 750_000);
        assert_eq!(price_of("grok-4.7-latest"), price_of("grok-4.7"));
        assert_eq!(price_of("claude-fable-5-1[1m]"), price_of("claude-fable-5-1"));
    }

    #[test]
    fn a_different_model_is_never_matched_by_prefix() {
        assert_eq!(price_of("gpt-5.4-pro"), None);
        assert_eq!(price_of("claude-opus-4-9"), None);
        assert_eq!(price_of("gpt-5.4-mini-high"), None);
    }

    #[test]
    fn dollars_are_formatted_like_the_desktop_and_the_phone_do() {
        const VECTORS: &str = include_str!("../tests/money-vectors.json");
        let vectors: Vec<(u64, String)> = serde_json::from_str(VECTORS).unwrap();
        assert!(vectors.len() > 10);
        for (micros, shown) in vectors {
            assert_eq!(format_usd(micros), shown, "{micros}");
        }
        assert_eq!(format_usd(u64::MAX).chars().next(), Some('$'));
    }

    #[test]
    fn the_override_file_adds_a_model_overrides_a_price_and_ignores_bad_entries() {
        let document = json!({
            "models": {
                "my-local-model": { "input": 1.0, "output": 2.0, "cacheRead": 0.1, "cacheWrite": 1.25 },
                "Claude-Opus-5-5-20260101": { "input": 1.0, "output": 2.0, "cacheRead": 0.5, "cacheWrite": 3.0 },
                "negative": { "input": -1.0, "output": 2.0, "cacheRead": 0.1, "cacheWrite": 1.25 },
                "missing-field": { "input": 1.0, "output": 2.0, "cacheRead": 0.1 },
                "text-price": { "input": "1", "output": 2.0, "cacheRead": 0.1, "cacheWrite": 1.25 },
                "absurd": { "input": 1e12, "output": 2.0, "cacheRead": 0.1, "cacheWrite": 1.25 },
                "not-an-object": 7,
                "": { "input": 1.0, "output": 2.0, "cacheRead": 0.1, "cacheWrite": 1.25 }
            }
        });

        let prices = Prices::from_document(&document);

        assert_eq!(prices.ignored(), 6);
        let added = prices.price_of("my-local-model").unwrap();
        assert_eq!(added, Price { input: 1_000_000, output: 2_000_000, cache_read: 100_000, cache_write: 1_250_000 });
        let fixed = prices.price_of("claude-opus-5-5").unwrap();
        assert_eq!(fixed, Price { input: 1_000_000, output: 2_000_000, cache_read: 500_000, cache_write: 3_000_000 });
        assert_eq!(prices.cost("my-local-model", &counts(1_000_000, 0, 0, 0)).unwrap().total(), 1_000_000);
        assert_eq!(prices.price_of("negative"), None);
        assert_eq!(prices.price_of("missing-field"), None);
        assert_eq!(prices.price_of("claude-haiku-5-5"), price_of("claude-haiku-5-5"));
        assert_eq!(price_of("claude-opus-5-5").unwrap().input, 4_000_000, "the built-in table is untouched");
    }

    #[test]
    fn the_override_file_is_read_from_the_data_folder_and_never_crashes() {
        let fx = fixture("file");
        let home = Home::at(&fx.dir);
        assert_eq!(Prices::load(&home), Prices::builtin());

        std::fs::write(
            home.prices_file(),
            r#"{"models":{"my-local-model":{"input":1,"output":2,"cacheRead":0.1,"cacheWrite":1.25},"bad":{}}}"#,
        )
        .unwrap();
        let prices = Prices::load(&home);
        assert!(prices.price_of("my-local-model").is_some());
        assert_eq!(prices.ignored(), 1);

        std::fs::write(home.prices_file(), "{ not json").unwrap();
        let broken = Prices::load(&home);
        assert_eq!(broken.ignored(), 1);
        assert!(broken.price_of("claude-opus-5-5").is_some());

        std::fs::write(home.prices_file(), r#"{"models":[1,2]}"#).unwrap();
        assert_eq!(Prices::load(&home).ignored(), 1);
    }

    #[test]
    fn the_costs_are_serialized_for_the_screens_in_camel_case() {
        let cost = cost("claude-opus-5-5", &counts(1_000_000, 0, 1_000_000, 1_000_000)).unwrap();
        let value = serde_json::to_value(cost).unwrap();
        assert_eq!(value, json!({ "input": 4_000_000, "output": 0, "cacheRead": 200_000, "cacheWrite": 5_000_000 }));
    }
}
