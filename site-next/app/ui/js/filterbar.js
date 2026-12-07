import { $, h, svg } from './dom.js';
import { closeMenu, menuShown, openMenu } from './dialogs.js';
import { focusNote } from './focus.js';
import { canFocus, currentScope, toggleFocus } from './focusmenu.js';
import { COLUMNS, SORTS, kindColor, label } from './format.js';
import { STATE_WORDS, USAGE_DEFAULT, emptyFilter, facetCounts, facetOptions, formatFilter, isFiltered, moreCount, parseFilter, toggleFacet, usageValue } from './filter.js';
import { t } from './i18n.js';
import { ICON_BOOKMARK, ICON_CHEVRON_DOWN, ICON_CLOSE, ICON_EYE, ICON_OPTIONS, ICON_REFRESH, ICON_SEARCH, ICON_SORT } from './icons.js';
import { dismissSearch, queueSearch, watchTextSearches } from './searchview.js';
import { agents, applyViewSetup, currentFilter, currentSort, currentView, currentViews, inSession, now, setFilter, setSort, state } from './state.js';
import { canEditViews, saveView, updateView } from './viewmenu.js';
import { MAX_VIEWS, canSaveView } from './views.js';

const TYPING_DELAY_MS = 150;

let change = () => {};
let typing = null;
let shownSession = null;
const noMatch = new Map();

const sortTitles = {
  manual: t('Manual'),
  waiting: t('Waiting for you longest'),
  activity: t('Last activity'),
  lines: t('Lines changed'),
  name: t('Name (A-Z)'),
  usage: t('Most tokens used'),
};
const stateTitles = Object.fromEntries(COLUMNS.map((column) => [column.key, column.title]));

function apply(filter) {
  clearTimeout(typing);
  setFilter(filter);
  $('filter-text').value = formatFilter(filter);
  change();
  queueSearch();
}

export function chooseView(view) {
  clearTimeout(typing);
  applyViewSetup(view);
  $('filter-text').value = formatFilter(currentFilter());
  change();
  queueSearch();
}

function renderViewButtons(filter) {
  const editable = canEditViews();
  const { view, modified } = currentView();
  const save = $('view-save');
  save.hidden = !editable;
  save.disabled = !canSaveView(filter, currentSort()) || Boolean(view && !modified) || currentViews().length >= MAX_VIEWS;
  const update = $('view-update');
  update.hidden = !editable || !view || !modified;
  if (view) update.title = t('Update the view {name} with this filter and sort', { name: view.name });
}

function renderFocus(filter) {
  const button = $('focus-toggle');
  button.hidden = !canFocus();
  const scope = currentScope();
  button.setAttribute('aria-pressed', String(Boolean(scope)));
  button.classList.toggle('active', Boolean(scope));
  const searching = filter.text.length > 0;
  button.disabled = !scope && (!isFiltered(filter) || searching);
  if (scope) button.title = focusNote(scope, agents(), now());
  else if (searching) button.title = t('A text search cannot be focused on');
  else button.title = isFiltered(filter) ? t('Focus on this filter: only its agents alert you, questions always do') : t('Set a filter to focus on it');
}

function chip(entry, filter) {
  const { key, value, text, count, swatch } = entry;
  return h(
    'button',
    { class: 'filter-chip', type: 'button', 'aria-pressed': String(filter[key].includes(value)), onclick: () => apply(toggleFacet(currentFilter(), key, value)) },
    swatch ? h('span', { class: 'swatch', style: `background:${swatch}` }) : null,
    h('span', null, text),
    h('span', { class: `filter-chip-count${key === 'is' && value === 'waiting' ? ' t-yellow' : ''}` }, String(count)),
  );
}

function entries(list, filter, counts, options) {
  const colors = new Map(list.map((agent) => [agent.project, agent.color]));
  const found = (key, value) => counts[key][value] || 0;
  const withSelected = (key) => [...options[key], ...filter[key].filter((value) => !options[key].includes(value))];
  const usages = [usageValue(USAGE_DEFAULT), ...filter.usage].filter((value, at, all) => all.indexOf(value) === at);
  const entry = (key, value, text, swatch) => ({ key, value, text, swatch, count: found(key, value) });
  return [
    ...withSelected('agent').map((kind) => entry('agent', kind, label(kind), kindColor(kind))),
    ...withSelected('project').map((project) => entry('project', project, project, colors.get(project))),
    ...withSelected('device').map((device) => entry('device', device, device)),
    entry('has', 'worktree', t('Worktree')),
    entry('has', 'diff', t('Changes')),
    entry('tests', 'fail', t('Tests failing')),
    ...usages.map((value) => entry('usage', value, t('Plan {threshold}', { threshold: `> ${value.slice(1)}` }))),
    entry('race', 'open', t('Race open')),
    ...filter.text.map((query) => entry('text', query, t('Text “{query}”', { query }))),
  ].filter(({ key, value, count }) => count > 0 || filter[key].includes(value));
}

function stateEntries(counts) {
  return Object.keys(STATE_WORDS).map((word) => ({ key: 'is', value: word, text: stateTitles[STATE_WORDS[word]], count: counts.is[word] || 0 }));
}

function menuItem(entry, filter, reopen) {
  const active = filter[entry.key].includes(entry.value);
  return h(
    'button',
    {
      class: `menu-item${active ? ' active' : ''}`,
      type: 'button',
      role: 'menuitemcheckbox',
      'aria-checked': String(active),
      onclick: (event) => {
        event.stopPropagation();
        apply(toggleFacet(currentFilter(), entry.key, entry.value));
        reopen();
      },
    },
    entry.swatch ? h('span', { class: 'swatch', style: `background:${entry.swatch}` }) : null,
    h('span', null, entry.text),
    h('span', { class: 'check' }, active ? '✓' : String(entry.count)),
  );
}

function openFilters() {
  const list = inSession();
  const filter = currentFilter();
  const items = [];
  for (const entry of entries(list, filter, facetCounts(list, filter, state.usage || [], agents()), facetOptions(list))) {
    if (items.length && items[items.length - 1].dataset.key !== entry.key) items.push(h('div', { class: 'menu-sep', role: 'separator' }));
    const item = menuItem(entry, filter, openFilters);
    item.dataset.key = entry.key;
    items.push(item);
  }
  openMenu($('filter-more'), items, false);
}

function sortItem(value) {
  const active = value === currentSort();
  return h(
    'button',
    {
      class: `menu-item${active ? ' active' : ''}`,
      type: 'button',
      role: 'menuitemradio',
      'aria-checked': String(active),
      onclick: (event) => {
        event.stopPropagation();
        closeMenu();
        if (!active) {
          setSort(value);
          change();
        }
      },
    },
    h('span', null, sortTitles[value]),
    h('span', { class: 'check' }, active ? '✓' : ''),
  );
}

function openSort() {
  openMenu($('sort-by'), SORTS.map(sortItem), false);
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
  renderViewButtons(filter);
  renderFocus(filter);
  watchTextSearches(filter);
  const applied = moreCount(filter);
  const more = $('filter-more');
  more.classList.toggle('active', applied > 0);
  $('filter-more-count').textContent = applied ? String(applied) : '';
  const counts = facetCounts(list, filter, state.usage || [], agents());
  const options = facetOptions(list);
  const chips = $('filter-chips');
  const signature = JSON.stringify([formatFilter(filter), counts, options]);
  if (chips.dataset.signature === signature) return;
  chips.dataset.signature = signature;
  const all = entries(list, filter, counts, options);
  const picked = all.filter(({ key, value }) => filter[key].includes(value));
  more.hidden = all.length === 0;
  chips.replaceChildren(...[stateEntries(counts), picked].filter((group) => group.length).map((group) => h('div', { class: 'filter-group', role: 'group' }, group.map((entry) => chip(entry, filter)))));
  markOverflow();
}

function markOverflow() {
  const chips = $('filter-chips');
  const room = chips.scrollWidth - chips.clientWidth;
  chips.classList.toggle('fade-end', room > 1 && chips.scrollLeft < room - 1);
  chips.classList.toggle('fade-start', chips.scrollLeft > 1);
}

export function focusFilterBar() {
  const input = $('filter-text');
  if ($('filterbar').hidden) return false;
  input.focus();
  input.select();
  return true;
}

export function noMatches(view) {
  if (!noMatch.has(view)) {
    noMatch.set(
      view,
      h(
        'div',
        { class: 'empty filter-empty' },
        h('span', { class: 'empty-title' }, t('No agents match these filters')),
        h('button', { class: 'button', type: 'button', onclick: () => apply(emptyFilter()) }, t('Clear')),
      ),
    );
  }
  return noMatch.get(view);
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
      queueSearch();
    }, TYPING_DELAY_MS);
  });
  input.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    event.stopPropagation();
    if (!$('search-hits').hidden) dismissSearch();
    else if (input.value) apply(emptyFilter());
    else input.blur();
  });
  const more = $('filter-more');
  more.title = t('Filters');
  more.setAttribute('aria-label', t('Filters'));
  more.replaceChildren(h('span', { class: 'filter-more-icon' }, svg(ICON_OPTIONS)), h('span', { class: 'filter-more-text' }, t('Filters')), h('span', { id: 'filter-more-count', class: 'filter-chip-count' }), svg(ICON_CHEVRON_DOWN));
  more.addEventListener('click', (event) => {
    event.stopPropagation();
    if (menuShown()) closeMenu();
    else openFilters();
  });
  const focus = $('focus-toggle');
  focus.setAttribute('aria-label', t('Focus'));
  focus.replaceChildren(svg(ICON_EYE), h('span', { class: 'focus-toggle-text' }, t('Focus')));
  focus.addEventListener('click', (event) => {
    event.stopPropagation();
    if (menuShown()) closeMenu();
    else toggleFocus(focus);
  });
  const save = $('view-save');
  save.title = t('Save this filter and sort as a view');
  save.setAttribute('aria-label', t('Save view'));
  save.replaceChildren(svg(ICON_BOOKMARK), h('span', { class: 'view-save-text' }, t('Save view')));
  save.addEventListener('click', saveView);
  const update = $('view-update');
  update.setAttribute('aria-label', t('Update view'));
  update.replaceChildren(svg(ICON_REFRESH), h('span', { class: 'view-save-text' }, t('Update view')));
  update.addEventListener('click', () => {
    const { view } = currentView();
    if (view) updateView(view);
  });
  const clear = $('filter-clear');
  clear.replaceChildren(svg(ICON_CLOSE), h('span', { class: 'filter-clear-text' }, t('Clear filters')));
  clear.addEventListener('click', () => apply(emptyFilter()));
  $('filter-chips').addEventListener('scroll', markOverflow, { passive: true });
  new ResizeObserver(markOverflow).observe($('filter-chips'));
  const sort = $('sort-by');
  sort.title = t('Sort');
  sort.setAttribute('aria-label', t('Sort'));
  sort.replaceChildren(h('span', { class: 'filter-sort-icon' }, svg(ICON_SORT)), h('span', { class: 'filter-sort-text' }, t('Sort')), svg(ICON_CHEVRON_DOWN));
  sort.addEventListener('click', (event) => {
    event.stopPropagation();
    if (menuShown()) closeMenu();
    else openSort();
  });
}
