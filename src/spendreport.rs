use std::collections::{HashMap, HashSet};
use std::io;

use serde::{Deserialize, Serialize};

use crate::model::{AgentId, AgentKind};
use crate::paths::Home;
use crate::prices::{Price, Prices};
use crate::spend::{self, Line};
use crate::tokens::Counts;
use crate::util::{civil_date_from_ms, days_from_civil};

pub const MAX_ROWS: usize = 50;
pub const MAX_DAY_MODELS: usize = 5;
pub const DEFAULT_DAYS: u32 = 30;
const MS_PER_DAY: i64 = 86_400_000;
const TURN_SLACK_MS: u64 = 1_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Use {
    pub tokens: Counts,
    pub cost: u64,
    pub unpriced: bool,
    pub runs: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Others {
    pub keys: u64,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Cut<T> {
    pub rows: Vec<T>,
    pub others: Option<Others>,
}

impl<T> Default for Cut<T> {
    fn default() -> Self {
        Self { rows: Vec::new(), others: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DayRow {
    pub day: String,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRow {
    pub model: String,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub project: String,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentRow {
    pub id: AgentId,
    pub name: String,
    pub kind: AgentKind,
    #[serde(default)]
    pub project: String,
    pub deleted: bool,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DayModel {
    pub model: String,
    pub cost: u64,
    pub unpriced: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DayOthers {
    pub keys: u64,
    pub cost: u64,
    pub unpriced: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DayModels {
    pub day: String,
    pub rows: Vec<DayModel>,
    pub others: Option<DayOthers>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BotRow {
    pub bot: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRow {
    pub device: String,
    #[serde(flatten)]
    pub total: Use,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SpendTotals {
    #[serde(flatten)]
    pub total: Use,
    pub lines: u64,
    pub skipped: u64,
    pub unpriced_models: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SpendReport {
    pub from: String,
    pub to: String,
    pub totals: SpendTotals,
    pub days: Vec<DayRow>,
    #[serde(default)]
    pub day_models: Vec<DayModels>,
    pub models: Cut<ModelRow>,
    pub projects: Cut<ProjectRow>,
    pub agents: Cut<AgentRow>,
    pub bots: Cut<BotRow>,
    pub devices: Cut<DeviceRow>,
}

#[derive(Default)]
struct Acc {
    tokens: Counts,
    cost: u64,
    unpriced: bool,
    agents: HashSet<AgentId>,
}

impl Acc {
    fn add(&mut self, line: &Line, cost: Option<u64>) {
        self.tokens.add(&line.counts);
        match cost {
            Some(cost) => self.cost = self.cost.saturating_add(cost),
            None => self.unpriced = true,
        }
        self.agents.insert(line.agent);
    }

    fn merge(&mut self, other: Acc) {
        self.tokens.add(&other.tokens);
        self.cost = self.cost.saturating_add(other.cost);
        self.unpriced |= other.unpriced;
        self.agents.extend(other.agents);
    }

    fn finish(&self) -> Use {
        Use { tokens: self.tokens, cost: self.cost, unpriced: self.unpriced, runs: self.agents.len() as u64 }
    }

    fn weight(&self) -> (u64, u64) {
        (self.cost, volume(&self.tokens))
    }
}

struct Latest {
    at: u64,
    name: String,
    kind: AgentKind,
    project: String,
}

#[derive(Default)]
struct Spot {
    cost: u64,
    volume: u64,
    unpriced: bool,
}

fn day_models_of(days: HashMap<String, HashMap<String, Spot>>) -> Vec<DayModels> {
    let mut listed: Vec<DayModels> = days
        .into_iter()
        .map(|(day, models)| {
            let mut sorted: Vec<(String, Spot)> = models.into_iter().collect();
            sorted.sort_by(|a, b| (b.1.cost, b.1.volume).cmp(&(a.1.cost, a.1.volume)).then_with(|| a.0.cmp(&b.0)));
            let rest = sorted.split_off(sorted.len().min(MAX_DAY_MODELS));
            let rows = sorted
                .into_iter()
                .map(|(model, spot)| DayModel { model, cost: spot.cost, unpriced: spot.unpriced })
                .collect();
            let others = (!rest.is_empty()).then(|| DayOthers {
                keys: rest.len() as u64,
                cost: rest.iter().fold(0, |sum, (_, spot)| sum.saturating_add(spot.cost)),
                unpriced: rest.iter().any(|(_, spot)| spot.unpriced),
            });
            DayModels { day, rows, others }
        })
        .collect();
    listed.sort_by(|a, b| a.day.cmp(&b.day));
    listed
}

fn latest_of(line: &Line) -> Latest {
    Latest { at: line.at, name: line.name.clone(), kind: line.kind, project: line.project.clone() }
}

fn volume(tokens: &Counts) -> u64 {
    tokens.input.saturating_add(tokens.output).saturating_add(tokens.cache_read).saturating_add(tokens.cache_write)
}

fn bucket<'a, K: std::hash::Hash + Eq + Clone>(map: &'a mut HashMap<K, Acc>, key: &K) -> &'a mut Acc {
    if !map.contains_key(key) {
        map.insert(key.clone(), Acc::default());
    }
    map.get_mut(key).expect("the bucket was just inserted")
}

fn bucket_named<'a>(map: &'a mut HashMap<String, Acc>, key: &str) -> &'a mut Acc {
    if !map.contains_key(key) {
        map.insert(key.to_string(), Acc::default());
    }
    map.get_mut(key).expect("the bucket was just inserted")
}

fn cut<K: Ord, T>(buckets: HashMap<K, Acc>, row: impl Fn(K, Use) -> T) -> Cut<T> {
    let mut sorted: Vec<(K, Acc)> = buckets.into_iter().collect();
    sorted.sort_by(|a, b| b.1.weight().cmp(&a.1.weight()).then_with(|| a.0.cmp(&b.0)));
    let rest = sorted.split_off(sorted.len().min(MAX_ROWS));
    let rows = sorted.into_iter().map(|(key, acc)| row(key, acc.finish())).collect();
    if rest.is_empty() {
        return Cut { rows, others: None };
    }
    let keys = rest.len() as u64;
    let mut all = Acc::default();
    for (_, acc) in rest {
        all.merge(acc);
    }
    Cut { rows, others: Some(Others { keys, total: all.finish() }) }
}

fn day_text(days: i64) -> String {
    let (year, month, day) = civil_date_from_ms(u64::try_from(days.saturating_mul(MS_PER_DAY)).unwrap_or(0));
    format!("{year:04}-{month:02}-{day:02}")
}

fn day_number(text: &str) -> io::Result<i64> {
    let (year, month, day) = spend::parse_day(text)?;
    Ok(days_from_civil(year, i64::from(month), i64::from(day)))
}

pub fn resolve(from: Option<&str>, to: Option<&str>, days: Option<u32>, today: &str) -> io::Result<(String, String)> {
    let to = to.unwrap_or(today);
    let from = match (from, days) {
        (Some(_), Some(_)) => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "give either a first day or a number of days"));
        }
        (Some(from), None) => from.to_string(),
        (None, days) => day_text(day_number(to)? - i64::from(days.unwrap_or(DEFAULT_DAYS)) + 1),
    };
    spend::period_days(&from, to)?;
    Ok((from, to.to_string()))
}

pub fn agent_cost(home: &Home, prices: &Prices, agent: AgentId, from_ms: u64, to_ms: u64) -> io::Result<(u64, bool)> {
    cost_since(home, prices, agent, from_ms, to_ms, 0)
}

pub fn turn_cost(home: &Home, prices: &Prices, agent: AgentId, from_ms: u64, to_ms: u64) -> io::Result<(u64, bool)> {
    cost_since(home, prices, agent, from_ms, to_ms, from_ms.saturating_sub(TURN_SLACK_MS))
}

fn cost_since(
    home: &Home,
    prices: &Prices,
    agent: AgentId,
    from_ms: u64,
    to_ms: u64,
    at_least: u64,
) -> io::Result<(u64, bool)> {
    let (from, to) = (spend::day_text(from_ms), spend::day_text(to_ms.max(from_ms)));
    let (mut cost, mut unpriced) = (0u64, false);
    spend::read(home, &from, &to, |line| {
        if line.agent != agent || line.at < at_least {
            return;
        }
        match prices.cost(&line.model, &line.counts) {
            Some(priced) => cost = cost.saturating_add(priced.total()),
            None => unpriced = true,
        }
    })?;
    Ok((cost, unpriced))
}

pub fn build(
    home: &Home,
    prices: &Prices,
    from: &str,
    to: &str,
    alive: &HashSet<AgentId>,
    bot_names: &HashMap<String, String>,
) -> io::Result<SpendReport> {
    let length = spend::period_days(from, to)?;
    let first = day_number(from)?;
    let mut all = Acc::default();
    let mut days: HashMap<String, Acc> = HashMap::new();
    let mut models: HashMap<String, Acc> = HashMap::new();
    let mut projects: HashMap<String, Acc> = HashMap::new();
    let mut agents: HashMap<AgentId, Acc> = HashMap::new();
    let mut latest: HashMap<AgentId, Latest> = HashMap::new();
    let mut day_models: HashMap<String, HashMap<String, Spot>> = HashMap::new();
    let mut bots: HashMap<String, Acc> = HashMap::new();
    let mut devices: HashMap<String, Acc> = HashMap::new();
    let mut unpriced: HashSet<String> = HashSet::new();
    let mut known: HashMap<String, Option<Price>> = HashMap::new();
    let scan = spend::read(home, from, to, |line| {
        if !known.contains_key(&line.model) {
            known.insert(line.model.clone(), prices.price_of(&line.model));
        }
        let cost = known[&line.model].map(|price| price.cost(&line.counts).total());
        if cost.is_none() && unpriced.len() < MAX_ROWS {
            unpriced.insert(line.model.clone());
        }
        all.add(line, cost);
        bucket_named(&mut days, &line.day).add(line, cost);
        bucket_named(&mut models, &line.model).add(line, cost);
        if !day_models.contains_key(&line.day) {
            day_models.insert(line.day.clone(), HashMap::new());
        }
        let by_model = day_models.get_mut(&line.day).expect("the day was just inserted");
        if !by_model.contains_key(&line.model) {
            by_model.insert(line.model.clone(), Spot::default());
        }
        let spot = by_model.get_mut(&line.model).expect("the model was just inserted");
        spot.volume = spot.volume.saturating_add(volume(&line.counts));
        match cost {
            Some(cost) => spot.cost = spot.cost.saturating_add(cost),
            None => spot.unpriced = true,
        }
        bucket_named(&mut projects, &line.project).add(line, cost);
        bucket(&mut agents, &line.agent).add(line, cost);
        if let Some(bot) = &line.bot {
            bucket_named(&mut bots, bot).add(line, cost);
        }
        bucket_named(&mut devices, &line.device).add(line, cost);
        match latest.get_mut(&line.agent) {
            Some(seen) if seen.at >= line.at => {}
            Some(seen) => *seen = latest_of(line),
            None => {
                latest.insert(line.agent, latest_of(line));
            }
        }
    })?;
    let mut unpriced_models: Vec<String> = unpriced.into_iter().collect();
    unpriced_models.sort();
    let rows = (0..length)
        .map(|offset| {
            let day = day_text(first + offset);
            let total = days.get(&day).map(Acc::finish).unwrap_or_default();
            DayRow { day, total }
        })
        .collect();
    Ok(SpendReport {
        from: from.to_string(),
        to: to.to_string(),
        totals: SpendTotals { total: all.finish(), lines: scan.lines, skipped: scan.skipped, unpriced_models },
        days: rows,
        day_models: day_models_of(day_models),
        models: cut(models, |model, total| ModelRow { model, total }),
        projects: cut(projects, |project, total| ProjectRow { project, total }),
        agents: cut(agents, |id, total| {
            let seen = latest.get(&id);
            AgentRow {
                id,
                name: seen.map(|seen| seen.name.clone()).unwrap_or_default(),
                kind: seen.map(|seen| seen.kind).unwrap_or(AgentKind::Terminal),
                project: seen.map(|seen| seen.project.clone()).unwrap_or_default(),
                deleted: !alive.contains(&id),
                total,
            }
        }),
        bots: cut(bots, |bot, total| BotRow {
            name: bot_names.get(&bot).cloned().unwrap_or_default(),
            deleted: !bot_names.contains_key(&bot),
            bot,
            total,
        }),
        devices: cut(devices, |device, total| DeviceRow { device, total }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::Spent;
    use std::fs;

    fn scratch(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-spendreport-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    fn who(agent: AgentId, project: &str, device: &str) -> spend::Who {
        spend::Who {
            agent,
            name: format!("agent-{agent}"),
            kind: AgentKind::Claude,
            bot: None,
            routine: None,
            project: project.into(),
            device: device.into(),
        }
    }

    fn at(day: &str) -> u64 {
        let (year, month, date) = spend::parse_day(day).unwrap();
        let days = days_from_civil(year, i64::from(month), i64::from(date));
        u64::try_from(days * MS_PER_DAY).unwrap() + 12 * 3_600_000
    }

    fn put(home: &Home, who: &spend::Who, day: &str, model: &str, key: &str, input: u64, output: u64) {
        let usage = Spent {
            at: at(day),
            model: model.into(),
            counts: Counts { input, output, cache_read: 10, cache_write: 5 },
            key: key.into(),
        };
        spend::record(home, who, &[usage]).unwrap();
    }

    fn sum<T>(cut: &Cut<T>, pick: impl Fn(&T) -> &Use) -> (Counts, u64) {
        let mut tokens = Counts::default();
        let mut cost = 0;
        for row in &cut.rows {
            tokens.add(&pick(row).tokens);
            cost += pick(row).cost;
        }
        if let Some(others) = &cut.others {
            tokens.add(&others.total.tokens);
            cost += others.total.cost;
        }
        (tokens, cost)
    }

    fn seeded(name: &str) -> Home {
        let home = scratch(name);
        put(&home, &who(1, "octo", "pc"), "2026-03-10", "claude-opus-4-7", "a", 1_000_000, 100_000);
        put(&home, &who(1, "octo", "pc"), "2026-03-12", "claude-sonnet-4-6", "b", 2_000_000, 50_000);
        put(&home, &who(2, "site", "mac"), "2026-03-12", "claude-opus-4-7", "c", 500_000, 20_000);
        put(&home, &who(3, "site", "mac"), "2026-03-13", "mystery-model", "d", 700, 300);
        home
    }

    #[test]
    fn every_cut_adds_up_to_the_total() {
        let home = seeded("sums");
        let alive: HashSet<AgentId> = [1, 2].into_iter().collect();
        let report = build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &alive, &HashMap::new()).unwrap();
        let total = &report.totals.total;
        assert_eq!(report.totals.lines, 4);
        assert!(total.cost > 0);
        let expected = (total.tokens, total.cost);
        assert_eq!(sum(&report.models, |row| &row.total), expected);
        assert_eq!(sum(&report.projects, |row| &row.total), expected);
        assert_eq!(sum(&report.agents, |row| &row.total), expected);
        assert_eq!(sum(&report.devices, |row| &row.total), expected);
        let mut by_day = (Counts::default(), 0);
        for row in &report.days {
            by_day.0.add(&row.total.tokens);
            by_day.1 += row.total.cost;
        }
        assert_eq!(by_day, expected);
        assert_eq!(total.runs, 3);
        assert!(report.bots.rows.is_empty() && report.bots.others.is_none());
    }

    #[test]
    fn the_bots_cut_names_each_bot_and_marks_the_deleted_ones() {
        let home = scratch("bots");
        let by = |agent, bot: &str| spend::Who { bot: Some(bot.into()), ..who(agent, "octo", "pc") };
        put(&home, &by(1, "3"), "2026-03-10", "claude-opus-4-7", "a", 1_000_000, 100_000);
        put(&home, &by(2, "3"), "2026-03-11", "claude-opus-4-7", "b", 1_000_000, 100_000);
        put(&home, &by(3, "9"), "2026-03-12", "claude-opus-4-7", "c", 500_000, 20_000);
        put(&home, &who(4, "octo", "pc"), "2026-03-12", "claude-opus-4-7", "d", 500_000, 20_000);
        let alive: HashSet<AgentId> = [1, 2, 3, 4].into_iter().collect();
        let names = HashMap::from([("3".to_string(), "Reviewer".to_string())]);
        let report = build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &alive, &names).unwrap();
        let rows: Vec<(&str, &str, bool, u64)> = report
            .bots
            .rows
            .iter()
            .map(|row| (row.bot.as_str(), row.name.as_str(), row.deleted, row.total.runs))
            .collect();
        assert_eq!(rows, [("3", "Reviewer", false, 2), ("9", "", true, 1)]);
        assert_eq!(report.totals.lines, 4, "agents of no bot stay in the totals only");
    }

    #[test]
    fn the_cost_of_one_agent_adds_its_lines_at_api_prices_and_flags_a_model_with_no_price() {
        let home = scratch("agent-cost");
        put(&home, &who(1, "octo", "pc"), "2026-03-10", "claude-opus-4-7", "a", 1_000_000, 100_000);
        put(&home, &who(1, "octo", "pc"), "2026-03-11", "claude-opus-4-7", "b", 1_000_000, 100_000);
        put(&home, &who(2, "octo", "pc"), "2026-03-10", "claude-opus-4-7", "c", 5_000_000, 100_000);
        let (from, to) = (at("2026-03-10"), at("2026-03-11"));
        let (cost, unpriced) = agent_cost(&home, &Prices::builtin(), 1, from, to).unwrap();
        let one = Prices::builtin()
            .cost("claude-opus-4-7", &Counts { input: 1_000_000, output: 100_000, cache_read: 10, cache_write: 5 })
            .unwrap()
            .total();
        assert_eq!((cost, unpriced), (one * 2, false));
        assert_eq!(agent_cost(&home, &Prices::builtin(), 1, from, from).unwrap().0, one, "only the days of the run");
        put(&home, &who(1, "octo", "pc"), "2026-03-11", "mystery-model", "d", 700, 300);
        assert_eq!(agent_cost(&home, &Prices::builtin(), 1, from, to).unwrap(), (one * 2, true));
        assert_eq!(agent_cost(&home, &Prices::builtin(), 9, from, to).unwrap(), (0, false));
    }

    #[test]
    fn an_unknown_model_is_listed_and_left_out_of_the_dollars() {
        let home = seeded("unpriced");
        let alive: HashSet<AgentId> = [1, 2, 3].into_iter().collect();
        let report = build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &alive, &HashMap::new()).unwrap();
        assert_eq!(report.totals.unpriced_models, vec!["mystery-model".to_string()]);
        let mystery = report.models.rows.iter().find(|row| row.model == "mystery-model").unwrap();
        assert!(mystery.total.unpriced);
        assert_eq!(mystery.total.cost, 0);
        assert_eq!(mystery.total.tokens.input, 700);
        assert!(report.totals.total.unpriced);
        let priced: u64 = report.models.rows.iter().filter(|row| !row.total.unpriced).map(|row| row.total.cost).sum();
        assert_eq!(report.totals.total.cost, priced);
    }

    #[test]
    fn an_agent_that_no_longer_exists_is_marked_deleted() {
        let home = seeded("deleted");
        let alive: HashSet<AgentId> = [1, 2].into_iter().collect();
        let report = build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &alive, &HashMap::new()).unwrap();
        let flags: Vec<(AgentId, bool)> = report.agents.rows.iter().map(|row| (row.id, row.deleted)).collect();
        assert!(flags.contains(&(1, false)) && flags.contains(&(2, false)) && flags.contains(&(3, true)));
        let gone = report.agents.rows.iter().find(|row| row.id == 3).unwrap();
        assert_eq!((gone.name.as_str(), gone.kind), ("agent-3", AgentKind::Claude));
    }

    #[test]
    fn every_day_of_the_period_is_listed_with_zeros_where_nothing_was_spent() {
        let home = seeded("zeros");
        let report =
            build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &HashSet::new(), &HashMap::new()).unwrap();
        let days: Vec<&str> = report.days.iter().map(|row| row.day.as_str()).collect();
        assert_eq!(
            days,
            ["2026-03-09", "2026-03-10", "2026-03-11", "2026-03-12", "2026-03-13", "2026-03-14", "2026-03-15"]
        );
        assert_eq!(report.days[0].total, Use::default());
        assert_eq!(report.days[2].total, Use::default());
        assert_eq!(report.days[3].total.runs, 2);
        assert_eq!(report.days[1].total.tokens.input, 1_000_000);
    }

    #[test]
    fn the_period_is_bounded_and_validated() {
        let home = scratch("bounds");
        let alive = HashSet::new();
        assert!(build(&home, &Prices::builtin(), "2025-01-01", "2026-03-15", &alive, &HashMap::new()).is_err());
        assert!(build(&home, &Prices::builtin(), "2026-03-15", "2026-03-14", &alive, &HashMap::new()).is_err());
        assert!(build(&home, &Prices::builtin(), "yesterday", "2026-03-14", &alive, &HashMap::new()).is_err());
        let longest = build(&home, &Prices::builtin(), "2025-02-09", "2026-03-15", &alive, &HashMap::new()).unwrap();
        assert_eq!(longest.days.len(), 400);
        assert!(build(&home, &Prices::builtin(), "2025-02-08", "2026-03-15", &alive, &HashMap::new()).is_err());
    }

    #[test]
    fn rows_past_the_limit_fold_into_an_others_row_with_the_right_sums() {
        let home = scratch("others");
        let extra = 7;
        for index in 0..(MAX_ROWS + extra) as u32 {
            let project = format!("project-{index:03}");
            put(
                &home,
                &who(index + 1, &project, "pc"),
                "2026-03-10",
                "claude-opus-4-7",
                &format!("k{index}"),
                1_000 + u64::from(index),
                1,
            );
        }
        let report =
            build(&home, &Prices::builtin(), "2026-03-10", "2026-03-10", &HashSet::new(), &HashMap::new()).unwrap();
        assert_eq!(report.projects.rows.len(), MAX_ROWS);
        let others = report.projects.others.clone().unwrap();
        assert_eq!(others.keys, extra as u64);
        assert_eq!(others.total.runs, extra as u64);
        assert_eq!(report.projects.rows[0].project, "project-056");
        let total = &report.totals.total;
        assert_eq!(sum(&report.projects, |row| &row.total), (total.tokens, total.cost));
        assert_eq!(sum(&report.agents, |row| &row.total), (total.tokens, total.cost));
        assert!(report.devices.others.is_none());
    }

    #[test]
    fn each_day_lists_its_five_costliest_models_and_folds_the_rest_and_each_agent_names_its_latest_project() {
        let home = scratch("day-models");
        let busy = who(1, "octo", "pc");
        for (index, cost) in [7u64, 6, 5, 4, 3, 2, 1].into_iter().enumerate() {
            put(
                &home,
                &busy,
                "2026-03-10",
                &format!("claude-opus-4-{index}"),
                &format!("k{index}"),
                cost * 1_000_000,
                0,
            );
        }
        put(&home, &busy, "2026-03-11", "", "u", 5, 0);
        put(&home, &who(1, "site", "pc"), "2026-03-12", "claude-opus-4-7", "later", 5, 0);
        let report =
            build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &HashSet::new(), &HashMap::new()).unwrap();
        assert_eq!(
            report.day_models.iter().map(|entry| entry.day.as_str()).collect::<Vec<_>>(),
            ["2026-03-10", "2026-03-11", "2026-03-12"]
        );
        let first = &report.day_models[0];
        assert_eq!(first.rows.len(), MAX_DAY_MODELS);
        let costs: Vec<u64> = first.rows.iter().map(|row| row.cost).collect();
        assert!(costs.windows(2).all(|pair| pair[0] >= pair[1]));
        let others = first.others.clone().unwrap();
        assert_eq!(others.keys, 2);
        let listed: u64 = costs.iter().sum::<u64>() + others.cost;
        assert_eq!(listed, report.days[1].total.cost);
        let unknown = &report.day_models[1];
        assert_eq!(
            (unknown.rows[0].model.as_str(), unknown.rows[0].unpriced, unknown.others.is_none()),
            ("", true, true)
        );
        assert_eq!(report.agents.rows[0].project, "site", "the most recent line wins");
        let text = serde_json::to_string(&report).unwrap();
        let old: serde_json::Value = {
            let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
            value.as_object_mut().unwrap().remove("dayModels");
            value["agents"]["rows"][0].as_object_mut().unwrap().remove("project");
            value
        };
        let back: SpendReport = serde_json::from_value(old).unwrap();
        assert!(back.day_models.is_empty() && back.agents.rows[0].project.is_empty(), "an old report still reads");
    }

    #[test]
    fn the_period_is_resolved_from_days_or_from_a_first_day() {
        let today = "2026-03-15";
        assert_eq!(resolve(None, None, Some(1), today).unwrap(), ("2026-03-15".into(), "2026-03-15".into()));
        assert_eq!(resolve(None, None, Some(7), today).unwrap(), ("2026-03-09".into(), "2026-03-15".into()));
        assert_eq!(resolve(None, None, None, today).unwrap().0, "2026-02-14");
        assert_eq!(resolve(Some("2026-03-01"), Some("2026-03-05"), None, today).unwrap().1, "2026-03-05");
        assert_eq!(resolve(Some("2026-03-01"), None, None, today).unwrap().1, today);
        assert!(resolve(None, None, Some(401), today).is_err());
        assert!(resolve(None, None, Some(0), today).is_err());
        assert!(resolve(Some("2026-03-01"), None, Some(3), today).is_err());
    }

    #[test]
    fn the_report_survives_a_round_trip_through_json() {
        let home = seeded("json");
        let report =
            build(&home, &Prices::builtin(), "2026-03-09", "2026-03-15", &HashSet::new(), &HashMap::new()).unwrap();
        let text = serde_json::to_string(&report).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["totals"]["cost"], report.totals.total.cost);
        assert!(value["totals"]["tokens"]["cacheRead"].is_u64());
        assert_eq!(serde_json::from_str::<SpendReport>(&text).unwrap(), report);
    }
}
