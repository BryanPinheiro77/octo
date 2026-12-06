import { $, h } from './dom.js';
import { kindColor } from './format.js';
import { t } from './i18n.js';
import { AGENTS, HITS, SEARCH_DELAY_MS, answerSearch, askSearch, cachedSearch, highlightParts, hitTarget, newBook, searchQuery, textQueries, visibleHits } from './search.js';
import { currentFilter, inSession } from './state.js';
import { send } from './transport.js';

const book = newBook();
let timer = null;
let current = '';
let dismissed = '';
let openHit = () => {};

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

export function onSearchResults(message) {
  const entry = answerSearch(book, message, Date.now());
  if (!entry) return false;
  if (entry.want === HITS) renderSearchHits();
  return entry.want === AGENTS;
}

export function initSearchView(open) {
  openHit = open;
  document.addEventListener(
    'pointerdown',
    (event) => {
      if (!$('search-hits').hidden && !event.target.closest('#search-hits, .filter-search')) dismissSearch();
    },
    true,
  );
}
