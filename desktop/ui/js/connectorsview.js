import { activeDevice } from './device.js';
import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h, svg } from './dom.js';
import { connectorIcon } from './connectoricons.js';
import { hubText, language, t } from './i18n.js';
import { ICON_ARROW_UP_RIGHT, ICON_CHECK, ICON_COPY, ICON_LINK, ICON_LOCK, ICON_NOTICE, ICON_PLUG, ICON_SEARCH } from './icons.js';
import { segmented, toggle } from './settings.js';
import { state } from './state.js';
import { toast } from './toast.js';
import { send } from './transport.js';
import {
  ALL_CATEGORIES, AUTH_API_KEY, AUTH_NONE, AUTH_OAUTH, CONNECTORS_TAB, LOGIN_POLL_MS, MAX_CONNECTOR_NAME, SEARCH_DEBOUNCE_MS, TEST_WAIT_MS,
  agoText, authLabel, categoriesOf, categoryLabel, clockText, connectMessage, connectedRows, connectionByUrl, connectionFor, connectorState, connectorsMessage, connectorsOf, disconnectMessage,
  enabledMessage, filterCatalog, hostOf, isCustom, keyProblem, loginBaseline, loginDone, loginLeft, needsLoginCount, testMessage, usedByText, workingCount,
} from './connectors.js';

const CUSTOM_MARK = 'custom-';

const store = { catalog: [], connections: [], loaded: false };
const checks = new Map();
const testing = new Map();
let view = { tab: 'catalog', query: '', category: ALL_CATEGORIES };
let painted = '';
let flow = null;
let flowTimer = 0;
let flowBound = false;
let searchTimer = 0;
let search = null;
let actions = { bots: () => [], openPage: () => {}, capable: () => true };

const remote = () => Boolean(activeDevice());

export function initConnectors(connectorActions) {
  actions = { ...actions, ...connectorActions };
}

export const connectorsList = () => store.connections;
export const connectorsLoaded = () => store.loaded;
export const connectorCheck = (id) => checks.get(id) || null;

export function forgetConnectors() {
  store.catalog = [];
  store.connections = [];
  store.loaded = false;
  checks.clear();
  testing.clear();
  painted = '';
}

export function askConnectors() {
  if (!actions.capable()) return;
  send(connectorsMessage());
}

export function connectorTile(id, name, small = false) {
  const icon = connectorIcon(id);
  const size = small ? ' small' : '';
  if (isCustom(id)) return h('span', { class: `connector-tile${size}`, 'aria-hidden': 'true' }, svg(ICON_PLUG));
  if (!icon) return h('span', { class: `connector-tile${size}`, 'aria-hidden': 'true' }, String(name).charAt(0).toUpperCase());
  return h('span', { class: `connector-tile${size}${icon.color ? ' branded' : ''}`, style: icon.color ? `--brand:${icon.color}` : null, 'data-tone': icon.tone, 'aria-hidden': 'true' }, svg(icon.markup));
}

function rememberCheck(id, outcome) {
  checks.set(id, { ...outcome, at: Date.now() });
  testing.delete(id);
}

export function onConnectors(message) {
  const { catalog, connections } = connectorsOf(message);
  store.catalog = catalog;
  store.connections = connections;
  store.loaded = true;
  for (const id of [...checks.keys()]) if (!connectionFor(connections, id)) checks.delete(id);
  for (const id of [...testing.keys()]) if (!connectionFor(connections, id)) testing.delete(id);
  advanceFlow();
}

export function onConnectorLogin(message) {
  if (!flow || flow.kind !== 'oauth' || flow.step !== 'waiting') return;
  flow.url = String(message.url || '');
  flow.awaiting = false;
  flow.target.id = flow.target.id || message.id;
  flow.baseline = flow.baseline || loginBaseline(store.connections, flow.target.id);
  drawFlow();
}

export function onConnectorTest(message) {
  rememberCheck(message.id, { ok: true, tools: Number(message.tools) || 0 });
  painted = '';
  const known = connectionFor(store.connections, message.id);
  if (!flow || flow.target.id !== message.id) {
    if (known && !flow) toast(t('{name} answered with {count} tools', { name: known.name, count: Number(message.tools) || 0 }), 'success');
    return;
  }
  flow.tools = Number(message.tools) || 0;
  if (flow.kind === 'key') finishKey(true);
  else drawFlow();
}

export function connectorNotice(message) {
  if (message.tone === 'info' || message.tone === 'success') return false;
  if (flow && flow.awaiting) {
    failFlow(hubText(message.text));
    return true;
  }
  const [first] = testing.keys();
  if (first !== undefined) {
    rememberCheck(first, { ok: false });
    painted = '';
  }
  return false;
}

function endFlow() {
  clearInterval(flowTimer);
  flowTimer = 0;
  flow = null;
  flowBound = false;
  const dialog = $('dialog');
  dialog.classList.remove('connector-dialog');
  painted = '';
}

function bindFlowClose() {
  const dialog = $('dialog');
  dialog.classList.add('connector-dialog');
  if (flowBound) return;
  flowBound = true;
  dialog.addEventListener('close', endFlow, { once: true });
}

function failFlow(text) {
  if (!flow) return;
  flow.awaiting = false;
  flow.step = 'failed';
  flow.problem = text;
  if (flow.kind === 'oauth') drawFlow();
  else finishKey(false);
}

function advanceFlow() {
  if (!flow) return;
  if (flow.kind === 'oauth' && flow.step === 'waiting' && loginDone(store.connections, flow.target.id, flow.baseline)) {
    flow.step = 'done';
    flow.awaiting = false;
    clearInterval(flowTimer);
    flowTimer = 0;
    send(testMessage(flow.target.id));
    drawFlow();
    renderConnectors();
    return;
  }
  if (flow.kind === 'key' && flow.step === 'saving') {
    const saved = flow.target.id ? connectionFor(store.connections, flow.target.id) : connectionByUrl(store.connections, flow.target.url);
    if (!saved || (flow.baseline && saved.updatedAt === flow.baseline.updatedAt)) return;
    flow.target.id = saved.id;
    flow.step = 'testing';
    send(testMessage(saved.id));
    drawKey();
  }
}

function dialogHead(target, subtitle) {
  return h('span', { class: 'connector-head' }, connectorTile(target.id || '', target.name), h('span', { class: 'connector-head-text' }, h('span', { class: 'connector-head-name' }, target.name), subtitle ? h('span', { class: 'connector-head-sub' }, subtitle) : null));
}

function privacyNote(text) {
  return h('p', { class: 'connector-note' }, svg(ICON_LOCK), h('span', null, text));
}

function copyLink(url, button) {
  navigator.clipboard.writeText(url).then(() => {
    button.replaceChildren(svg(ICON_CHECK), h('span', null, t('Copied')));
  }, () => toast(t('Could not copy the link.'), 'warn'));
}

function oauthBody() {
  const host = hostOf(flow.target.url);
  if (flow.step === 'start') {
    return [
      h('p', { class: 'connector-note' }, svg(ICON_LOCK), h('span', null, t('You sign in on {host}. Octo never sees your password and keeps the token in your system keychain.', { host }))),
      h('p', { class: 'dialog-text' }, t('Your bots and agents will be able to use what this account allows. You can turn it off per bot.')),
    ];
  }
  if (flow.step === 'waiting') {
    const link = flow.url
      ? h(
          'div',
          { class: 'connector-link' },
          h('span', { class: 'caps' }, t('Or open this link on another device')),
          h('div', { class: 'connector-link-row' }, h('input', { class: 'field connector-link-url', type: 'text', readonly: true, value: flow.url, 'aria-label': t('Sign-in link'), onfocus: (event) => event.target.select() }), h('button', { class: 'button', type: 'button', onclick: (event) => copyLink(flow.url, event.currentTarget) }, svg(ICON_COPY), h('span', null, t('Copy')))),
        )
      : null;
    return [
      h('div', { class: 'connector-wait', role: 'status' }, h('span', { class: 'connector-spinner' }), h('strong', null, t('Finish signing in on {host}', { host })), h('span', { class: 'connector-wait-text' }, t('Octo opened the browser of this computer. This window updates by itself when you are done.')), h('span', { class: 'connector-clock', 'data-clock': '1' }, t('link expires in {time}', { time: clockText(loginLeft(flow.startedAt, Date.now())) }))),
      link,
    ];
  }
  if (flow.step === 'done') {
    const known = checks.get(flow.target.id);
    return [h('div', { class: 'connector-wait', role: 'status' }, h('span', { class: 'connector-done' }, svg(ICON_CHECK)), h('strong', null, t('Connected')), h('span', { class: 'connector-wait-text' }, known && known.ok ? t('{count} tools available to your bots.', { count: known.tools }) : t('Checking the tools of {name}…', { name: flow.target.name })))];
  }
  return [h('p', { class: 'connector-problem', role: 'alert' }, flow.problem || t('The sign-in did not finish.'))];
}

function oauthActions() {
  const cancel = h('button', { class: 'button', type: 'button', onclick: closeDialog }, flow.step === 'done' ? t('Close') : t('Cancel'));
  if (flow.step === 'start') return [cancel, h('button', { class: 'button primary', type: 'button', onclick: startOAuth }, h('span', null, t('Continue in your browser')), svg(ICON_ARROW_UP_RIGHT))];
  if (flow.step === 'failed') return [cancel, h('button', { class: 'button primary', type: 'button', onclick: startOAuth }, t('Try again'))];
  return [cancel];
}

function drawFlow() {
  if (!flow || flow.kind !== 'oauth') return;
  bindFlowClose();
  const subtitle = flow.step === 'waiting' ? t('waiting for you') : `${authLabel(AUTH_OAUTH)} · ${hostOf(flow.target.url)}`;
  openDialog(dialogHead(flow.target, subtitle), oauthBody(), oauthActions());
}

function tickFlow() {
  if (!flow || flow.step !== 'waiting') return;
  const left = loginLeft(flow.startedAt, Date.now());
  if (left <= 0) {
    failFlow(t('The sign-in link expired. Try again.'));
    return;
  }
  const clock = $('dialog').querySelector('[data-clock]');
  if (clock) clock.textContent = t('link expires in {time}', { time: clockText(left) });
  flow.ticks += 1;
  if (flow.ticks % Math.round(LOGIN_POLL_MS / 1000) === 0) send(connectorsMessage());
}

function startOAuth() {
  const { target } = flow;
  const known = target.id ? connectionFor(store.connections, target.id) : connectionByUrl(store.connections, target.url);
  if (known) target.id = known.id;
  flow.baseline = known ? { status: known.status, updatedAt: known.updatedAt } : null;
  flow.step = 'waiting';
  flow.awaiting = true;
  flow.startedAt = Date.now();
  flow.ticks = 0;
  flow.url = '';
  flow.problem = '';
  clearInterval(flowTimer);
  flowTimer = setInterval(tickFlow, 1000);
  send(target.id ? connectMessage({ id: target.id }) : connectMessage({ url: target.url, name: target.name, auth: AUTH_OAUTH }));
  drawFlow();
}

function openOAuth(target) {
  flow = { kind: 'oauth', target: { ...target }, step: 'start', awaiting: false, ticks: 0 };
  drawFlow();
}

const KEY_AUTHS = [[AUTH_API_KEY, 'API key'], [AUTH_OAUTH, 'OAuth'], [AUTH_NONE, 'No login']];

function labeled(text, control, hint) {
  return h('label', { class: 'connector-field' }, h('span', { class: 'bots-label' }, text), control, hint ? h('span', { class: 'bots-hint' }, hint) : null);
}

function keyTitle() {
  return flow.target.custom ? t('Paste an MCP URL') : t('Connect {name}', { name: flow.target.name });
}

function drawKey() {
  const { target } = flow;
  const values = flow.values;
  const name = h('input', { class: 'field', type: 'text', spellcheck: 'false', autocomplete: 'off', maxlength: String(MAX_CONNECTOR_NAME), value: values.name, placeholder: t('Internal wiki'), oninput: (event) => { values.name = event.target.value; } });
  const url = h('input', { class: 'field', type: 'text', spellcheck: 'false', autocomplete: 'off', inputmode: 'url', value: values.url, placeholder: 'https://wiki.example.com/mcp', oninput: (event) => { values.url = event.target.value; } });
  const header = h('input', { class: 'field', type: 'text', spellcheck: 'false', autocomplete: 'off', value: values.header, placeholder: 'Authorization', oninput: (event) => { values.header = event.target.value; } });
  const key = h('input', { class: 'field connector-key', type: 'password', spellcheck: 'false', autocomplete: 'off', 'aria-label': t('API key') });
  const reveal = h('button', { class: 'link-button connector-reveal', type: 'button', 'aria-pressed': 'false', onclick: () => {
    const shown = key.type === 'password';
    key.type = shown ? 'text' : 'password';
    reveal.textContent = shown ? t('Hide') : t('Show');
    reveal.setAttribute('aria-pressed', String(shown));
  } }, t('Show'));
  const keyFields = h('div', { class: 'connector-fields', hidden: values.auth !== AUTH_API_KEY }, labeled(t('Header name'), header, t('Empty sends Authorization: Bearer with the key')), h('div', { class: 'connector-field' }, h('span', { class: 'bots-label' }, t('Key')), h('div', { class: 'connector-key-row' }, key, reveal)));
  const kind = target.custom ? segmented(KEY_AUTHS.map(([auth, text]) => [auth, t(text)]), values.auth, (auth) => { values.auth = auth; keyFields.hidden = auth !== AUTH_API_KEY; flow.refs.note.hidden = auth !== AUTH_API_KEY; }, t('Sign-in')) : null;
  const problem = h('p', { class: 'connector-problem', role: 'alert' }, flow.problem || '');
  const result = h('div', { class: 'connector-result', role: 'status', hidden: true });
  const note = privacyNote(t('Stored in your system keychain. Never written to a bot folder or to logs.'));
  note.hidden = values.auth !== AUTH_API_KEY;
  const cancel = h('button', { class: 'button', type: 'button', onclick: closeDialog }, t('Cancel'));
  const submit = h('button', { class: 'button primary', type: 'button', onclick: () => (flow && flow.step === 'passed' ? closeDialog() : submitKey()) }, t('Test & save'));
  const busy = flow.step === 'saving' || flow.step === 'testing';
  submit.disabled = busy;
  for (const control of [name, url, header, key, reveal]) control.disabled = busy;
  flow.refs = { key, problem, result, submit, cancel, note, url, name };
  for (const control of [name, url, header, key]) control.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    submitKey();
  });
  const subtitle = target.custom ? t('Add any remote MCP server that is not in the catalog.') : hostOf(target.url);
  bindFlowClose();
  openDialog(
    target.custom ? h('span', { class: 'connector-head' }, connectorTile(target.id || CUSTOM_MARK, ''), h('span', { class: 'connector-head-text' }, h('span', { class: 'connector-head-name' }, keyTitle()))) : dialogHead(target, authLabel(target.auth)),
    h('div', { class: 'connector-form' }, target.custom ? h('p', { class: 'dialog-text' }, subtitle) : null, target.custom ? labeled(t('Name'), name) : null, target.custom ? labeled(t('MCP server URL'), url) : h('p', { class: 'connector-url mono' }, target.url), kind, keyFields, problem, result, note),
    [cancel, submit],
  );
  (target.custom && !values.url ? url : values.auth === AUTH_API_KEY ? key : submit).focus();
  if (busy) setBusyText();
}

function setBusyText() {
  const { refs, step } = flow;
  refs.problem.textContent = '';
  refs.result.hidden = false;
  refs.result.className = 'connector-result busy';
  refs.result.textContent = step === 'saving' ? t('Saving…') : t('Testing the server…');
}

function finishKey(passed) {
  const { refs } = flow;
  flow.awaiting = false;
  for (const control of [refs.key, refs.url, refs.name]) control.disabled = false;
  refs.submit.disabled = false;
  if (!passed) {
    refs.result.hidden = true;
    refs.problem.textContent = flow.problem || '';
    refs.key.disabled = false;
    if (flow.created && flow.target.id) send(disconnectMessage(flow.target.id));
    flow.target.id = flow.created ? null : flow.target.id;
    flow.step = 'form';
    return;
  }
  flow.step = 'passed';
  refs.problem.textContent = '';
  refs.result.hidden = false;
  refs.result.className = 'connector-result good';
  refs.result.replaceChildren(svg(ICON_CHECK), h('strong', null, t('Connected · {count} tools', { count: flow.tools })));
  refs.submit.textContent = t('Done');
  refs.cancel.hidden = true;
  refs.submit.focus();
}

function submitKey() {
  if (!flow || flow.kind !== 'key' || flow.step !== 'form') return;
  const { target, values, refs } = flow;
  const needsKey = values.auth === AUTH_API_KEY;
  const typed = needsKey ? refs.key.value.trim() : '';
  const found = keyProblem(values.url, typed, target.custom, needsKey);
  if (found) {
    refs.problem.textContent = found;
    return;
  }
  const url = target.custom ? values.url.trim() : target.url;
  const name = values.name.trim();
  const known = target.id ? connectionFor(store.connections, target.id) : connectionByUrl(store.connections, url);
  if (target.custom && values.auth === AUTH_OAUTH) {
    flow = { kind: 'oauth', target: { id: known ? known.id : null, name: name || hostOf(url), url, custom: true }, step: 'start', awaiting: false, ticks: 0 };
    startOAuth();
    return;
  }
  const message = target.id
    ? connectMessage({ id: target.id, auth: values.auth, apiKey: typed, header: needsKey ? values.header.trim() : '' })
    : connectMessage({ url, name, auth: values.auth, apiKey: typed, header: needsKey ? values.header.trim() : '' });
  refs.key.value = '';
  flow.created = !known;
  flow.baseline = known ? { status: known.status, updatedAt: known.updatedAt } : null;
  flow.target.url = url;
  flow.step = 'saving';
  flow.awaiting = true;
  flow.problem = '';
  send(message);
  for (const control of [refs.key, refs.url, refs.name, refs.submit]) control.disabled = true;
  setBusyText();
}

function openKey(target) {
  flow = { kind: 'key', target: { ...target }, step: 'form', awaiting: false, created: false, problem: '', refs: null, values: { name: target.custom ? '' : target.name, url: target.url || '', header: target.header || '', auth: target.custom ? AUTH_API_KEY : target.auth } };
  drawKey();
}

function targetOfEntry(entry) {
  return { id: entry.id, name: entry.name, url: entry.url, auth: entry.auth, custom: false };
}

function targetOfConnection(connection) {
  return { id: connection.id, name: connection.name, url: connection.url, auth: connection.auth, header: connection.header || '', custom: false };
}

function connectTarget(target) {
  if (target.auth === AUTH_NONE) {
    send(connectMessage({ id: target.id }));
    return;
  }
  if (target.auth === AUTH_API_KEY) openKey(target);
  else openOAuth(target);
}

export function openPasteUrl() {
  openKey({ id: null, name: '', url: '', auth: AUTH_API_KEY, custom: true });
}

export function connectEntry(id) {
  const entry = store.catalog.find((one) => one.id === id);
  if (entry) connectTarget(targetOfEntry(entry));
}

function signInAgain(connection) {
  connectTarget(targetOfConnection(connection));
}

async function disconnect(connection) {
  const sure = await confirm({ title: t('Disconnect {name}?', { name: connection.name }), text: t('Bots stop using it and its saved login is removed from your system keychain.'), action: t('Disconnect'), danger: true });
  if (!sure) return;
  send(disconnectMessage(connection.id));
}

function runTest(connection) {
  if (testing.has(connection.id)) return;
  testing.set(connection.id, Date.now());
  painted = '';
  send(testMessage(connection.id));
  renderConnectors();
  setTimeout(() => {
    if (!testing.has(connection.id)) return;
    testing.delete(connection.id);
    painted = '';
    renderConnectors();
  }, TEST_WAIT_MS);
}

function openConnected() {
  view = { ...view, tab: 'connected' };
  painted = '';
  renderConnectors();
}

function statusLine(connection, check) {
  const state = connectorState(connection);
  if (state === 'working') return [h('span', { class: 'connector-dot' }), h('span', null, check && check.ok ? t('Connected · {count} tools', { count: check.tools }) : t('Connected'))];
  if (state === 'needsLogin') return [h('span', { class: 'connector-bang' }, '!'), h('span', null, t('Needs login'))];
  return [h('span', { class: 'connector-dot off' }), h('span', null, t('Off'))];
}

function card(entry) {
  const connection = connectionFor(store.connections, entry.id);
  const current = connectorState(connection);
  const check = checks.get(entry.id);
  const name = h('span', { class: 'connector-name' }, entry.name);
  const top = h('div', { class: 'connector-card-top' }, connectorTile(entry.id, entry.name), h('span', { class: 'connector-card-title' }, name, h('span', { class: 'connector-sub' }, categoryLabel(entry.category))), h('span', { class: 'connector-badge' }, authLabel(entry.auth)));
  let foot;
  if (current === 'available') foot = [h('span', { class: 'connector-status muted' }, t('Not connected')), h('button', { class: 'button', type: 'button', 'aria-label': t('Connect {name}', { name: entry.name }), onclick: () => connectEntry(entry.id) }, t('Connect'))];
  else if (current === 'needsLogin') foot = [h('span', { class: 'connector-status warn' }, ...statusLine(connection, check)), h('button', { class: 'button waiting', type: 'button', 'aria-label': t('Sign in to {name}', { name: entry.name }), onclick: () => signInAgain(connection) }, t('Sign in'))];
  else foot = [h('span', { class: 'connector-status' }, ...statusLine(connection, check)), h('button', { class: 'link-button', type: 'button', 'aria-label': t('Manage {name}', { name: entry.name }), onclick: openConnected }, t('Manage'))];
  return h('article', { class: 'connector-card', dataset: { id: entry.id, state: current } }, top, h('div', { class: 'connector-card-foot' }, ...foot));
}

function emptyCatalog() {
  return h('div', { class: 'empty connector-empty' }, h('div', { class: 'spend-empty-title' }, t('No app matches')), h('p', { class: 'spend-empty-text' }, t('Try another word, or paste the address of an MCP server.')), h('button', { class: 'button', type: 'button', onclick: openPasteUrl }, svg(ICON_LINK), h('span', null, t('Paste an MCP URL'))));
}

function searchBox() {
  if (search) return search;
  search = h('input', { class: 'octo-search-input connector-search-input', type: 'text', spellcheck: 'false', autocomplete: 'off', value: view.query, placeholder: t('Search {count} apps', { count: store.catalog.length }), 'aria-label': t('Search apps'), oninput: (event) => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      view = { ...view, query: event.target.value };
      paintGrid();
    }, SEARCH_DEBOUNCE_MS);
  } });
  return search;
}

function paintGrid() {
  const grid = $('connectors-view').querySelector('.connector-grid-host');
  if (!grid) return;
  const entries = filterCatalog(store.catalog, view.query, view.category);
  grid.replaceChildren(entries.length ? h('div', { class: 'connector-grid' }, ...entries.map(card)) : emptyCatalog());
  const count = $('connectors-view').querySelector('.connector-result-count');
  if (count) count.textContent = view.query || view.category !== ALL_CATEGORIES ? t('{shown} of {count} apps', { shown: entries.length, count: store.catalog.length }) : '';
}

function chip(text, value) {
  return h('button', { class: 'bots-chip connector-chip', type: 'button', 'aria-pressed': String(view.category === value), onclick: () => {
    view = { ...view, category: value };
    painted = '';
    renderConnectors();
  } }, text);
}

function catalogTab() {
  const input = searchBox();
  input.placeholder = t('Search {count} apps', { count: store.catalog.length });
  const filters = h(
    'div',
    { class: 'connector-filters' },
    h('label', { class: 'octo-search connector-search' }, svg(ICON_SEARCH), input),
    h('div', { class: 'bots-chips', role: 'group', 'aria-label': t('Category') }, chip(t('All'), ALL_CATEGORIES), ...categoriesOf(store.catalog).map((category) => chip(categoryLabel(category), category))),
  );
  return [filters, h('div', { class: 'connector-result-count caps' }), h('div', { class: 'connector-grid-host' }), h('p', { class: 'connector-foot' }, svg(ICON_NOTICE), h('span', null, t('Sign-in tokens and API keys are stored in your system keychain, never in a bot folder.')))];
}

function usedCell(connection) {
  if (remote()) return h('span', { class: 'connector-used' }, h('span', { class: 'connector-used-main' }, '–'));
  const used = usedByText(actions.bots(), connection.id);
  return h('span', { class: 'connector-used' }, h('span', { class: 'connector-used-main' }, used.main), h('span', { class: 'connector-used-names' }, used.names));
}

function checkCell(connection) {
  const check = checks.get(connection.id);
  if (testing.has(connection.id)) return h('span', { class: 'connector-check' }, t('Testing…'));
  if (!check) return h('span', { class: 'connector-check muted' }, connectorState(connection) === 'needsLogin' ? t('sign in again') : '–');
  return h('span', { class: `connector-check${check.ok ? ' good' : ' bad'}` }, check.ok ? svg(ICON_CHECK) : '×', h('span', null, check.ok ? agoText(Date.now() - check.at) : `${t('failed')} ${agoText(Date.now() - check.at)}`));
}

function row({ connection, entry }) {
  const current = connectorState(connection);
  const sub = `${authLabel(connection.auth)} · ${hostOf(connection.url)}`;
  const name = h('span', { class: 'connector-card-title' }, h('span', { class: 'connector-name' }, connection.name), h('span', { class: 'connector-sub' }, entry ? `${categoryLabel(entry.category)} · ${sub}` : sub));
  const status = h('span', { class: `connector-status${current === 'needsLogin' ? ' warn' : ''}` }, ...statusLine(connection, null));
  const tools = checks.get(connection.id);
  const enable = current === 'needsLogin' ? h('span', { class: 'connector-switch-slot' }) : h('span', { class: 'connector-switch-slot' }, toggle(current === 'working', (on) => send(enabledMessage(connection.id, on)), t('Enabled for bots, {name}', { name: connection.name })));
  const buttons =
    current === 'needsLogin'
      ? [h('button', { class: 'button waiting', type: 'button', onclick: () => signInAgain(connection) }, t('Sign in again')), h('button', { class: 'link-button warn', type: 'button', onclick: () => disconnect(connection) }, t('Remove'))]
      : [h('button', { class: 'button small', type: 'button', disabled: current !== 'working' || testing.has(connection.id), onclick: () => runTest(connection) }, testing.has(connection.id) ? t('Testing…') : t('Test')), h('button', { class: 'link-button warn', type: 'button', onclick: () => disconnect(connection) }, t('Disconnect'))];
  return h('div', { class: 'connector-row', role: 'row', dataset: { id: connection.id, state: current } }, h('span', { class: 'connector-app' }, connectorTile(connection.id, connection.name), name), status, h('span', { class: 'connector-tools mono' }, tools && tools.ok ? String(tools.tools) : '–'), usedCell(connection), checkCell(connection), enable, h('span', { class: 'connector-actions' }, ...buttons));
}

function connectedTab() {
  const rows = connectedRows(store.catalog, store.connections);
  if (!rows.length) {
    return [h('div', { class: 'empty connector-empty' }, h('div', { class: 'spend-empty-title' }, t('Nothing connected yet')), h('p', { class: 'spend-empty-text' }, t('Connect an app from the catalog and your bots can use it.')), h('button', { class: 'button primary', type: 'button', onclick: () => { view = { ...view, tab: 'catalog' }; painted = ''; renderConnectors(); } }, t('Browse the catalog')))];
  }
  const head = h('div', { class: 'connector-row connector-row-head', role: 'row' }, ...[t('App'), t('Status'), t('Tools'), t('Used by'), t('Last check'), t('On'), ''].map((text) => h('span', { class: 'caps' }, text)));
  return [
    h('div', { class: 'connector-section-head' }, h('strong', null, t('Connected')), h('span', { class: 'connector-count mono' }, String(rows.length))),
    h('div', { class: 'connector-table', role: 'table', 'aria-label': t('Connected') }, head, ...rows.map(row)),
    h('p', { class: 'connector-foot' }, svg(ICON_NOTICE), h('span', null, t('Disconnecting removes its saved token from your system keychain.'))),
  ];
}

function subtitle() {
  const working = workingCount(store.connections);
  const needs = needsLoginCount(store.connections);
  const parts = [t('Give your bots and agents access to the apps you use'), t('{count} connected', { count: working })];
  if (needs) parts.push(needs === 1 ? t('1 needs login') : t('{count} need login', { count: needs }));
  else parts.push(t('{count} apps available', { count: store.catalog.length }));
  return parts.join(' · ');
}

function pageHead() {
  return h(
    'header',
    { class: 'spend-head' },
    h('div', { class: 'spend-headline' }, h('h1', { class: 'spend-title' }, t('Connectors')), h('div', { class: 'spend-subtitle' }, subtitle())),
    h('button', { class: 'button connector-paste', type: 'button', onclick: openPasteUrl }, svg(ICON_LINK), h('span', null, t('Paste an MCP URL'))),
  );
}

function tabSwitch() {
  const caption = (text, count) => h('span', { class: 'connector-switch-label' }, text, count === null ? null : h('span', { class: 'connector-switch-count mono' }, String(count)));
  return segmented(
    [['catalog', caption(t('Catalog'), null)], ['connected', caption(t('Connected'), store.connections.length)]],
    view.tab,
    (tab) => {
      view = { ...view, tab };
      painted = '';
      renderConnectors();
    },
    t('Connectors view'),
  );
}

function olderNote() {
  return [h('header', { class: 'spend-head' }, h('div', { class: 'spend-headline' }, h('h1', { class: 'spend-title' }, t('Connectors')), h('div', { class: 'spend-subtitle' }, t('This computer runs an older Octo.')))), h('p', { class: 'bots-note' }, t('Update Octo on that computer to connect apps from here.'))];
}

export function renderConnectors() {
  if (state.active !== CONNECTORS_TAB) return;
  const host = $('connectors-view');
  if (!actions.capable()) {
    if (painted !== 'older') {
      painted = 'older';
      host.replaceChildren(...olderNote());
    }
    return;
  }
  const signature = JSON.stringify([view.tab, view.category, store.loaded, store.catalog.length, store.connections, [...checks], [...testing.keys()], language(), remote(), actions.bots().map((bot) => [bot.id, bot.connectors])]);
  if (painted === signature) return;
  painted = signature;
  const scroll = host.scrollTop;
  const refocus = search && document.activeElement === search;
  const body = !store.loaded ? [h('p', { class: 'bots-note' }, t('Reading the connectors…'))] : view.tab === 'catalog' ? catalogTab() : connectedTab();
  host.replaceChildren(pageHead(), ...(store.loaded ? [tabSwitch()] : []), ...body);
  if (store.loaded && view.tab === 'catalog') paintGrid();
  if (refocus) search.focus();
  host.scrollTop = scroll;
}

export function showConnectors() {
  painted = '';
  askConnectors();
  renderConnectors();
}

export function renderConnectorsLine() {
  const host = $('open-connectors');
  host.hidden = !actions.capable();
  if (host.hidden) return;
  const working = workingCount(store.connections);
  const amount = store.loaded && working ? t('{count} on', { count: working }) : '–';
  const title = store.loaded ? `${t('Connectors')} · ${t('{count} connected', { count: working })}` : t('Connectors');
  const signature = JSON.stringify([amount, title, language(), state.active === CONNECTORS_TAB]);
  if (host.dataset.signature === signature) return;
  host.dataset.signature = signature;
  host.title = title;
  host.setAttribute('aria-label', title);
  host.setAttribute('aria-current', String(state.active === CONNECTORS_TAB));
  host.replaceChildren(svg(ICON_PLUG), h('span', { class: 'session-name' }, t('Connectors')), h('span', { class: 'spend-line-amount' }, amount));
}
