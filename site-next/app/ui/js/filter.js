import { column, label, splitArgs } from './format.js';

export const FACETS = ['is', 'agent', 'project', 'device', 'has', 'tests', 'usage', 'race', 'text'];
export const STATE_WORDS = { waiting: 'needs', working: 'working', done: 'done', idle: 'idle' };
export const HAS_WORDS = ['worktree', 'diff'];
export const TESTS_WORDS = ['fail'];
export const RACE_WORDS = ['open'];
export const USAGE_DEFAULT = 80;
export const MENU_FACETS = FACETS.filter((key) => key !== 'is');

const STATE_ALIASES = { needs: 'waiting' };

export function emptyFilter() {
  return { words: [], is: [], agent: [], project: [], device: [], has: [], tests: [], usage: [], race: [], text: [] };
}

export function isFiltered(filter) {
  return filter.words.length > 0 || FACETS.some((key) => filter[key].length > 0);
}

export const moreCount = (filter) => MENU_FACETS.reduce((total, key) => total + filter[key].length, 0);

export const usageValue = (threshold) => `>${threshold}%`;

function usageThreshold(raw) {
  const found = /^>?(\d{1,3})%?$/.exec(raw);
  return found && Number(found[1]) <= 100 ? usageValue(Number(found[1])) : null;
}

function facetValue(key, raw) {
  const value = raw.toLowerCase();
  if (key === 'usage') return usageThreshold(value);
  if (key === 'tests') return TESTS_WORDS.includes(value) ? value : null;
  if (key === 'race') return RACE_WORDS.includes(value) ? value : null;
  if (key === 'is') return Object.hasOwn(STATE_WORDS, value) ? value : STATE_ALIASES[value] || null;
  if (key === 'has') return HAS_WORDS.includes(value) ? value : null;
  return key === 'agent' ? value : raw;
}

export function parseFilter(text) {
  const filter = emptyFilter();
  for (const token of splitArgs(String(text || ''))) {
    const colon = token.indexOf(':');
    const key = colon > 0 ? token.slice(0, colon).toLowerCase() : '';
    const raw = key ? token.slice(colon + 1) : '';
    if (!FACETS.includes(key)) {
      filter.words.push(token);
      continue;
    }
    if (!raw) continue;
    const value = facetValue(key, raw);
    if (value === null) filter.words.push(token);
    else if (!filter[key].includes(value)) filter[key].push(value);
  }
  return filter;
}

function token(key, value) {
  return /[\s"']/.test(value) ? `${key}:"${value.replaceAll('"', "'")}"` : `${key}:${value}`;
}

export function formatFilter(filter) {
  const facets = FACETS.flatMap((key) => filter[key].map((value) => token(key, value)));
  const words = filter.words.map((word) => (/[\s"']/.test(word) ? `"${word.replaceAll('"', "'")}"` : word));
  return [...facets, ...words].join(' ');
}

export function toggleFacet(filter, key, value) {
  const values = filter[key].includes(value) ? filter[key].filter((other) => other !== value) : [...filter[key], value];
  return { ...filter, [key]: values };
}

const same = (a, b) => a.toLowerCase() === b.toLowerCase();
const projectOf = (agent) => agent.project || '';
const textMatches = new Map();
const NO_CONTEXT = { racing: new Set(), usage: new Map(), texts: new Map() };

export function rememberTextMatches(query, ids, searched = null) {
  textMatches.set(query, { ids: new Set(ids), searched: searched === null ? null : new Set(searched) });
}

export function forgetTextMatches(query) {
  textMatches.delete(query);
}

export function filterContext(agents, usage = [], everyone = agents) {
  const racers = new Map();
  for (const agent of everyone) if (agent.race && agent.branch) racers.set(agent.race, (racers.get(agent.race) || 0) + 1);
  const peak = new Map();
  for (const entry of usage || []) {
    const used = (entry.windows || []).map((window) => window.used).filter(Number.isFinite);
    if (used.length) peak.set(entry.kind, Math.max(...used));
  }
  return { racing: new Set([...racers].filter(([, count]) => count > 1).map(([race]) => race)), usage: peak, texts: textMatches };
}

export function focusFacts(agent, context) {
  const used = context.usage.get(agent.kind);
  return { worktree: Boolean(agent.branch), diff: hasDiff(agent), testFailed: agent.test === 'failed', raceOpen: racesOpen(agent, context), usage: Number.isFinite(used) ? Math.ceil(used) : null };
}

const thresholdOf = (value) => Number(value.slice(1, -1));
const hasDiff = (agent) => Boolean(agent.changes && agent.changes.files > 0);
const racesOpen = (agent, context) => Boolean(agent.race && agent.branch) && context.racing.has(agent.race);
const overThreshold = (agent, context, threshold) => (context.usage.get(agent.kind) ?? -1) > threshold;

const MATCHERS = {
  is: (agent, value) => STATE_WORDS[value] === column(agent),
  agent: (agent, value) => agent.kind === value || label(agent.kind) === value,
  project: (agent, value) => same(projectOf(agent), value) || same(projectOf(agent).split('/').pop(), value),
  device: (agent, value) => typeof agent.device === 'string' && same(agent.device, value),
  has: (agent, value) => (value === 'worktree' && Boolean(agent.branch)) || (value === 'diff' && hasDiff(agent)),
  tests: (agent) => agent.test === 'failed',
  usage: (agent, value, context) => overThreshold(agent, context, thresholdOf(value)),
  race: (agent, value, context) => racesOpen(agent, context),
  text: (agent, value, context) => {
    const known = context.texts.get(value);
    return !known || known.ids.has(agent.id) || (known.searched !== null && !known.searched.has(agent.id));
  },
};

const stateWord = (agent) => Object.keys(STATE_WORDS).find((word) => STATE_WORDS[word] === column(agent));

const VALUES = {
  is: (agent) => [stateWord(agent)],
  agent: (agent) => [agent.kind],
  project: (agent) => (agent.project ? [agent.project] : []),
  device: (agent) => (typeof agent.device === 'string' && agent.device ? [agent.device] : []),
  has: (agent) => [...(agent.branch ? ['worktree'] : []), ...(hasDiff(agent) ? ['diff'] : [])],
  tests: (agent) => (agent.test === 'failed' ? ['fail'] : []),
  usage: (agent, context, filter) =>
    [usageValue(USAGE_DEFAULT), ...filter.usage].filter((value, at, all) => all.indexOf(value) === at && overThreshold(agent, context, thresholdOf(value))),
  race: (agent, context) => (racesOpen(agent, context) ? ['open'] : []),
  text: (agent, context, filter) => filter.text.filter((value) => MATCHERS.text(agent, value, context)),
};

function wordsMatch(agent, words) {
  if (!words.length) return true;
  const text = `${agent.name} ${agent.session} ${projectOf(agent)}`.toLowerCase();
  return words.every((word) => text.includes(word.toLowerCase()));
}

function facetMatch(agent, filter, key, context) {
  return filter[key].length === 0 || filter[key].some((value) => MATCHERS[key](agent, value, context));
}

export function matchesFilter(agent, filter, context = NO_CONTEXT) {
  return wordsMatch(agent, filter.words) && FACETS.every((key) => facetMatch(agent, filter, key, context));
}

export function filterAgents(agents, filter, usage = [], everyone = agents) {
  if (!isFiltered(filter)) return agents;
  const context = filterContext(agents, usage, everyone);
  return agents.filter((agent) => matchesFilter(agent, filter, context));
}

export function facetOptions(agents) {
  const filter = emptyFilter();
  const options = { agent: new Set(), project: new Set(), device: new Set() };
  for (const agent of agents) for (const key of Object.keys(options)) for (const value of VALUES[key](agent, NO_CONTEXT, filter)) options[key].add(value);
  return { agent: [...options.agent], project: [...options.project], device: [...options.device] };
}

export function facetCounts(agents, filter, usage = [], everyone = agents) {
  const counts = Object.fromEntries(FACETS.map((key) => [key, {}]));
  const context = filterContext(agents, usage, everyone);
  for (const agent of agents) {
    const failing = FACETS.filter((key) => !facetMatch(agent, filter, key, context));
    if (!wordsMatch(agent, filter.words)) failing.push('words');
    for (const key of FACETS) {
      if (failing.some((other) => other !== key)) continue;
      for (const value of VALUES[key](agent, context, filter)) counts[key][value] = (counts[key][value] || 0) + 1;
    }
  }
  return counts;
}

export function showsNoMatch(filter, total, shown) {
  return total > 0 && shown === 0 && isFiltered(filter);
}

export function migrateProjects(filters, projects) {
  const migrated = {};
  for (const [session, project] of Object.entries(projects)) {
    if (typeof project === 'string' && project) migrated[session] = formatFilter({ ...emptyFilter(), project: [project] });
  }
  return { ...migrated, ...filters };
}
