import { $, h, svg } from './dom.js';
import { COLUMNS, SORTS, kindColor, label } from './format.js';
import { STATE_WORDS, USAGE_DEFAULT, emptyFilter, facetCounts, facetOptions, formatFilter, isFiltered, parseFilter, toggleFacet, usageValue } from './filter.js';
import { t } from './i18n.js';
import { ICON_SEARCH } from './icons.js';
import { currentFilter, currentSort, inSession, setFilter, setSort, state } from './state.js';

const TYPING_DELAY_MS = 150;

let change = () => {};
let typing = null;
let shownSession = null;
let noMatch = null;

const sortTitles = {
  manual: t('Manual'),
  waiting: t('Waiting for you longest'),
  activity: t('Last activity'),
  lines: t('Lines changed'),
  name: t('Name (A-Z)'),
};
const stateTitles = Object.fromEntries(COLUMNS.map((column) => [column.key, column.title]));

function apply(filter) {
  clearTimeout(typing);
  setFilter(filter);
  $('filter-text').value = formatFilter(filter);
  change();
}

function chip(key, value, text, count, filter, swatch) {
  const pressed = filter[key].includes(value);
  return h(
    'button',
    { class: 'filter-chip', type: 'button', 'aria-pressed': String(pressed), onclick: () => apply(toggleFacet(currentFilter(), key, value)) },
    swatch ? h('span', { class: 'swatch', style: `background:${swatch}` }) : null,
    h('span', null, text),
    h('span', { class: `filter-chip-count${key === 'is' && value === 'waiting' ? ' t-yellow' : ''}` }, String(count)),
  );
}

function octoChips(filter, found) {
  const shown = (key, value) => found(key, value) > 0 || filter[key].includes(value);
  const usages = [usageValue(USAGE_DEFAULT), ...filter.usage].filter((value, at, all) => all.indexOf(value) === at);
  return [
    ['has', 'diff', t('Changes')],
    ['tests', 'fail', t('Tests failing')],
    ...usages.map((value) => ['usage', value, t('Plan {threshold}', { threshold: `> ${value.slice(1)}` })]),
    ['race', 'open', t('Race open')],
  ]
    .filter(([key, value]) => shown(key, value))
    .map(([key, value, text]) => chip(key, value, text, found(key, value), filter));
}

function groups(list, filter) {
  const counts = facetCounts(list, filter, state.usage || []);
  const options = facetOptions(list);
  const colors = new Map(list.map((agent) => [agent.project, agent.color]));
  const found = (key, value) => counts[key][value] || 0;
  const withSelected = (key) => [...options[key], ...filter[key].filter((value) => !options[key].includes(value))];
  return [
    Object.keys(STATE_WORDS).map((word) => chip('is', word, stateTitles[STATE_WORDS[word]], found('is', word), filter)),
    withSelected('agent').map((kind) => chip('agent', kind, label(kind), found('agent', kind), filter, kindColor(kind))),
    withSelected('project').map((project) => chip('project', project, project, found('project', project), filter, colors.get(project))),
    withSelected('device').map((device) => chip('device', device, device, found('device', device), filter)),
    [chip('has', 'worktree', t('Worktree'), found('has', 'worktree'), filter), ...octoChips(filter, found)],
  ].filter((chips) => chips.length > 0);
}

export function renderFilterBar() {
  const list = inSession();
  const bar = $('filterbar');
  bar.hidden = list.length === 0;
  if (bar.hidden) return;
  const filter = currentFilter();
  const input = $('filter-text');
  if (shownSession !== state.session || document.activeElement !== input) {
    const text = formatFilter(filter);
    if (input.value !== text) input.value = text;
  }
  shownSession = state.session;
  $('filter-clear').hidden = !isFiltered(filter);
  $('sort-by').value = currentSort();
  const chips = $('filter-chips');
  const signature = JSON.stringify([formatFilter(filter), facetCounts(list, filter, state.usage || []), facetOptions(list)]);
  if (chips.dataset.signature === signature) return;
  chips.dataset.signature = signature;
  chips.replaceChildren(...groups(list, filter).map((members) => h('div', { class: 'filter-group', role: 'group' }, members)));
}

export function focusFilterBar() {
  const input = $('filter-text');
  if ($('filterbar').hidden) return false;
  input.focus();
  input.select();
  return true;
}

export function noMatches() {
  noMatch = noMatch || h(
    'div',
    { class: 'empty filter-empty' },
    h('span', { class: 'empty-title' }, t('No agents match these filters')),
    h('button', { class: 'button', type: 'button', onclick: () => apply(emptyFilter()) }, t('Clear')),
  );
  return noMatch;
}

export function initFilterBar(onChange) {
  change = onChange;
  const input = $('filter-text');
  $('filter-icon').replaceChildren(svg(ICON_SEARCH));
  input.addEventListener('input', () => {
    clearTimeout(typing);
    typing = setTimeout(() => {
      setFilter(parseFilter(input.value));
      change();
    }, TYPING_DELAY_MS);
  });
  input.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    event.stopPropagation();
    if (input.value) apply(emptyFilter());
    else input.blur();
  });
  $('filter-clear').addEventListener('click', () => apply(emptyFilter()));
  const sort = $('sort-by');
  sort.replaceChildren(...SORTS.map((value) => h('option', { value }, sortTitles[value])));
  sort.addEventListener('change', () => {
    setSort(sort.value);
    change();
  });
}
