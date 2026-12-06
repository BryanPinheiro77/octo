import { deviceStorage as storage } from './device.js';
import { emptyFilter, filterAgents, formatFilter, migrateProjects, parseFilter } from './filter.js';
import { profileFor, profilesOf, takesEffort } from './profiles.js';
import { SAVE_WAIT_MS, canSaveView, savedViewOf, viewStatus, viewsOf } from './views.js';
import { DEFAULT_GRID_SIZE, DEFAULT_SORT, GRID_SIZES, OCTO_TAB, OVERVIEW_TAB, SORTS, arrangeTabs, chosenEffort, chosenModel, effortChoices, inOrder, sortAgents } from './format.js';

const SESSION_KEY = 'orkai.session';
const EXPANDED_KEY = 'orkai.expanded';
const ORDER_KEY = 'octo.agentOrder';
const WHO_KEY = 'orkai.who';
const WHERE_KEY = 'orkai.where';
const WORKTREE_KEY = 'orkai.worktree';
const BYPASS_KEY = 'orkai.bypass';
const REMOTE_KEY = 'orkai.remote';
const MODEL_KEY = 'octo.model';
const EFFORT_KEY = 'octo.effort';
const PROFILE_KEY = 'octo.profile';
const HELD_KEY = 'octo.profileHeld';
const TABS_KEY = 'orkai.tabs';
const PINNED_TABS_KEY = 'octo.pinnedTabs';
const OCTO_TAB_KEY = 'octo.octoTab';
const VIEW_KEY = 'orkai.view';
const GRID_KEY = 'orkai.grid';
const PROJECT_KEY = 'orkai.project';
const FILTER_KEY = 'octo.filter';
const SORT_KEY = 'octo.sort';
const USAGE_KEY = 'orkai.usage';

export const VIEWS = ['board', 'list', 'grid'];

const savedPins = storage.json(PINNED_TABS_KEY, null);
const savedModels = storage.json(MODEL_KEY, {});
const savedEfforts = storage.json(EFFORT_KEY, {});
const savedHeld = storage.json(HELD_KEY, {});
const savedOrder = storage.json(ORDER_KEY, {});
const savedTabs = storage.json(TABS_KEY, []);
const savedFilters = storage.json(FILTER_KEY, null);
const savedSorts = storage.json(SORT_KEY, {});
const savedProjects = storage.json(PROJECT_KEY, {});
const isRecord = (value) => Boolean(value) && typeof value === 'object' && !Array.isArray(value);
const filterTexts = isRecord(savedFilters) ? savedFilters : migrateProjects({}, isRecord(savedProjects) ? savedProjects : {});
const pinnedTabs = new Set(Array.isArray(savedPins) ? savedPins : [OVERVIEW_TAB]);
const openTabs = Array.isArray(savedPins) ? savedTabs : [OVERVIEW_TAB, ...savedTabs];
const octoTabOffered = storage.get(OCTO_TAB_KEY) !== null;
if (!octoTabOffered) pinnedTabs.add(OCTO_TAB);

export const state = {
  host: '',
  version: '',
  overview: null,
  usage: null,
  orchestrator: null,
  usageAt: 0,
  usageOpen: storage.get(USAGE_KEY) === 'open',
  skew: 0,
  frame: 0,
  session: storage.get(SESSION_KEY),
  pendingSession: null,
  expanded: new Set(storage.json(EXPANDED_KEY, [])),
  order: savedOrder && typeof savedOrder === 'object' && !Array.isArray(savedOrder) ? savedOrder : {},
  who: storage.get(WHO_KEY),
  where: storage.json(WHERE_KEY, {}),
  worktree: storage.json(WORKTREE_KEY, null),
  bypass: storage.get(BYPASS_KEY) === 'on',
  remote: storage.get(REMOTE_KEY) === 'on',
  model: savedModels && typeof savedModels === 'object' && !Array.isArray(savedModels) ? savedModels : {},
  effort: savedEfforts && typeof savedEfforts === 'object' && !Array.isArray(savedEfforts) ? savedEfforts : {},
  profile: Number(storage.get(PROFILE_KEY)) || null,
  held: savedHeld && typeof savedHeld === 'object' && !Array.isArray(savedHeld) ? savedHeld : {},
  models: {},
  attachments: [],
  history: [],
  recall: -1,
  folders: null,
  tabs: arrangeTabs(octoTabOffered ? openTabs : [OCTO_TAB, ...openTabs.filter((id) => id !== OCTO_TAB)], pinnedTabs),
  pinned: pinnedTabs,
  movingTab: null,
  active: null,
  view: VIEWS.includes(storage.get(VIEW_KEY)) ? storage.get(VIEW_KEY) : 'board',
  gridSize: GRID_SIZES.includes(storage.get(GRID_KEY)) ? storage.get(GRID_KEY) : DEFAULT_GRID_SIZE,
  filters: filterTexts,
  sorts: isRecord(savedSorts) ? savedSorts : {},
  appliedViews: {},
  savingViews: {},
  previews: new Map(),
  peekAt: 0,
  details: null,
  detailsAt: 0,
  home: null,
  selected: null,
  skills: null,
  updateReady: null,
  link: null,
  linkNote: null,
};

if (!octoTabOffered) {
  storage.set(OCTO_TAB_KEY, 'on');
  saveTabs();
}

export function findAgent(id) {
  return agents().find((agent) => agent.id === id) || null;
}

export function saveTabs() {
  storage.set(TABS_KEY, JSON.stringify(state.tabs));
  storage.set(PINNED_TABS_KEY, JSON.stringify([...state.pinned]));
}

export function pinTab(id, on) {
  if (on) state.pinned.add(id);
  else state.pinned.delete(id);
  state.tabs = arrangeTabs(state.tabs, state.pinned);
  saveTabs();
}

export const now = () => Date.now() - state.skew;

export function agents() {
  return state.overview ? state.overview.agents : [];
}

export function inSession(name = state.session) {
  return agents().filter((agent) => agent.session === name);
}

export function sessionAgents(name) {
  return inOrder(inSession(name), state.order[name]);
}

export function orderSession(name, ids) {
  state.order[name] = ids;
  storage.set(ORDER_KEY, JSON.stringify(state.order));
}

let parsed = { text: '', filter: emptyFilter() };

export function currentFilter() {
  const text = typeof state.filters[state.session] === 'string' ? state.filters[state.session] : '';
  if (parsed.text !== text) parsed = { text, filter: parseFilter(text) };
  return parsed.filter;
}

export function setFilter(filter) {
  const text = formatFilter(filter);
  if (text) state.filters[state.session] = text;
  else delete state.filters[state.session];
  storage.set(FILTER_KEY, JSON.stringify(state.filters));
}

export function currentSort() {
  const sort = state.sorts[state.session];
  return SORTS.includes(sort) ? sort : DEFAULT_SORT;
}

export function setSort(sort) {
  if (sort === DEFAULT_SORT) delete state.sorts[state.session];
  else state.sorts[state.session] = sort;
  storage.set(SORT_KEY, JSON.stringify(state.sorts));
}

export function currentViews() {
  return viewsOf(state.overview);
}

export function expectSavedView(name) {
  state.savingViews[state.session] = { name, at: Date.now(), before: currentViews().map((view) => view.id) };
}

function adoptSavedView() {
  const pending = state.savingViews[state.session];
  if (!pending) return;
  const made = savedViewOf(currentViews(), pending, Date.now());
  if (made) state.appliedViews[state.session] = made.id;
  if (made || Date.now() - pending.at > SAVE_WAIT_MS) delete state.savingViews[state.session];
}

export function currentView() {
  const [filter, sort] = [currentFilter(), currentSort()];
  adoptSavedView();
  if (!canSaveView(filter, sort)) delete state.appliedViews[state.session];
  return viewStatus(currentViews(), state.appliedViews[state.session] ?? null, filter, sort);
}

export function applyViewSetup(view) {
  state.appliedViews[state.session] = view.id;
  setFilter(parseFilter(view.filter));
  setSort(SORTS.includes(view.sort) ? view.sort : DEFAULT_SORT);
}

export function visible() {
  return sortAgents(filterAgents(inSession(), currentFilter(), state.usage || [], agents()), currentSort());
}

export function setView(view) {
  state.view = view;
  storage.set(VIEW_KEY, view);
}

export function setGridSize(size) {
  state.gridSize = size;
  storage.set(GRID_KEY, size);
}

export function selectSession(name) {
  state.session = name;
  storage.set(SESSION_KEY, name);
}

export function toggleExpanded(name) {
  if (state.expanded.has(name)) state.expanded.delete(name);
  else state.expanded.add(name);
  storage.set(EXPANDED_KEY, JSON.stringify([...state.expanded]));
}

export function toggleUsage() {
  state.usageOpen = !state.usageOpen;
  storage.set(USAGE_KEY, state.usageOpen ? 'open' : null);
}

export function installedKinds() {
  return state.overview ? state.overview.kinds : [];
}

export function currentWho() {
  const kinds = installedKinds();
  if (state.who && kinds.includes(state.who)) return state.who;
  return kinds.includes('claude') ? 'claude' : kinds[0] || 'terminal';
}

export function setWho(kind) {
  state.who = kind;
  storage.set(WHO_KEY, kind);
}

export function currentWhere() {
  const chosen = state.where[state.session];
  if (chosen) return chosen;
  const overview = state.overview;
  if (!overview) return '~';
  return overview.dirs[state.session] || overview.whereDir || '~';
}

export function setWhere(path) {
  state.where[state.session] = path;
  storage.set(WHERE_KEY, JSON.stringify(state.where));
}

export function worktreeOn() {
  if (state.worktree !== null) return state.worktree;
  return Boolean(state.overview && state.overview.worktree);
}

export function setWorktree(on) {
  state.worktree = on;
  storage.set(WORKTREE_KEY, JSON.stringify(on));
}

export function setBypass(on) {
  state.bypass = on;
  storage.set(BYPASS_KEY, on ? 'on' : null);
}

export function modelsOf(kind) {
  const known = state.models[kind];
  return known ? known.list : [];
}

export function currentModel() {
  const kind = currentWho();
  return chosenModel(modelsOf(kind), state.model[kind]);
}

export function setModel(kind, id) {
  if (id) state.model[kind] = id;
  else delete state.model[kind];
  storage.set(MODEL_KEY, JSON.stringify(state.model));
}

export function effortsOf(kind) {
  return effortChoices(modelsOf(kind), chosenModel(modelsOf(kind), state.model[kind]));
}

export function currentEffort() {
  const kind = currentWho();
  return chosenEffort(effortsOf(kind), state.effort[kind]);
}

export function setEffort(kind, id) {
  if (id) state.effort[kind] = id;
  else delete state.effort[kind];
  storage.set(EFFORT_KEY, JSON.stringify(state.effort));
}

export function currentProfile() {
  return profileFor(profilesOf(state.overview), state.profile, currentWho());
}

export function setProfile(id) {
  state.profile = id;
  storage.set(PROFILE_KEY, id === null ? null : String(id));
}

function holdDefaults(kind) {
  state.held[kind] = { model: state.model[kind] || null, effort: state.effort[kind] || null };
  storage.set(HELD_KEY, JSON.stringify(state.held));
}

function releaseDefaults() {
  for (const [kind, held] of Object.entries(state.held)) {
    setModel(kind, held.model);
    setEffort(kind, held.effort);
  }
  state.held = {};
  storage.set(HELD_KEY, null);
}

export function applyProfile(profile) {
  releaseDefaults();
  if (!profile) return setProfile(null);
  holdDefaults(profile.agent);
  setWho(profile.agent);
  setModel(profile.agent, profile.model || null);
  setEffort(profile.agent, takesEffort(profile.agent) ? profile.effort || null : null);
  return setProfile(profile.id);
}

export function setRemote(on) {
  state.remote = on;
  storage.set(REMOTE_KEY, on ? 'on' : null);
}
