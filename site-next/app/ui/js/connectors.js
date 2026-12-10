import { versionAtLeast } from './format.js';
import { t } from './i18n.js';

export const CONNECTORS_TAB = 'connectors';
export const CONNECTORS_SINCE = '0.2.63';
export const CONNECTORS_REFRESH_MS = 60_000;
export const SEARCH_DEBOUNCE_MS = 150;
export const LOGIN_POLL_MS = 2_000;
export const LOGIN_WAIT_MS = 300_000;
export const TEST_WAIT_MS = 30_000;
export const MAX_BOT_CONNECTORS = 20;
export const MAX_CONNECTOR_NAME = 60;
export const BOT_CONNECTOR_KINDS = ['claude', 'codex', 'opencode', 'kilo'];
export const CUSTOM_PREFIX = 'custom-';
export const AUTH_OAUTH = 'oauth';
export const AUTH_API_KEY = 'api_key';
export const AUTH_NONE = 'none';
export const STATUS_CONNECTED = 'connected';
export const STATUS_NEEDS_LOGIN = 'needs_login';
export const STATUS_DISABLED = 'disabled';
export const CATEGORY_ORDER = ['developer', 'project_management', 'productivity', 'database', 'monitoring', 'payments', 'infrastructure', 'website', 'ai', 'design', 'communication', 'crm', 'storage', 'analytics', 'search'];
export const ALL_CATEGORIES = 'all';

const NAMES_SHOWN = 2;

export const connectorsCapable = (version, remote) => !remote || versionAtLeast(version, CONNECTORS_SINCE);

export const connectorsMessage = () => ({ type: 'connectors' });

export function connectMessage({ id, url, name, auth, apiKey, header }) {
  const message = { type: 'connectConnector' };
  if (id) message.id = id;
  if (url) message.url = url;
  if (name) message.name = name;
  if (auth) message.auth = auth;
  if (apiKey) message.apiKey = apiKey;
  if (header) message.header = header;
  return message;
}

export const disconnectMessage = (id) => ({ type: 'disconnectConnector', id });

export const enabledMessage = (id, enabled) => ({ type: 'setConnectorEnabled', id, enabled });

export const testMessage = (id) => ({ type: 'testConnector', id });

export function connectorsOf(message) {
  return {
    catalog: message && Array.isArray(message.catalog) ? message.catalog.filter(Boolean) : [],
    connections: message && Array.isArray(message.connections) ? message.connections.filter(Boolean) : [],
  };
}

export const connectionFor = (connections, id) => connections.find((connection) => connection.id === id) || null;

export const connectionByUrl = (connections, url) => connections.find((connection) => connection.url.toLowerCase() === String(url).trim().toLowerCase()) || null;

export const isCustom = (id) => String(id).startsWith(CUSTOM_PREFIX);

export function connectorState(connection) {
  if (!connection) return 'available';
  if (connection.status === STATUS_CONNECTED) return 'working';
  if (connection.status === STATUS_NEEDS_LOGIN) return 'needsLogin';
  return 'off';
}

export const isWorking = (connection) => connection.status === STATUS_CONNECTED;

export const workingCount = (connections) => connections.filter(isWorking).length;

export const needsLoginCount = (connections) => connections.filter((connection) => connection.status === STATUS_NEEDS_LOGIN).length;

export function categoryLabel(category) {
  const labels = {
    developer: t('Developer'),
    project_management: t('Project management'),
    productivity: t('Productivity'),
    database: t('Database'),
    monitoring: t('Monitoring'),
    payments: t('Payments'),
    infrastructure: t('Infrastructure'),
    website: t('Website'),
    ai: t('AI'),
    design: t('Design'),
    communication: t('Communication'),
    crm: t('CRM'),
    storage: t('Storage'),
    analytics: t('Analytics'),
    search: t('Search'),
  };
  return Object.hasOwn(labels, category) ? labels[category] : category;
}

export function authLabel(auth) {
  if (auth === AUTH_API_KEY) return t('API key');
  if (auth === AUTH_NONE) return t('No login');
  return t('OAuth');
}

export function categoriesOf(catalog) {
  const present = new Set(catalog.map((entry) => entry.category));
  const known = CATEGORY_ORDER.filter((category) => present.has(category));
  const others = [...present].filter((category) => !CATEGORY_ORDER.includes(category)).sort();
  return [...known, ...others];
}

export function filterCatalog(catalog, query, category) {
  const words = String(query || '').toLowerCase().split(/\s+/).filter(Boolean);
  return catalog.filter((entry) => {
    if (category !== ALL_CATEGORIES && entry.category !== category) return false;
    const haystack = `${entry.name} ${entry.id} ${entry.category} ${categoryLabel(entry.category)}`.toLowerCase();
    return words.every((word) => haystack.includes(word));
  });
}

export function hostOf(url) {
  try {
    return new URL(url).host;
  } catch {
    return String(url);
  }
}

export function connectedRows(catalog, connections) {
  const known = new Map(catalog.map((entry) => [entry.id, entry]));
  return connections.map((connection) => ({ connection, entry: known.get(connection.id) || null }));
}

export const botsUsing = (bots, id) => bots.filter((bot) => (bot.connectors || []).includes(id));

export function usedByText(bots, id) {
  const users = botsUsing(bots, id);
  if (!users.length) return { main: t('No bots yet'), names: t('turn it on in a bot') };
  const shown = users.slice(0, NAMES_SHOWN).map((bot) => bot.name).join(', ');
  const rest = users.length - NAMES_SHOWN;
  return { main: users.length === 1 ? t('1 bot') : t('{count} bots', { count: users.length }), names: rest > 0 ? `${shown} +${rest}` : shown };
}

export function loginBaseline(connections, id) {
  const known = id ? connectionFor(connections, id) : null;
  return known ? { status: known.status, updatedAt: known.updatedAt } : null;
}

export function loginDone(connections, id, baseline) {
  const connection = id ? connectionFor(connections, id) : null;
  if (!connection || connection.status !== STATUS_CONNECTED) return false;
  return !baseline || baseline.status !== STATUS_CONNECTED || baseline.updatedAt !== connection.updatedAt;
}

export function loginLeft(startedAt, now) {
  return Math.max(0, LOGIN_WAIT_MS - (now - startedAt));
}

export function clockText(ms) {
  const seconds = Math.ceil(ms / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}

export function agoText(ms) {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes < 1) return t('just now');
  if (minutes < 60) return t('{count} min ago', { count: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return t('{count} h ago', { count: hours });
  return t('{count} d ago', { count: Math.floor(hours / 24) });
}

export const botCanUseConnectors = (kind) => BOT_CONNECTOR_KINDS.includes(kind);

export function botConnectorRows(connections, selected) {
  const rows = connections.map((connection) => ({ id: connection.id, name: connection.name, state: connectorState(connection), on: selected.includes(connection.id) }));
  const missing = selected.filter((id) => !connectionFor(connections, id)).map((id) => ({ id, name: id, state: 'gone', on: true }));
  return [...rows, ...missing];
}

export function toggleBotConnector(selected, id, on) {
  if (!on) return selected.filter((one) => one !== id);
  if (selected.includes(id) || selected.length >= MAX_BOT_CONNECTORS) return [...selected];
  return [...selected, id];
}

export function botConnectorsCount(rows) {
  return { on: rows.filter((row) => row.on && row.state === 'working').length, of: rows.filter((row) => row.state === 'working').length };
}

export function keyProblem(url, key, needsUrl, needsKey) {
  if (needsUrl && !String(url).trim()) return t('Paste the address of the MCP server.');
  if (needsKey && !key) return t('Give the API key.');
  return '';
}
