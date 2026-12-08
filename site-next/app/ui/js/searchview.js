import { $, h, svg } from './dom.js';
import { kindColor } from './format.js';
import { t } from './i18n.js';
import { ICON_SEARCH } from './icons.js';
import { AGENTS, HITS, SEARCH_DELAY_MS, TITLE, answerSearch, askSearch, cachedSearch, findResults, highlightParts, hitTarget, newBook, searchQuery, textQueries, visibleHits } from './search.js';
import { agents, currentFilter, inSession } from './state.js';
import { send } from './transport.js';

const book = newBook();
let timer = null;
let current = '';
let dismissed = '';
let openHit = () => {};
let findTimer = null;
let finding = '';
let cursor = 0;
let shown = [];

function ask(query, want) {
  const message = askSearch(book, query, want, Date.now());
  if (message) send(message);
}

export function watchTextSearches(filter) {
  for (const query of textQueries(filter)) ask(query, AGENTS);
}

function hide() {
  const panel = $('search-hits');
  panel.hidden = true;
  panel.replaceChildren();
}

function choose(hit) {
  dismissed = current;
  hide();
  openHit(hitTarget(hit));
}

function row(hit, query) {
  const parts = highlightParts(hit.snippet, query).map((part) => (part.mark ? h('mark', null, part.text) : part.text));
  return h(
    'button',
    { class: 'search-hit', type: 'button', dataset: { agent: String(hit.agent) }, onclick: () => choose(hit) },
    h('span', { class: 'search-hit-agent', style: `color:${kindColor(hit.kind)}` }, hit.agentName),
    h('span', { class: 'search-hit-source' }, hit.source === 'scrollback' ? t('Terminal') : t('Session')),
    h('span', { class: 'search-hit-text' }, parts),
  );
}

export function renderSearchHits() {
  const entry = current ? cachedSearch(book, current, HITS) : null;
  const hits = current && dismissed !== current ? visibleHits(entry, inSession()) : [];
  const panel = $('search-hits');
  const here = document.activeElement === $('filter-text') || panel.contains(document.activeElement);
  if (!hits.length || !here) return hide();
  panel.hidden = false;
  panel.replaceChildren(h('div', { class: 'search-hits-head caps' }, t('In sessions'), entry.truncated ? h('span', { class: 't-faint' }, t('first matches')) : null), ...hits.map((hit) => row(hit, current)));
}

function run() {
  current = searchQuery(currentFilter());
  if (current !== dismissed) dismissed = '';
  if (current) ask(current, HITS);
  renderSearchHits();
}

export function queueSearch() {
  clearTimeout(timer);
  const query = searchQuery(currentFilter());
  if (query !== current) {
    current = '';
    hide();
  }
  timer = setTimeout(run, SEARCH_DELAY_MS);
}

export function dismissSearch() {
  clearTimeout(timer);
  dismissed = current;
  hide();
}

const findOpen = () => !$('sessions-find').hidden;

function chooseFound(hit) {
  closeFind();
  openHit(hitTarget(hit));
}

function findRow(hit, selected) {
  const content = hit.source !== TITLE;
  return h(
    'button',
    { class: 'find-hit', type: 'button', role: 'option', 'aria-selected': String(selected), dataset: { agent: String(hit.agent), source: hit.source }, onclick: () => chooseFound(hit) },
    h('span', { class: 'find-hit-head' }, h('span', { class: 'find-hit-agent', style: `color:${kindColor(hit.kind)}` }, content ? hit.agentName : markedParts(hit.agentName, finding)), h('span', { class: 'find-hit-session' }, hit.session)),
    content ? h('span', { class: 'find-hit-text' }, markedParts(hit.snippet, finding)) : null,
  );
}

function markedParts(text, query) {
  return highlightParts(text, query).map((part) => (part.mark ? h('mark', null, part.text) : part.text));
}

export function renderFind() {
  if (!findOpen()) return;
  const query = searchQuery({ words: [finding] });
  const entry = query ? cachedSearch(book, query, HITS) : null;
  shown = finding ? findResults(agents(), finding, entry) : [];
  cursor = Math.min(cursor, Math.max(shown.length - 1, 0));
  const waiting = query && !entry && !shown.length;
  const note = !finding ? null : waiting ? t('Searching…') : !shown.length ? t('No agents or conversations match') : null;
  const signature = JSON.stringify([finding, cursor, shown.map((hit) => [hit.agent, hit.source, hit.snippet, hit.agentName, hit.session]), note]);
  const panel = $('sessions-find-hits');
  if (panel.dataset.signature === signature) return;
  panel.dataset.signature = signature;
  panel.replaceChildren(...shown.map((hit, at) => findRow(hit, at === cursor)), ...(note ? [h('div', { class: 'find-note' }, note)] : []));
  panel.children[cursor]?.scrollIntoView?.({ block: 'nearest' });
}

function runFind() {
  const query = searchQuery({ words: [finding] });
  if (query) ask(query, HITS);
  renderFind();
}

function typeFind() {
  finding = $('sessions-find-input').value.trim();
  cursor = 0;
  clearTimeout(findTimer);
  findTimer = setTimeout(runFind, SEARCH_DELAY_MS);
  renderFind();
}

function closeFind() {
  clearTimeout(findTimer);
  finding = '';
  cursor = 0;
  $('sessions-find-input').value = '';
  $('sessions-find').hidden = true;
  $('sessions-find-hits').replaceChildren();
  delete $('sessions-find-hits').dataset.signature;
  $('sessions-search').setAttribute('aria-expanded', 'false');
}

function toggleFind() {
  if (findOpen()) return closeFind();
  $('sessions-find').hidden = false;
  $('sessions-search').setAttribute('aria-expanded', 'true');
  $('sessions-find-input').focus();
}

function findKey(event) {
  if (event.key === 'Escape') {
    event.stopPropagation();
    closeFind();
    $('sessions-search').focus();
  } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    event.preventDefault();
    if (!shown.length) return;
    cursor = (cursor + (event.key === 'ArrowDown' ? 1 : shown.length - 1)) % shown.length;
    renderFind();
  } else if (event.key === 'Enter' && shown.length) {
    event.preventDefault();
    chooseFound(shown[cursor]);
  }
}

export function onSearchResults(message) {
  const entry = answerSearch(book, message, Date.now());
  if (!entry) return false;
  if (entry.want === HITS) {
    renderSearchHits();
    renderFind();
  }
  return entry.want === AGENTS;
}

export function initSearchView(open) {
  openHit = open;
  $('sessions-search').replaceChildren(svg(ICON_SEARCH));
  $('sessions-find-icon').replaceChildren(svg(ICON_SEARCH));
  $('sessions-search').addEventListener('click', toggleFind);
  $('sessions-find-input').addEventListener('input', typeFind);
  $('sessions-find-input').addEventListener('keydown', findKey);
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key === 'Escape' && findOpen() && !event.target.closest('#sessions-find')) {
        event.stopPropagation();
        closeFind();
      }
    },
    true,
  );
  document.addEventListener(
    'pointerdown',
    (event) => {
      if (!$('search-hits').hidden && !event.target.closest('#search-hits, .filter-search')) dismissSearch();
    },
    true,
  );
}
