import { forgetTextMatches, rememberTextMatches } from './filter.js';

export const MIN_SEARCH_CHARS = 3;
export const SEARCH_DELAY_MS = 300;
export const SEARCH_TTL_MS = 30_000;
export const MAX_CACHED_SEARCHES = 24;
export const MAX_SHOWN_HITS = 30;
export const HITS = 'hits';
export const AGENTS = 'agents';
export const TITLE = 'title';

const PLAIN_LETTERS = new Map(
  [['àáâãäåāăą', 'a'], ['çćĉċč', 'c'], ['ďđ', 'd'], ['èéêëēĕėęě', 'e'], ['ĝğġģ', 'g'], ['ĥħ', 'h'], ['ìíîïĩīĭįı', 'i'], ['ĵ', 'j'], ['ķ', 'k'], ['ĺļľł', 'l'], ['ñńņň', 'n'], ['òóôõöøōŏő', 'o'], ['ŕŗř', 'r'], ['śŝşš', 's'], ['ţťŧ', 't'], ['ùúûüũūŭůűų', 'u'], ['ŵ', 'w'], ['ýÿŷ', 'y'], ['źżž', 'z']].flatMap(([letters, plain]) => [...letters].map((letter) => [letter, plain])),
);

export function foldChar(char) {
  const lower = [...char.toLowerCase()][0] || char;
  return PLAIN_LETTERS.get(lower) || lower;
}

export const foldText = (text) => [...String(text)].map(foldChar).join('');

export const searchMessage = (id, query, want) => ({ type: 'search', id, query, want });

export function searchQuery(filter) {
  const query = filter.words.join(' ').trim();
  return query.length >= MIN_SEARCH_CHARS ? query : '';
}

export function textQueries(filter) {
  return filter.text.filter((query) => query.trim().length >= MIN_SEARCH_CHARS);
}

export function newBook() {
  return { next: 1, latest: { [HITS]: 0, [AGENTS]: 0 }, asked: new Map(), cache: new Map() };
}

const keyOf = (want, query) => `${want}\n${query}`;

export function cachedSearch(book, query, want) {
  return book.cache.get(keyOf(want, query)) || null;
}

export function isFresh(entry, now) {
  return Boolean(entry) && now - entry.at < SEARCH_TTL_MS;
}

export function askSearch(book, query, want, now) {
  const key = keyOf(want, query);
  const pending = book.asked.get(key);
  if (isFresh(book.cache.get(key), now) || (pending && now - pending.at < SEARCH_TTL_MS)) return null;
  const id = book.next;
  book.next += 1;
  book.latest[want] = id;
  book.asked.set(key, { id, want, query, at: now });
  return searchMessage(id, query, want);
}

export function answerSearch(book, message, now) {
  const found = [...book.asked].find(([, asked]) => asked.id === message.id);
  if (!found) return null;
  const [key, { want, query }] = found;
  book.asked.delete(key);
  if (want === HITS && book.latest[HITS] !== message.id) return null;
  const hits = Array.isArray(message.hits) ? message.hits : [];
  const truncated = Boolean(message.truncated);
  const searched = Array.isArray(message.searched) ? new Set(message.searched) : truncated ? new Set() : null;
  const entry = { query, want, at: now, hits, truncated, searched, agents: new Set(hits.map((hit) => hit.agent)) };
  book.cache.delete(key);
  book.cache.set(key, entry);
  while (book.cache.size > MAX_CACHED_SEARCHES) {
    const oldest = book.cache.keys().next().value;
    book.cache.delete(oldest);
    if (oldest.startsWith(`${AGENTS}\n`)) forgetTextMatches(oldest.slice(AGENTS.length + 1));
  }
  if (want === AGENTS) rememberTextMatches(query, entry.agents, entry.searched);
  return entry;
}

export function visibleHits(entry, agents) {
  if (!entry) return [];
  const known = new Map(agents.map((agent) => [agent.id, agent]));
  return entry.hits.filter((hit) => known.has(hit.agent)).slice(0, MAX_SHOWN_HITS).map((hit) => ({ ...hit, agentName: known.get(hit.agent).name, kind: known.get(hit.agent).kind, session: known.get(hit.agent).session }));
}

export function titleMatches(agents, query) {
  const words = foldText(query).split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  return agents.filter((agent) => {
    const name = foldText(agent.name);
    return words.every((word) => name.includes(word));
  });
}

export function findResults(agents, query, entry) {
  const titles = titleMatches(agents, query).map((agent) => ({ agent: agent.id, agentName: agent.name, kind: agent.kind, session: agent.session, source: TITLE, snippet: agent.name }));
  return [...titles, ...visibleHits(entry, agents)].slice(0, MAX_SHOWN_HITS);
}

export function highlightParts(snippet, query) {
  const text = String(snippet);
  const words = [...new Set(foldText(query).split(/\s+/).filter(Boolean))].sort((a, b) => b.length - a.length);
  if (!words.length) return [{ text, mark: false }];
  const lower = [...text].map(foldChar);
  const chars = [...text];
  const marked = new Array(chars.length).fill(false);
  for (const word of words) {
    const letters = [...word];
    for (let at = 0; at + letters.length <= chars.length; at += 1) {
      if (letters.every((letter, offset) => lower[at + offset] === letter)) {
        for (let offset = 0; offset < letters.length; offset += 1) marked[at + offset] = true;
        at += letters.length - 1;
      }
    }
  }
  const parts = [];
  chars.forEach((char, at) => {
    const last = parts[parts.length - 1];
    if (last && last.mark === marked[at]) last.text += char;
    else parts.push({ text: char, mark: marked[at] });
  });
  return parts;
}

export function lineTop(line, rows) {
  return Math.max(0, Math.floor(line) - Math.floor(rows / 2));
}

export const hitTarget = (hit) => ({ agent: hit.agent, line: hit.source === 'scrollback' && Number.isInteger(hit.line) ? hit.line : null });
