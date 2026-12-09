import { askModelsOf } from './composer.js';
import { askTelegram, channelsPanel, channelsSignature } from './channelsview.js';
import { botConnectorRows, botConnectorsCount, botCanUseConnectors, toggleBotConnector, CONNECTORS_TAB } from './connectors.js';
import { askConnectors, connectorCheck, connectorTile, connectorsList, connectorsLoaded } from './connectorsview.js';
import { activeDevice } from './device.js';
import { closeMenu, confirm, openMenu } from './dialogs.js';
import { $, floating, h, svg } from './dom.js';
import { pickFolder } from './folders.js';
import { chosenModel, duration, effortChoices, kindColor, label, plural } from './format.js';
import { hubText, language, t } from './i18n.js';
import { ICON_ARROW_UP, ICON_ARROW_UP_RIGHT, ICON_BOT, ICON_CHEVRON_DOWN, ICON_CLOCK, ICON_CLOSE, ICON_FOLDER, ICON_NOTICE, ICON_PLAY, ICON_PLUS, ICON_SEARCH, ICON_SPARK, ICON_TEMPLATE, ICON_TRASH } from './icons.js';
import { COLORS, candidates, colorOf, mascotSvg, mountMascot, seedOf } from './mascot.js';
import { askGroups, enterGroup, groupsNav, groupsSignature, initGroups, leaveGroups, newGroup, paintGroup, tickGroups } from './groupsview.js';
import { profileKinds, takesEffort } from './profiles.js';
import { MAX_EVERY_HOURS, MISSED_POLICIES, SCHEDULE_KINDS, WEEK_ORDER, fieldToFocus, nextRunText, scheduleText, weekdayName, whenText } from './routines.js';
import { segmented, toggle } from './settings.js';
import { SPEND_NO_PRICE, money } from './spendview.js';
import { currentWhere, findAgent, modelsOf, state } from './state.js';
import { send } from './transport.js';
import { webhookControl } from './webhookview.js';
import {
  ALL_TEMPLATES, AUTONOMY_LEVELS, AVATAR_STYLES, BOTS_REFRESH_MS, BOTS_TAB, CANDIDATES, CHAT_POLL_MS, DRAFT_WAIT_MS, MAX_BOTS, MAX_BOT_FOLDER, MAX_BOT_NAME, MAX_BOT_SCHEDULES, MAX_CHECK_COMMAND, MAX_CHECK_TIMEOUT, MAX_SENTENCE, MOODS_SHOWN,
  afterSaveMessages, approveBotMessage, autonomyChip, autonomyHint, autonomyText, avatarMessage, botMessage, botMood, botTemplatesMessage, botsMessage, botsOf, capShare, categoryCounts, categoryLabel, chatBlocked, chatHint, chatMessage, clearChatMessage, confinementWarning, deleteBotMessage,
  denyBotMessage, describeAsk, describeReply, describeTimeout, draftFromSentenceMessage, emptyForm, filterTemplates, formFromDraft, formFromTemplate, formOf, isPaused, lastLine, mergeChat, needsCount, needsYou, newDescribe, newScheduleEntry, pauseBotMessage, resumeBotMessage, runBotMessage, runGlyph, runTotals, sayMessage,
  saveBotMessage, saveOffCapable, scheduleLine, statusColor, templateAutonomy, templateWhen, templatesOf, thinking, triggerText, updateBotMessage, validateForm, validateSay, validateSentence,
} from './bots.js';

const TONES = { good: 't-green', bad: 't-red', busy: 't-working', waiting: 't-yellow', quiet: 't-faint' };
const SEED_CHARS = 'abcdefghijklmnopqrstuvwxyz0123456789';
const SEED_LENGTH = 10;
const ASK_GAP_MS = 2_000;
const SETTLE_ASK_MS = 6_000;
const NEAR_BOTTOM_PX = 80;
const NEW_MENU_GAP = 8;

const store = { list: [], listed: false, details: new Map(), chats: new Map(), templates: [], templatesLoaded: false };
const mascots = new Map();
const openRuns = new Set();
let screen = { name: 'list' };
let editor = null;
let wanted = null;
let saving = null;
let gallery = { category: ALL_TEMPLATES, query: '' };
let describe = null;
let describeTimer = 0;
let painted = '';
let chat = null;
let askTimer = 0;
let settleTimer = 0;
let lastAsk = 0;
let lastChatAsk = 0;
let agentsSignature = '';
let actions = { openAgent: () => {}, openPage: () => {} };

const now = () => Date.now() - state.skew;
const remote = () => Boolean(activeDevice());
const botColor = (bot) => bot.avatarColor || colorOf(seedOf(bot));
const randomSeed = () => Array.from({ length: SEED_LENGTH }, () => SEED_CHARS[Math.floor(Math.random() * SEED_CHARS.length)]).join('');
const botById = (id) => store.details.get(id) || store.list.find((bot) => bot.id === id) || null;
const folderTail = (folder) => folder.split(/[\\/]/).filter(Boolean).slice(-2).join('/') || folder;

export const botsList = () => store.list;
export const botsBadge = () => needsCount(store.list);
export const botsSignature = () => JSON.stringify([store.list.map((bot) => [bot.id, botMood(bot, now()), bot.name, bot.avatarSeed, bot.avatarColor, needsYou(bot)]), screen, state.active === BOTS_TAB, language(), remote(), groupsSignature()]);

function sameBots(list, id) {
  return list.some((bot) => bot.id === id);
}

function dropMascots(scope) {
  for (const handle of mascots.get(scope) || []) handle.destroy();
  mascots.set(scope, []);
}

function liveMascot(scope, bot, mood, size, follow = false) {
  const host = h('span', { class: 'bot-mascot', style: `width:${size}px;height:${size}px` });
  const handle = mountMascot(host, bot, { mood, size, followPointer: follow });
  mascots.set(scope, [...(mascots.get(scope) || []), handle]);
  return host;
}

const stillMascot = (bot, mood, size) => h('span', { class: 'bot-mascot', style: `width:${size}px;height:${size}px`, html: mascotSvg(bot, mood, size) });

function avatar(scope, bot, size, { follow = false, dot = true, live = true } = {}) {
  const mood = botMood(bot, now());
  const face = live ? liveMascot(scope, bot, mood, size, follow) : stillMascot(bot, mood, size);
  return h('span', { class: 'bot-avatar', style: `width:${size}px;height:${size}px` }, face, dot ? h('span', { class: 'bot-dot', style: `background:${statusColor(mood)}` }) : null);
}

function ask(id = null) {
  if (remote() || !state.overview) return;
  lastAsk = Date.now();
  send(botsMessage());
  askTelegram();
  askGroups();
  askTemplates();
  const wantedId = id === null && state.active === BOTS_TAB && screen.id !== undefined && ['history', 'chat'].includes(screen.name) ? screen.id : id;
  if (wantedId !== null) send(botMessage(wantedId));
}

export function refreshBots(force = false) {
  clearTimeout(askTimer);
  const wait = ASK_GAP_MS - (Date.now() - lastAsk);
  if (force || wait <= 0) ask();
  else askTimer = setTimeout(ask, wait);
}

export function watchBotAgents(agents) {
  const signature = agents.map((agent) => `${agent.id}:${agent.state}:${agent.starting ? 1 : 0}`).join('|');
  if (signature === agentsSignature) return;
  agentsSignature = signature;
  refreshBots();
  clearTimeout(settleTimer);
  if (store.list.some((bot) => bot.running)) settleTimer = setTimeout(ask, SETTLE_ASK_MS);
}

function askTemplates() {
  if (!store.templatesLoaded) send(botTemplatesMessage());
}

function afterAction() {
  painted = '';
  ask();
}

export function onBots(message) {
  const previous = store.details;
  store.list = botsOf(message);
  store.listed = true;
  store.details = new Map(
    store.list.filter((bot) => previous.has(bot.id)).map((bot) => [bot.id, { ...bot, instructions: previous.get(bot.id).instructions, history: previous.get(bot.id).history }]),
  );
  for (const id of [...store.chats.keys()]) if (!sameBots(store.list, id)) store.chats.delete(id);
  if (screen.name !== 'group' && screen.id !== undefined && !sameBots(store.list, screen.id) && !(screen.name === 'edit' && screen.id === null)) go({ name: 'list' });
}

export function onBot(view) {
  if (!view || view.id === undefined) return;
  const known = store.list.some((bot) => bot.id === view.id);
  store.details.set(view.id, view);
  store.list = known ? store.list.map((bot) => (bot.id === view.id ? { ...view, instructions: '', history: [] } : bot)) : [...store.list, { ...view, instructions: '', history: [] }];
  if (saving && ((saving.id !== null && saving.id === view.id && view.updatedAt !== saving.updatedAt) || (saving.id === null && !saving.known.includes(view.id) && view.name === saving.name))) {
    const done = saving;
    saving = null;
    if (done.id === null) for (const message of afterSaveMessages(view.id, done)) send(message);
    go({ name: 'history', id: view.id });
    return;
  }
  if (editor && editor.id === view.id && screen.name === 'edit' && JSON.stringify(editor.bot.webhook || null) !== JSON.stringify(view.webhook || null)) {
    editor.bot = { ...editor.bot, webhook: view.webhook || null };
    redrawEditor();
  }
  if (wanted === view.id && screen.name === 'edit') {
    wanted = null;
    openEditor(view);
  }
}

export function onBotTemplates(message) {
  store.templates = templatesOf(message);
  store.templatesLoaded = true;
  if (screen.name === 'templates') {
    painted = '';
    renderBots();
  }
}

export function onBotChat(message) {
  if (!message || message.id === undefined || !Array.isArray(message.messages)) return;
  store.chats.set(message.id, mergeChat(store.chats.get(message.id) || [], message.messages));
}

export function onBotsConnectors() {
  if (editor && screen.name === 'edit' && state.active === BOTS_TAB) redrawEditor();
}

export function onBotsModels(kind) {
  if (editor && editor.form.agent === kind && screen.name === 'edit' && state.active === BOTS_TAB) redrawEditor();
}

function go(next) {
  leaveGroups();
  screen = next;
  if (actions.retab) actions.retab();
  painted = '';
  chat = null;
  editor = null;
  wanted = null;
  saving = null;
  dropMascots('page');
  if (state.active !== BOTS_TAB) return;
  if (next.name === 'group') {
    enterGroup(next.id);
    renderBots();
    renderBotsNav();
    return;
  }
  if (next.id !== undefined && next.id !== null) {
    send(botMessage(next.id));
    if (next.name === 'chat') {
      lastChatAsk = Date.now();
      send(chatMessage(next.id));
    }
  }
  if (next.name === 'history') {
    openRuns.clear();
    const bot = botById(next.id);
    if (bot && bot.history && bot.history.length) openRuns.add(runKey(bot, bot.history[0]));
  }
  if (next.name === 'edit' && next.id !== null && next.id !== undefined) wanted = next.id;
  if (next.name === 'templates') gallery = { category: ALL_TEMPLATES, query: '' };
  if (next.name === 'edit' && (next.id === null || next.id === undefined)) openEditor(null, next.source || null);
  renderBots();
  renderBotsNav();
}

export function openBot(id, name = 'chat') {
  actions.openPage(BOTS_TAB);
  go(id === null ? { name: 'list' } : { name, id });
}

export function openGroup(id) {
  actions.openPage(BOTS_TAB);
  go({ name: 'group', id });
}

export function showBots() {
  painted = '';
  refreshBots(true);
  renderBots();
}

const runKey = (bot, run) => `${bot.id}:${run.at}`;

function simpleButton(text, onclick, classes = 'button', extra = {}) {
  return h('button', { class: classes, type: 'button', onclick, ...extra }, text);
}

function headIcon(icon, text) {
  return [svg(icon), h('span', null, text)];
}

function runNow(bot) {
  send(runBotMessage(bot.id));
  afterAction();
}

function runButton(bot, classes = 'button') {
  const text = bot.running ? t('Running…') : t('Run now');
  return h('button', { class: classes, type: 'button', disabled: bot.running, onclick: () => runNow(bot) }, svg(ICON_PLAY), h('span', null, text));
}

async function deleteBot(bot) {
  const sure = await confirm({ title: t('Delete the bot {name}?', { name: bot.name }), text: t('It stops running and its chat and notes are removed. The agents it already started are not touched.'), action: t('Delete'), danger: true });
  if (!sure) return;
  send(deleteBotMessage(bot.id));
  go({ name: 'list' });
  afterAction();
}

function approval(bot, withSession) {
  const agent = findAgent(bot.waiting);
  const command = agent ? hubText(agent.activity || '') : '';
  const answer = (message) => {
    send(message(bot.id));
    afterAction();
  };
  return h(
    'section',
    { class: 'bot-approval', role: 'alert' },
    h('div', { class: 'bot-approval-head' }, h('span', { class: 'bot-approval-mark t-yellow' }, '‖'), h('strong', null, t('{name} is waiting for your approval', { name: bot.name }))),
    command ? h('div', { class: 'bot-approval-wants' }, h('span', { class: 'caps' }, t('It wants to run')), h('code', { class: 'bot-code' }, command)) : null,
    h(
      'div',
      { class: 'bot-approval-actions' },
      h('button', { class: 'button primary', type: 'button', onclick: () => answer(approveBotMessage) }, t('Approve')),
      h('button', { class: 'button', type: 'button', onclick: () => answer(denyBotMessage) }, t('Deny')),
      withSession && agent ? h('button', { class: 'link-button bot-approval-open', type: 'button', onclick: () => actions.openAgent(agent) }, t('Open agent session'), svg(ICON_ARROW_UP_RIGHT)) : null,
    ),
  );
}

function botHead(bot, subtitle, buttons) {
  const scope = 'page';
  return h(
    'header',
    { class: 'bots-head bot-head' },
    avatar(scope, bot, 52, { follow: true }),
    h('div', { class: 'bots-headline' }, h('h1', { class: 'bots-title', style: `color:${botColor(bot)}` }, bot.name), h('div', { class: 'bots-subtitle' }, subtitle)),
    h('div', { class: 'bots-actions' }, ...buttons),
  );
}

function botSubtitle(bot) {
  const kind = h('span', { style: `color:${kindColor(bot.agent)}` }, label(bot.agent));
  return h('span', null, kind, ` · ${folderTail(bot.folder)} · ${scheduleLine(bot, scheduleText)}`);
}

function listRow(bot) {
  const mood = botMood(bot, now());
  const line = lastLine(bot, now());
  const cap = bot.dailyCap ? h('span', { class: 't-faint' }, ` / ${money(bot.dailyCap)}`) : null;
  const next = bot.triggers.schedules.length && bot.enabled ? nextRunText(bot, now()) : '—';
  return h(
    'div',
    { class: `bots-row${mood === 'waiting' ? ' waiting' : ''}`, dataset: { bot: String(bot.id) }, onclick: () => go({ name: 'chat', id: bot.id }) },
    h(
      'div',
      { class: 'bots-cell bots-cell-bot' },
      avatar('page', bot, 42, { follow: true }),
      h(
        'div',
        { class: 'bots-cell-name' },
        h('button', { class: 'bots-name', type: 'button', style: `color:${botColor(bot)}`, onclick: (event) => { event.stopPropagation(); go({ name: 'chat', id: bot.id }); } }, bot.name),
        h('div', { class: 'bots-meta' }, h('span', { style: `color:${kindColor(bot.agent)}` }, label(bot.agent)), h('span', { class: 't-faint' }, folderTail(bot.folder))),
      ),
    ),
    h('div', { class: `bots-cell bots-cell-schedule${bot.triggers.schedules.length ? '' : ' t-faint'}` }, scheduleLine(bot, scheduleText)),
    h('div', { class: 'bots-cell bots-cell-next' }, next),
    h(
      'div',
      { class: 'bots-cell bots-cell-last' },
      h('span', { class: `bots-glyph ${TONES[line.tone]}`, dataset: line.spin ? { spin: '1' } : {} }, line.glyph),
      h('span', { class: `bots-last-text${line.tone === 'waiting' ? ' t-yellow' : ''}` }, line.text),
      line.when ? h('span', { class: 'bots-when' }, line.when) : null,
    ),
    h('div', { class: 'bots-cell bots-cell-cost' }, money(bot.spentToday), cap),
    h(
      'div',
      { class: 'bots-cell bots-cell-switch', onclick: (event) => event.stopPropagation() },
      toggle(!isPaused(bot), (on) => { send(on ? resumeBotMessage(bot.id) : pauseBotMessage(bot.id)); afterAction(); }, t('Enabled')),
    ),
  );
}

function emptyState() {
  return h(
    'div',
    { class: 'empty bots-empty' },
    h('span', { class: 'bots-empty-mark' }, svg(ICON_BOT)),
    h('div', { class: 'bots-empty-title' }, t('No bots yet')),
    h('p', { class: 'bots-empty-text' }, t('A bot is an agent that works on its own: give it instructions, a folder and a schedule, and it reports back after each run.')),
    h('button', { class: 'button primary bots-new', type: 'button', 'aria-haspopup': 'menu', onclick: openNewBotMenu }, ...headIcon(ICON_PLUS, t('New bot')), h('span', { class: 'bots-new-caret' }, svg(ICON_CHEVRON_DOWN))),
  );
}

function listHead(count, today) {
  const sub = count
    ? `${t('Autonomous agents that run on a schedule or on demand')} · ${plural(count, t('bot'), t('bots'))} · ${t('{amount} spent today', { amount: money(today) })}`
    : t('Autonomous agents that run on a schedule or on demand');
  return h(
    'header',
    { class: 'bots-head' },
    h('div', { class: 'bots-headline' }, h('h1', { class: 'bots-title' }, t('Bots')), h('div', { class: 'bots-subtitle' }, sub)),
    count ? h('div', { class: 'bots-actions' }, h('button', { class: 'button', type: 'button', onclick: newGroup }, ...headIcon(ICON_PLUS, t('New group'))), h('button', { class: 'button primary bots-new', type: 'button', 'aria-haspopup': 'menu', disabled: count >= MAX_BOTS, onclick: openNewBotMenu }, ...headIcon(ICON_PLUS, t('New bot')), h('span', { class: 'bots-new-caret' }, svg(ICON_CHEVRON_DOWN)))) : null,
  );
}

function listScreen() {
  const bots = store.list;
  if (!store.listed) return [listHead(0, 0), h('p', { class: 'bots-note' }, t('Loading…'))];
  if (!bots.length) return [listHead(0, 0), emptyState()];
  const today = bots.reduce((sum, bot) => sum + (bot.spentToday || 0), 0);
  const heads = [t('Bot'), t('Schedule'), t('Next run'), t('Last result'), t('Today'), ''];
  return [
    listHead(bots.length, today),
    h(
      'div',
      { class: 'bots-table', role: 'list' },
      h('div', { class: 'bots-row bots-row-head' }, heads.map((text, index) => h('div', { class: `bots-cell caps bots-cell-${['bot', 'schedule', 'next', 'last', 'cost', 'switch'][index]}` }, text))),
      bots.map(listRow),
    ),
    h('div', { class: 'bots-footnote' }, svg(ICON_NOTICE), h('span', null, t('Costs are at API prices. A bot that reaches its daily cap is paused and you get an alert.'))),
    h('div', { class: 'bots-channels' }, h('span', { class: 'caps' }, t('Channels')), channelsPanel(bots)),
  ];
}

function stat(title, value, note, classes = '') {
  return h('div', { class: 'bots-stat' }, h('span', { class: 'caps' }, title), h('span', { class: `bots-figure${classes}` }, value), note);
}

function capStat(bot) {
  const cap = bot.dailyCap;
  const value = h('span', { class: 'bots-figure' }, money(bot.spentToday), cap ? h('span', { class: 'bots-figure-of' }, ` ${t('of {amount}', { amount: money(cap) })}`) : null);
  return h('div', { class: 'bots-stat' }, h('span', { class: 'caps' }, cap ? t('Today · daily cap') : t('Today')), value, cap ? h('span', { class: 'bots-bar' }, h('span', { class: 'bots-bar-fill', style: `width:${capShare(bot.spentToday, cap)}%` })) : h('span', { class: 'bots-stat-note' }, t('No daily cap')));
}

function totalsRow(bot) {
  const totals = runTotals(bot, now());
  const parts = [h('span', { class: 't-green' }, t('{count} done', { count: totals.done }))];
  if (totals.failed) parts.push(' · ', h('span', { class: 't-red' }, t('{count} failed', { count: totals.failed })));
  if (totals.skipped) parts.push(' · ', t('{count} skipped', { count: totals.skipped }));
  const costNote = totals.perRun ? h('span', { class: 'bots-stat-note' }, t('{amount} a run, at API prices', { amount: money(totals.perRun) })) : h('span', { class: 'bots-stat-note' }, t('At API prices'));
  return h(
    'div',
    { class: 'bots-stats' },
    stat(t('Cost · last 30 days'), `${totals.unpriced ? '≥' : ''}${money(totals.cost)}`, costNote),
    stat(t('Runs'), String(totals.runs), h('span', { class: 'bots-stat-note' }, parts)),
    capStat(bot),
  );
}

function costCell(run) {
  if (run.unpriced && !run.cost) return h('span', { class: 'bots-pill' }, t(SPEND_NO_PRICE));
  return h('span', null, `${run.unpriced ? '≥' : ''}${money(run.cost || 0)}`);
}

function runRows(bot) {
  const runs = bot.history || [];
  if (!runs.length) return h('p', { class: 'bots-note' }, t('Never ran'));
  const heads = [t('Status'), t('Started'), t('Took'), t('Cost'), t('Result'), ''];
  const rows = runs.flatMap((run) => {
    const key = runKey(bot, run);
    const open = openRuns.has(key);
    const agent = run.agent === null || run.agent === undefined ? null : findAgent(run.agent);
    const waiting = run.result === 'running' && Boolean(agent) && agent.state === 'paused';
    const status = waiting ? t('Waiting for approval') : runStatus(run);
    const summary = run.summary || (run.note ? hubText(run.note) : t('No summary'));
    const row = h(
      'div',
      { class: `bots-run${open ? ' open' : ''}`, role: 'listitem' },
      h(
        'button',
        { class: 'bots-run-main', type: 'button', 'aria-expanded': String(open), onclick: () => { if (open) openRuns.delete(key); else openRuns.add(key); painted = ''; renderBots(); } },
        h('span', { class: `bots-run-status ${TONES[runTone(run, waiting)]}` }, h('span', { class: 'bots-glyph', dataset: run.result === 'running' && !waiting ? { spin: '1' } : {} }, waiting ? '‖' : runGlyph(run.result)), ' ', status),
        h('span', { class: 'bots-run-started' }, whenText(run.at, now()), run.trigger ? h('span', { class: 'bots-run-trigger' }, triggerText(run.trigger)) : null),
        h('span', { class: 'bots-run-took' }, run.duration === null || run.duration === undefined ? '–' : duration(run.duration)),
        h('span', { class: 'bots-run-cost' }, costCell(run)),
        h('span', { class: 'bots-run-result' }, summary),
        h('span', { class: `bots-run-chevron${open ? ' open' : ''}`, 'aria-hidden': 'true' }, '›'),
      ),
      open
        ? h(
          'div',
          { class: 'bots-run-body' },
          h('div', { class: 'bots-run-summary' }, h('span', { class: 'caps' }, t('Result')), h('pre', { class: 'bot-code bots-run-text' }, summary)),
          h(
            'div',
            { class: 'bots-run-session' },
            h('span', { class: 'caps' }, t('Session')),
            agent
              ? h('button', { class: 'button bots-open-session', type: 'button', onclick: () => actions.openAgent(agent) }, h('span', { style: `color:${kindColor(bot.agent)}` }, label(bot.agent)), h('strong', null, t('Open agent session')), svg(ICON_ARROW_UP_RIGHT))
              : h('span', { class: 't-faint' }, run.agent === null || run.agent === undefined ? t('No agent session') : t('The agent was removed')),
          ),
        )
        : null,
    );
    return row;
  });
  return h('div', { class: 'bots-runs', role: 'list' }, h('div', { class: 'bots-run-head caps' }, heads.map((text) => h('span', null, text))), rows);
}

function runStatus(run) {
  if (run.result === 'skippedCap') return t('Skipped · over cap');
  if (run.result === 'skippedRunning') return t('Skipped · still running');
  if (run.result === 'skippedCheck') return t('Skipped · nothing new');
  return { done: t('Done'), passed: t('Done'), testsFailed: t('Tests failed'), failed: t('Failed'), running: t('Running') }[run.result] || '';
}

function runTone(run, waiting) {
  if (waiting) return 'waiting';
  if (run.result === 'failed' || run.result === 'testsFailed') return 'bad';
  if (run.result === 'done' || run.result === 'passed') return 'good';
  if (run.result === 'running') return 'busy';
  return 'waiting';
}

function historyScreen(bot) {
  const buttons = [
    h('button', { class: 'button', type: 'button', onclick: () => go({ name: 'chat', id: bot.id }) }, t('Chat')),
    h('button', { class: 'button', type: 'button', onclick: () => go({ name: 'edit', id: bot.id }) }, t('Edit')),
    runButton(bot, 'button primary'),
  ];
  return [botHead(bot, botSubtitle(bot), buttons), totalsRow(bot), needsYou(bot) ? approval(bot, true) : null, runRows(bot)].filter(Boolean);
}

function field(caption, control, hint) {
  return h('label', { class: 'bots-field' }, h('span', { class: 'bots-label' }, h('span', null, caption), hint ? h('span', { class: 'bots-hint' }, hint) : null), control);
}

function group(caption, control, hint) {
  return h('div', { class: 'bots-field' }, h('span', { class: 'bots-label' }, h('span', null, caption), hint ? h('span', { class: 'bots-hint' }, hint) : null), control);
}

function redrawEditor() {
  if (!editor) return;
  editor.serial += 1;
  painted = '';
  renderBots();
}

function editorStart(bot, source, kinds) {
  if (bot) return { form: formOf(bot), avatar: { seed: seedOf(bot), color: bot.avatarColor || null, style: bot.avatarStyle || 'flat' } };
  if (source && source.kind === 'template') return { form: formFromTemplate(source.template, kinds[0] || ''), avatar: { seed: source.template.avatarSeed, color: source.template.avatarColor, style: 'flat' } };
  if (source && source.kind === 'draft') return { form: formFromDraft(source.draft), avatar: { seed: source.seed, color: null, style: 'flat' } };
  return { form: emptyForm(kinds[0] || '', currentWhere()), avatar: { seed: randomSeed(), color: null, style: 'flat' } };
}

function openEditor(bot, source = null) {
  const kinds = profileKinds(state.overview && state.overview.kinds);
  const { form, avatar } = editorStart(bot, source, kinds);
  editor = {
    id: bot ? bot.id : null,
    bot,
    form,
    kinds,
    avatar,
    shapes: candidates(avatar.seed, CANDIDATES),
    source,
    turnOn: false,
    touched: false,
    problem: '',
    serial: 0,
  };
  askModelsOf(form.agent);
  askConnectors();
  painted = '';
}

function choose(form, key, items, current, caption) {
  const known = !current || items.some(([id]) => id === current);
  const options = known ? items : [...items, [current, current]];
  return h('select', { class: 'field', 'data-field': key, 'aria-label': caption, onchange: (event) => { form[key] = event.target.value; } }, ...options.map(([id, name]) => h('option', { value: id, selected: id === current }, name)));
}

function agentChips() {
  const { form, kinds } = editor;
  const options = !form.agent || kinds.includes(form.agent) ? kinds : [form.agent, ...kinds];
  return h(
    'div',
    { class: 'bots-chips', role: 'group', 'aria-label': t('Agent'), 'data-field': 'agent' },
    ...options.map((kind) =>
      h(
        'button',
        { class: 'bots-chip', type: 'button', 'aria-pressed': String(kind === form.agent), onclick: () => { if (kind === form.agent) return; form.agent = kind; form.model = ''; form.effort = ''; askModelsOf(kind); redrawEditor(); } },
        h('span', { class: 'bots-chip-dot', style: `background:${kindColor(kind)}` }),
        label(kind),
      ),
    ),
  );
}

function modelControls() {
  const { form } = editor;
  const models = modelsOf(form.agent);
  const picked = chosenModel(models, form.model);
  const modelItems = [['', t('Default model')], ...models.map((model) => [model.id, model.name || model.id])];
  const effortItems = [['', t('Default effort')], ...effortChoices(models, picked).map((effort) => [effort.id, effort.name || effort.id])];
  return h(
    'div',
    { class: 'bots-pair' },
    h('label', { class: 'bots-field' }, h('span', { class: 'bots-label' }, t('Model')), choose(form, 'model', modelItems, form.model, t('Model'))),
    takesEffort(form.agent) ? h('label', { class: 'bots-field' }, h('span', { class: 'bots-label' }, t('Effort')), choose(form, 'effort', effortItems, form.effort, t('Effort'))) : null,
  );
}

function folderControl() {
  const { form, source } = editor;
  const required = Boolean(source) && !form.folder.trim();
  const note = h('p', { class: 'bots-required-note' }, t('Pick the folder this bot works in. It cannot be saved turned on without one.'));
  note.hidden = !required;
  const input = h('input', { class: `field${required ? ' required' : ''}`, type: 'text', spellcheck: 'false', value: form.folder, 'data-field': 'folder', maxlength: String(MAX_BOT_FOLDER), placeholder: source ? t('Choose a folder…') : t('Project folder'), oninput: (event) => {
    form.folder = event.target.value;
    const missing = Boolean(source) && !form.folder.trim();
    input.classList.toggle('required', missing);
    note.hidden = !missing;
  } });
  const pick = h('button', { class: 'button', type: 'button', onclick: () => {
    pickFolder(form.folder || currentWhere(), (path) => { form.folder = path; });
    $('dialog').addEventListener('close', redrawEditor, { once: true });
  } }, svg(ICON_FOLDER), h('span', null, t('Choose…')));
  return h('div', { class: 'bots-folder-field' }, h('div', { class: 'bots-folder' }, input, pick), source ? note : null);
}

function requiredTag() {
  return editor.source ? [' ', h('span', { class: 'bots-required' }, t('required'))] : [];
}

function sourceBanner() {
  const { source } = editor;
  if (!source) return null;
  const from = source.kind === 'template' ? t('From template') : t('From your description');
  const name = source.kind === 'template' ? source.template.name : source.draft.name;
  return h('div', { class: 'bots-source' }, svg(ICON_TEMPLATE), h('div', { class: 'bots-source-text' }, h('strong', null, from), h('span', { class: 't-faint' }, ' · '), h('span', { class: 'bots-source-name' }, name), h('span', null, ` — ${t('review and turn it on')}`)), h('span', { class: 'bots-source-note' }, t('Nothing runs until you save and turn it on.')));
}

function statusControl() {
  return h('div', { class: 'bots-memory' }, h('div', { class: 'bots-memory-text' }, h('strong', null, t('Turn on after saving')), h('span', { class: 'bots-hint' }, t('The bot starts off. Turn it on to start its schedule.'))), toggle(editor.turnOn, (on) => { editor.turnOn = on; redrawEditor(); }, t('Turn on after saving')));
}

function autonomyControl() {
  const { form, bot } = editor;
  const warning = bot && form.agent === bot.agent && form.autonomy === bot.autonomy ? confinementWarning(bot) : '';
  return h(
    'div',
    { class: 'bots-autonomy', role: 'radiogroup', 'aria-label': t('Autonomy') },
    ...AUTONOMY_LEVELS.map((level) =>
      h(
        'button',
        { class: 'bots-level', type: 'button', role: 'radio', 'aria-checked': String(form.autonomy === level), onclick: () => { form.autonomy = level; redrawEditor(); } },
        h('span', { class: 'bots-radio' }),
        h('span', { class: 'bots-level-text' }, h('strong', null, autonomyText(level)), h('span', null, autonomyHint(level))),
      ),
    ),
    warning ? h('p', { class: 'bots-warning', role: 'status' }, svg(ICON_NOTICE), warning) : null,
  );
}

function dayButtons(entry, index) {
  return h(
    'div',
    { class: 'routine-days', role: 'group', 'aria-label': t('Days of the week'), 'data-field': `days-${index}` },
    ...WEEK_ORDER.map((day) =>
      h('button', { class: 'routine-day', type: 'button', 'aria-pressed': String(entry.days.includes(day)), onclick: () => { entry.days = entry.days.includes(day) ? entry.days.filter((chosen) => chosen !== day) : [...entry.days, day]; redrawEditor(); } }, weekdayName(day)),
    ),
  );
}

function scheduleEntryControls(entry, index) {
  const { form } = editor;
  const kinds = { daily: t('Every day'), weekdays: t('Days of the week'), every: t('Every few hours') };
  const kindButtons = h(
    'div',
    { class: 'segmented', role: 'group', 'aria-label': t('Schedule') },
    ...SCHEDULE_KINDS.map((kind) => h('button', { type: 'button', 'aria-pressed': String(entry.kind === kind), onclick: () => { entry.kind = kind; redrawEditor(); } }, kinds[kind])),
  );
  const time = h('input', { class: 'field routine-time', type: 'time', value: entry.time, 'data-field': `time-${index}`, 'aria-label': t('Time of day'), oninput: (event) => { entry.time = event.target.value; } });
  const hours = h('input', { class: 'field routine-hours', type: 'number', min: '1', max: String(MAX_EVERY_HOURS), value: String(entry.hours), 'data-field': `hours-${index}`, 'aria-label': t('Hours between runs'), oninput: (event) => { entry.hours = event.target.value; } });
  const body = entry.kind === 'every'
    ? h('div', { class: 'routine-line' }, h('span', { class: 't-muted' }, t('Every')), hours, h('span', { class: 't-muted' }, t('hours')))
    : h('div', { class: 'routine-line' }, entry.kind === 'weekdays' ? dayButtons(entry, index) : null, h('span', { class: 't-muted' }, t('at')), time);
  const remove = form.schedules.length > 1 ? h('button', { class: 'icon-button bots-remove', type: 'button', 'aria-label': t('Remove this schedule'), title: t('Remove this schedule'), onclick: () => { form.schedules.splice(index, 1); redrawEditor(); } }, svg(ICON_TRASH)) : null;
  return h('div', { class: 'bots-schedule' }, h('div', { class: 'bots-schedule-body' }, kindButtons, body), remove);
}

function triggerControl() {
  const { form } = editor;
  const mode = segmented([['schedule', t('Schedule')], ['manual', t('Manual')]], form.scheduled ? 'schedule' : 'manual', (picked) => { form.scheduled = picked === 'schedule'; redrawEditor(); }, t('Trigger'));
  const parts = [mode];
  if (form.scheduled) {
    parts.push(h('div', { class: 'bots-schedules', 'data-field': 'schedule' }, ...form.schedules.map(scheduleEntryControls)));
    if (form.schedules.length < MAX_BOT_SCHEDULES) parts.push(h('button', { class: 'link-button bots-add', type: 'button', onclick: () => { form.schedules.push(newScheduleEntry()); redrawEditor(); } }, t('Add a schedule')));
    const texts = { skip: t('Skip it'), runOnOpen: t('Run when Octo opens') };
    parts.push(
      h('div', { class: 'bots-subfield' }, h('span', { class: 'bots-label' }, t('If the computer was off')), h('div', { class: 'segmented', role: 'group', 'aria-label': t('If the computer was off') }, ...MISSED_POLICIES.map((policy) => h('button', { type: 'button', 'aria-pressed': String(form.missed === policy), onclick: () => { form.missed = policy; redrawEditor(); } }, texts[policy])))),
    );
  }
  parts.push(h('div', { class: 'bots-subfield bots-webhook-field' }, h('span', { class: 'bots-label' }, t('Webhook')), webhookControl(editor.bot, () => ask(editor.id))), checkControl());
  return h('div', { class: 'bots-trigger' }, ...parts);
}

function checkControl() {
  const { form } = editor;
  const command = h('input', { class: 'field', type: 'text', spellcheck: 'false', value: form.checkCommand, maxlength: String(MAX_CHECK_COMMAND), 'data-field': 'check', placeholder: t('Command that looks for something new'), 'aria-label': t('Check script'), oninput: (event) => { form.checkCommand = event.target.value; } });
  const timeout = h('input', { class: 'field bots-check-timeout', type: 'number', min: '1', max: String(MAX_CHECK_TIMEOUT), value: form.checkTimeout, 'data-field': 'check-timeout', 'aria-label': t('Check timeout in seconds'), oninput: (event) => { form.checkTimeout = event.target.value; } });
  return h(
    'div',
    { class: 'bots-subfield bots-check' },
    h('span', { class: 'bots-label' }, t('Check script')),
    command,
    h('div', { class: 'routine-line' }, h('span', { class: 't-muted' }, t('Stop it after')), timeout, h('span', { class: 't-muted' }, t('seconds'))),
    h('p', { class: 'bots-hint' }, t('Exit 0 runs the bot, exit 1 with no error output skips it with no cost, anything else fails. Runs only in a repository trusted with `octo trust`.')),
  );
}

function capControl() {
  const { form, bot } = editor;
  const input = h('input', { class: 'field bots-cap-input', type: 'text', inputmode: 'decimal', spellcheck: 'false', value: form.cap, 'data-field': 'cap', placeholder: t('No cap'), 'aria-label': t('Daily spend cap'), oninput: (event) => { form.cap = event.target.value; } });
  const spent = bot ? t('{amount} spent today. Over the cap the bot pauses and you get an alert.', { amount: money(bot.spentToday) }) : t('Over the cap the bot pauses for the day and you get an alert.');
  return h('div', { class: 'bots-cap' }, h('span', { class: 'bots-cap-box' }, h('span', { class: 't-faint' }, '$'), input), h('p', { class: 'bots-hint' }, spent));
}

function chooseAvatar(change) {
  Object.assign(editor.avatar, change);
  editor.touched = true;
  if (editor.id !== null) send(avatarMessage(editor.id, editor.avatar));
  redrawEditor();
}

function appearanceControl() {
  const { avatar: current } = editor;
  const color = current.color || colorOf(current.seed);
  const preview = { id: editor.id || 0, avatarSeed: current.seed, avatarColor: current.color };
  const things = editor.shapes.map((entry) =>
    h('button', { class: 'bots-candidate', type: 'button', 'aria-pressed': String(entry.seed === current.seed), 'aria-label': t('Shape {shape}', { shape: entry.shape }), onclick: () => chooseAvatar({ seed: entry.seed }), html: mascotSvg({ avatarSeed: entry.seed, avatarColor: color }, 'idle', 44) }),
  );
  const swatches = COLORS.map((hex) =>
    h('button', { class: 'bots-swatch', type: 'button', style: `background:${hex}`, 'aria-pressed': String(hex === color), 'aria-label': hex, onclick: () => chooseAvatar({ color: hex }) }),
  );
  const styles = h(
    'div',
    { class: 'segmented', role: 'group', 'aria-label': t('Style') },
    ...AVATAR_STYLES.map((style) => h('button', { type: 'button', disabled: style === 'plush', title: style === 'plush' ? t('Soon') : null, 'aria-pressed': String(current.style === style), onclick: () => chooseAvatar({ style }) }, style === 'plush' ? `${t('Plush')} · ${t('soon')}` : t('Flat'))),
  );
  const moods = h(
    'div',
    { class: 'bots-moods' },
    h('span', { class: 'caps' }, t('Moods')),
    ...MOODS_SHOWN.map((mood) => h('span', { class: 'bots-mood' }, stillMascot(preview, mood, 36), h('span', null, { working: t('working'), waiting: t('waiting you'), failed: t('failed'), asleep: t('asleep') }[mood]))),
  );
  return h('div', { class: 'bots-appearance' }, h('div', { class: 'bots-look' }, h('div', { class: 'bots-candidates' }, things), h('div', { class: 'bots-colors' }, h('div', { class: 'bots-swatches' }, swatches), styles)), moods, h('p', { class: 'bots-credit' }, t('Avatars: bloub (MIT)')));
}

function saveEditor() {
  const { form, id, bot } = editor;
  const found = validateForm(form, store.list, id);
  editor.problem = found ? found.message : '';
  const problem = $('bots-view').querySelector('.bots-problem');
  if (problem) problem.textContent = editor.problem;
  if (found) {
    const control = fieldToFocus($('bots-view'), found.field);
    if (control) control.focus();
    return;
  }
  const off = Boolean(editor.source) && !editor.turnOn;
  const atomic = saveOffCapable(state.version, remote());
  saving = { id, name: form.name.trim(), updatedAt: bot ? bot.updatedAt : 0, known: store.list.map((one) => one.id), touched: editor.touched, avatar: { ...editor.avatar }, pause: off && !atomic };
  send(id === null ? saveBotMessage(form, off && atomic) : updateBotMessage(id, form));
  ask(id === null ? null : id);
}

function connectorsControl() {
  const { form } = editor;
  const title = h('strong', null, t('Connectors'));
  if (!botCanUseConnectors(form.agent)) {
    return h('div', { class: 'bots-connectors' }, h('div', { class: 'bots-connectors-head' }, title), h('p', { class: 'bots-hint bots-connectors-note' }, t('{agent} cannot use connectors yet. Choose Claude, Codex, OpenCode or Kilo for a bot that needs them.', { agent: label(form.agent) })));
  }
  const rows = botConnectorRows(connectorsList(), form.connectors);
  const counts = botConnectorsCount(rows);
  const items = rows.map((row) => {
    const check = connectorCheck(row.id);
    const sub = row.state === 'needsLogin' ? t('needs login') : row.state === 'off' ? t('turned off') : row.state === 'gone' ? t('not connected') : check && check.ok ? t('{count} tools', { count: check.tools }) : t('connected');
    const usable = row.state === 'working' || row.state === 'gone';
    return h(
      'div',
      { class: `bots-connector${row.state === 'needsLogin' ? ' warn' : ''}`, dataset: { id: row.id } },
      connectorTile(row.id, row.name, true),
      h('span', { class: 'bots-connector-text' }, h('strong', null, row.name), h('span', { class: `bots-hint${row.state === 'needsLogin' ? ' t-yellow' : ''}` }, sub)),
      usable || row.on ? toggle(row.on, (on) => { form.connectors = toggleBotConnector(form.connectors, row.id, on); redrawEditor(); }, t('{name} for this bot', { name: row.name })) : null,
    );
  });
  const empty = connectorsLoaded() && !rows.length ? h('p', { class: 'bots-hint bots-connectors-note' }, t('No app is connected yet.')) : null;
  const foot = h('div', { class: 'bots-connectors-foot' }, h('button', { class: 'link-button', type: 'button', onclick: () => actions.openPage(CONNECTORS_TAB) }, `+ ${t('Connect more apps')}`), connectorsLoaded() ? h('span', { class: 'bots-hint' }, t('{on} of {of} on for this bot', { on: counts.on, of: counts.of })) : null);
  return h('div', { class: 'bots-connectors' }, h('div', { class: 'bots-connectors-head' }, title, h('span', { class: 'bots-hint' }, editor.source ? (editor.source.kind === 'template' ? t('suggested by this template') : t('suggested by the draft')) : t('apps this bot can use'))), ...items, empty, foot);
}

function editorScreen() {
  const { bot, form } = editor;
  const shown = { id: bot ? bot.id : 0, avatarSeed: editor.avatar.seed, avatarColor: editor.avatar.color };
  const title = form.name.trim() || (bot ? bot.name : t('New bot'));
  const { source } = editor;
  const sub = bot ? t('Editing bot · {agent}', { agent: label(bot.agent) }) : source ? (source.kind === 'template' ? t('New bot from a template · not saved yet') : t('New bot from your description · not saved yet')) : t('Autonomous agent that runs on a schedule or on demand');
  const cancelTo = bot ? { name: 'history', id: bot.id } : source && source.kind === 'template' ? { name: 'templates' } : { name: 'list' };
  const buttons = [
    bot ? h('button', { class: 'button warn bots-delete', type: 'button', onclick: () => deleteBot(bot) }, svg(ICON_TRASH), h('span', null, t('Delete'))) : null,
    h('button', { class: 'button', type: 'button', onclick: () => go(cancelTo) }, t('Cancel')),
    bot ? runButton(bot) : null,
    h('button', { class: 'button primary', type: 'button', onclick: saveEditor }, source ? t('Save bot') : t('Save')),
  ].filter(Boolean);
  const head = h(
    'header',
    { class: 'bots-head bot-head' },
    h('span', { class: 'bot-avatar', style: 'width:52px;height:52px' }, liveMascot('page', shown, bot ? botMood(bot, now()) : 'idle', 52, true)),
    h('div', { class: 'bots-headline' }, h('h1', { class: 'bots-title', style: `color:${editor.avatar.color || colorOf(editor.avatar.seed)}` }, title), h('div', { class: 'bots-subtitle' }, sub)),
    h('div', { class: 'bots-actions' }, ...buttons),
  );
  const name = h('input', { class: 'field', type: 'text', spellcheck: 'false', value: form.name, 'data-field': 'name', maxlength: String(MAX_BOT_NAME), placeholder: t('Morning triage'), oninput: (event) => { form.name = event.target.value; } });
  const instructions = h('textarea', { class: 'field bots-instructions', 'data-field': 'instructions', spellcheck: 'false', placeholder: t('What should the bot do on each run?'), oninput: (event) => { form.instructions = event.target.value; } }, form.instructions);
  const memory = h('div', { class: 'bots-memory' }, h('div', { class: 'bots-memory-text' }, h('strong', null, t('Memory')), h('span', { class: 'bots-hint' }, t('A notes file the bot reads and updates between runs'))), toggle(form.memory, (on) => { form.memory = on; redrawEditor(); }, t('Memory')));
  const connectors = connectorsControl();
  return [
    head,
    sourceBanner(),
    h('p', { class: 'bots-problem', role: 'alert' }, editor.problem),
    h(
      'div',
      { class: 'bots-form' },
      h(
        'div',
        { class: 'bots-column' },
        field(t('Name'), name),
        field(t('Instructions'), instructions, t('sent as the prompt on every run')),
        memory,
        connectors,
        group(t('Appearance'), appearanceControl(), t('shape and color are picked for you, change them any time')),
      ),
      h(
        'div',
        { class: 'bots-column' },
        group(t('Agent'), agentChips()),
        modelControls(),
        group([t('Project folder'), ...requiredTag()], folderControl()),
        group(t('Autonomy'), autonomyControl()),
        group(t('Triggers'), triggerControl(), source && !editor.turnOn ? t('off until you turn it on') : null),
        group(t('Daily spend cap'), capControl()),
        source ? group(t('Status'), statusControl()) : null,
      ),
    ),
  ];
}

function timeText(at) {
  return new Date(at).toLocaleTimeString(language(), { hour: '2-digit', minute: '2-digit' });
}

function messageNode(bot, message) {
  if (message.author === 'user') return h('div', { class: 'bot-msg user', dataset: { message: String(message.id) } }, h('div', { class: 'bot-bubble' }, message.text));
  const failed = message.status === 'failed';
  return h(
    'div',
    { class: `bot-msg bot${failed ? ' failed' : ''}`, dataset: { message: String(message.id) } },
    stillMascot(bot, failed ? 'failed' : 'idle', 30),
    h(
      'div',
      { class: 'bot-msg-body' },
      h('div', { class: 'bot-msg-head' }, h('strong', { style: `color:${botColor(bot)}` }, bot.name), h('span', { class: 'bots-when' }, timeText(message.at)), message.cost ? h('span', { class: 'bots-when' }, money(message.cost)) : null),
      message.status === 'thinking'
        ? h('div', { class: 'bot-thinking', role: 'status' }, h('span', { class: 'bot-dotpulse' }), h('span', null, t('Thinking…')))
        : h('div', { class: `bot-text${failed ? ' t-red' : ''}` }, message.text),
    ),
  );
}

function thinkingNode(bot) {
  return h('div', { class: 'bot-msg bot thinking', role: 'status' }, liveMascot('chat', bot, 'working', 30), h('div', { class: 'bot-thinking' }, h('span', { class: 'bot-dotpulse' }), h('span', null, t('Thinking…'))));
}

function chatHeader(bot) {
  const cap = bot.dailyCap;
  const spent = h('div', { class: 'bot-spend' }, h('div', { class: 'bot-spend-line' }, h('strong', null, money(bot.spentToday)), cap ? h('span', { class: 'bots-when' }, ` ${t('of {amount} today', { amount: money(cap) })}`) : h('span', { class: 'bots-when' }, ` ${t('today')}`)), cap ? h('span', { class: 'bots-bar' }, h('span', { class: 'bots-bar-fill', style: `width:${capShare(bot.spentToday, cap)}%` })) : null);
  const clear = async () => {
    const sure = await confirm({ title: t('Clear the chat with {name}?', { name: bot.name }), text: t('Its messages are removed. The bot keeps its notes.'), action: t('Clear'), danger: true });
    if (!sure) return;
    send(clearChatMessage(bot.id));
  };
  const buttons = [
    h('span', { class: 'bots-chip static' }, h('span', { class: 'bots-chip-dot', style: `background:${bot.effectiveAutonomy === 'fullAccess' ? 'var(--color-lost)' : 'var(--color-waiting)'}` }), autonomyChip(bot.effectiveAutonomy || bot.autonomy)),
    spent,
    h('button', { class: 'button', type: 'button', onclick: () => go({ name: 'history', id: bot.id }) }, t('History')),
    h('button', { class: 'button', type: 'button', onclick: () => go({ name: 'edit', id: bot.id }) }, t('Edit')),
    h('button', { class: 'link-button', type: 'button', onclick: clear }, t('Clear')),
  ];
  return botHead(bot, botSubtitle(bot), buttons);
}

function sendChat(bot) {
  const box = chat.input;
  const problem = validateSay(box.value);
  if (problem) {
    chat.problem.textContent = problem;
    return;
  }
  chat.problem.textContent = '';
  const text = box.value;
  box.value = '';
  fit(box);
  send(sayMessage(bot.id, text));
  lastChatAsk = Date.now();
  paintChat();
}

function fit(box) {
  box.style.height = 'auto';
  box.style.height = `${Math.min(box.scrollHeight, 160)}px`;
}

function buildChat(bot) {
  const log = h('div', { class: 'bot-log', role: 'log', 'aria-live': 'polite' });
  const input = h('textarea', { class: 'bot-input', rows: '1', spellcheck: 'false', 'aria-label': t('Message {name}', { name: bot.name }), placeholder: t('Message {name}', { name: bot.name }) });
  const problem = h('p', { class: 'bots-problem', role: 'alert' });
  const hint = h('p', { class: 'bots-hint bot-hint', role: 'status' });
  const sendButton = h('button', { class: 'bot-send', type: 'button', 'aria-label': t('Send') }, svg(ICON_ARROW_UP));
  const head = h('div', { class: 'bot-chat-head' });
  const root = h('div', { class: 'bot-chat' }, head, log, h('div', { class: 'bot-composer' }, problem, hint, h('div', { class: 'bot-composer-box' }, input, sendButton)));
  const submit = () => { const current = botById(screen.id); if (current && !input.disabled) sendChat(current); };
  sendButton.addEventListener('click', submit);
  input.addEventListener('input', () => fit(input));
  input.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter' || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    submit();
  });
  return { root, head, log, input, sendButton, hint, problem, signature: '', headSignature: '', fresh: true };
}

function paintChat() {
  const bot = botById(screen.id);
  const host = $('bots-view');
  if (!bot) return;
  if (!chat) {
    chat = buildChat(bot);
    dropMascots('page');
    host.replaceChildren(chat.root);
    painted = `chat:${bot.id}`;
  }
  const messages = store.chats.get(bot.id) || [];
  const headSignature = JSON.stringify([bot, botMood(bot, now()), language()]);
  if (chat.headSignature !== headSignature) {
    chat.headSignature = headSignature;
    dropMascots('page');
    chat.head.replaceChildren(chatHeader(bot));
  }
  const blocked = chatBlocked(bot, messages);
  const logSignature = JSON.stringify([messages, needsYou(bot), bot.waiting, bot.name, language()]);
  if (chat.signature !== logSignature) {
    chat.signature = logSignature;
    const near = chat.log.scrollHeight - chat.log.scrollTop - chat.log.clientHeight < NEAR_BOTTOM_PX;
    dropMascots('chat');
    const shown = thinking(messages) ? messages.slice(0, -1) : messages;
    const empty = !messages.length && !needsYou(bot);
    const nodes = [
      ...(empty ? [h('p', { class: 'bots-note bot-empty' }, t('Say something to {name}. It answers in its own folder.', { name: bot.name }))] : []),
      ...shown.map((message) => messageNode(bot, message)),
      thinking(messages) ? thinkingNode(bot) : null,
      needsYou(bot) ? approval(bot, true) : null,
    ];
    chat.log.replaceChildren(...nodes.filter(Boolean));
    if (near || chat.fresh) chat.log.scrollTop = chat.log.scrollHeight;
    chat.fresh = false;
  }
  chat.input.disabled = blocked;
  chat.sendButton.disabled = blocked;
  chat.hint.textContent = chatHint(bot, messages);
}

function startTemplate(template) {
  go({ name: 'edit', id: null, source: { kind: 'template', template } });
}

function templateCard(template) {
  const mascot = stillMascot({ avatarSeed: template.avatarSeed, avatarColor: template.avatarColor }, 'idle', 46);
  const apps = template.connectors.length ? h('span', { class: 'tpl-apps' }, ...template.connectors.map((id) => connectorTile(id, id, true))) : h('span', { class: 'tpl-no-apps' }, t('No apps needed'));
  return h(
    'article',
    { class: 'tpl-card', dataset: { template: template.id } },
    h('div', { class: 'tpl-card-head' }, h('span', { class: 'tpl-mascot' }, mascot), h('div', { class: 'tpl-card-title' }, h('strong', null, template.name), h('span', null, categoryLabel(template.category)))),
    h('p', { class: 'tpl-desc' }, template.description),
    h('div', { class: 'tpl-tags' }, h('span', { class: 'tpl-tag tpl-when' }, svg(ICON_CLOCK), h('span', null, templateWhen(template.schedule))), h('span', { class: 'tpl-tag tpl-level', dataset: { level: template.autonomy } }, h('span', { class: 'tpl-dot' }), h('span', null, templateAutonomy(template.autonomy)))),
    h('div', { class: 'tpl-foot' }, apps, h('button', { class: 'button tpl-use', type: 'button', onclick: () => startTemplate(template) }, t('Use template'))),
  );
}

function templatesScreen() {
  const all = store.templates;
  const head = h(
    'header',
    { class: 'bots-head' },
    h('div', { class: 'bots-headline' }, h('h1', { class: 'bots-title' }, t('New bot from a template')), h('div', { class: 'bots-subtitle' }, t('Start from a working setup. The bot is created turned off, and you choose its project folder before it can run.'))),
    h(
      'div',
      { class: 'bots-actions' },
      h('button', { class: 'button', type: 'button', onclick: () => go({ name: 'list' }) }, t('Cancel')),
      h('button', { class: 'button', type: 'button', onclick: openDescribe }, ...headIcon(ICON_SPARK, t('Describe it'))),
      h('button', { class: 'button', type: 'button', onclick: () => go({ name: 'edit', id: null }) }, ...headIcon(ICON_PLUS, t('Blank bot'))),
    ),
  );
  if (!store.templatesLoaded) return [head, h('p', { class: 'bots-note' }, t('Loading templates…'))];
  const chips = h('div', { class: 'tpl-filters', role: 'group', 'aria-label': t('Templates') });
  const grid = h('div', { class: 'tpl-grid' });
  const refresh = () => {
    chips.replaceChildren(...categoryCounts(all).map((entry) => h('button', { class: 'tpl-filter', type: 'button', 'aria-pressed': String(entry.category === gallery.category), dataset: { category: entry.category }, onclick: () => { gallery.category = entry.category; refresh(); } }, h('span', null, entry.category === ALL_TEMPLATES ? t('All') : categoryLabel(entry.category)), h('span', { class: 'tpl-count' }, String(entry.count)))));
    const shown = filterTemplates(all, gallery.category, gallery.query);
    grid.replaceChildren(...(shown.length ? shown.map(templateCard) : [h('p', { class: 'bots-note' }, t('No template matches'))]));
  };
  const search = h('label', { class: 'tpl-search' }, svg(ICON_SEARCH), h('input', { type: 'search', spellcheck: 'false', value: gallery.query, placeholder: t('Search {count} templates', { count: all.length }), 'aria-label': t('Search templates'), oninput: (event) => { gallery.query = event.target.value; refresh(); } }));
  refresh();
  return [head, h('div', { class: 'tpl-toolbar' }, chips, search), grid];
}

function paintTemplates() {
  const signature = `templates:${store.templatesLoaded}:${store.templates.length}:${language()}`;
  if (painted === signature) return;
  painted = signature;
  dropMascots('page');
  $('bots-view').replaceChildren(...templatesScreen());
}

function newBotItems() {
  const count = store.templates.length;
  const item = (icon, title, text, act) => h('button', { class: 'menu-item bots-new-item', type: 'button', role: 'menuitem', onclick: () => { closeMenu(); act(); } }, h('span', { class: 'bots-new-icon' }, svg(icon)), h('span', { class: 'bots-new-text' }, h('strong', null, title), h('span', null, text)));
  return [
    item(ICON_TEMPLATE, t('From a template'), count ? t('{count} ready-made bots to start from', { count }) : t('Ready-made bots to start from'), () => go({ name: 'templates' })),
    item(ICON_SPARK, t('Describe it'), t('Say it in one sentence, get a draft'), openDescribe),
    item(ICON_PLUS, t('Blank'), t('Start with an empty editor'), () => go({ name: 'edit', id: null })),
  ];
}

function openNewBotMenu(event) {
  event.stopPropagation();
  const anchor = event.currentTarget;
  const menu = $('menu');
  if (!menu.hidden && menu.classList.contains('bots-new-menu')) {
    closeMenu();
    return;
  }
  openMenu(anchor, newBotItems(), false, () => menu.classList.remove('bots-new-menu'));
  menu.classList.add('bots-new-menu');
  const box = anchor.getBoundingClientRect();
  const frame = floating(menu);
  frame.moveTo(box.right - frame.width, box.bottom + NEW_MENU_GAP);
}

const engineNote = () => h('p', { class: 'describe-engine' }, svg(ICON_NOTICE), h('span', null, t('Each draft uses one call to the chosen agent.')));

const capitalized = (text) => (text ? text.charAt(0).toUpperCase() + text.slice(1) : text);

function describeHead(title, text, closable) {
  return h(
    'div',
    { class: 'describe-head' },
    h('div', { class: 'describe-titles' }, h('h2', { class: 'describe-title' }, title), h('p', { class: 'describe-sub' }, text)),
    closable ? h('button', { class: 'icon-button describe-close', type: 'button', 'aria-label': t('Close'), onclick: closeDescribe }, svg(ICON_CLOSE)) : null,
  );
}

const describeFoot = (note, ...buttons) => h('div', { class: 'describe-foot' }, h('span', { class: 'describe-foot-note' }, note), h('div', { class: 'describe-buttons' }, ...buttons));

const describeIntro = (closable) => describeHead(t('Describe your bot'), t('Octo drafts the name, instructions and schedule. You review it before anything is created.'), closable);

const describeCancel = () => h('button', { class: 'button', type: 'button', onclick: closeDescribe }, t('Cancel'));

const draftButton = (text, act) => h('button', { class: 'button primary', type: 'button', onclick: act }, ...headIcon(ICON_SPARK, text));

function endDescribe() {
  clearTimeout(describeTimer);
  const dialog = $('dialog');
  dialog.removeEventListener('close', onDescribeClose);
  dialog.classList.remove('describe-dialog');
  dropMascots('describe');
  describe = null;
}

function onDescribeClose() {
  if (describe && describe.picking) return;
  endDescribe();
}

function closeDescribe() {
  const dialog = $('dialog');
  endDescribe();
  if (dialog.open) dialog.close();
}

function browseDescribeFolder() {
  const dialog = $('dialog');
  describe.picking = true;
  dialog.classList.remove('describe-dialog');
  pickFolder(describe.folder || currentWhere(), (path) => { describe.folder = path; });
  dialog.addEventListener('close', () => {
    if (!describe) return;
    describe.picking = false;
    dialog.classList.add('describe-dialog');
    paintDescribe();
    dialog.showModal();
  }, { once: true });
}

function runDescribe() {
  describe = describeAsk(describe);
  paintDescribe();
  send(draftFromSentenceMessage(describe.sentence, describe.folder, describe.agent));
  clearTimeout(describeTimer);
  describeTimer = setTimeout(() => {
    describe = describeTimeout(describe);
    if (describe) paintDescribe();
  }, DRAFT_WAIT_MS);
}

function applyDescribe(message) {
  const next = describeReply(describe, message);
  if (next === describe) return false;
  describe = next;
  clearTimeout(describeTimer);
  paintDescribe();
  return true;
}

export const onBotDraft = (message) => applyDescribe(message);

export function onDraftNotice(message) {
  if (message.tone !== 'warn' && message.tone !== 'error') return false;
  return applyDescribe(message);
}

const countText = (sentence) => `${[...sentence].length} / ${MAX_SENTENCE}`;

function describeInput() {
  const kinds = profileKinds(state.overview && state.overview.kinds);
  const counter = h('span', { class: 'describe-count' }, countText(describe.sentence));
  const area = h('textarea', { class: 'describe-area', 'data-focus': '', maxlength: String(MAX_SENTENCE), spellcheck: 'false', 'aria-label': t('Describe what the bot should do, in one sentence'), oninput: (event) => { describe.sentence = event.target.value; counter.textContent = countText(describe.sentence); } }, describe.sentence);
  const examples = [t('Summarize new issues every morning'), t('Check my docs for broken links each night'), t('Draft release notes every Friday'), t('Tell me about new security advisories')];
  const folder = h('input', { class: 'describe-folder-input', type: 'text', spellcheck: 'false', value: describe.folder, maxlength: String(MAX_BOT_FOLDER), placeholder: t('Choose a folder…'), 'aria-label': t('Project folder'), oninput: (event) => { describe.folder = event.target.value; } });
  const agent = h('select', { class: 'field', 'aria-label': t('Agent'), onchange: (event) => { describe.agent = event.target.value; } }, ...kinds.map((kind) => h('option', { value: kind, selected: kind === describe.agent }, label(kind))));
  const problem = h('p', { class: 'bots-problem', role: 'alert' });
  const submit = () => {
    const found = validateSentence(describe.sentence, describe.folder);
    problem.textContent = found ? found.message : '';
    if (found) {
      (found.field === 'sentence' ? area : folder).focus();
      return;
    }
    runDescribe();
  };
  return [
    describeIntro(true),
    h('div', { class: 'describe-field' }, h('span', { class: 'describe-label' }, t('Describe what the bot should do, in one sentence')), h('div', { class: 'describe-box' }, area, counter)),
    h('div', { class: 'describe-field' }, h('span', { class: 'describe-caps' }, t('Examples')), h('div', { class: 'describe-examples' }, ...examples.map((text) => h('button', { class: 'describe-example', type: 'button', onclick: () => { describe.sentence = text; area.value = text; counter.textContent = countText(text); area.focus(); } }, text)))),
    h(
      'div',
      { class: 'describe-pickers' },
      h('div', { class: 'describe-field describe-folder' }, h('span', { class: 'describe-label' }, t('Project folder')), h('div', { class: 'describe-folder-box' }, folder, h('button', { class: 'link-button', type: 'button', onclick: browseDescribeFolder }, t('Browse')))),
      h('div', { class: 'describe-field describe-agent' }, h('span', { class: 'describe-label' }, t('Agent')), agent),
    ),
    problem,
    engineNote(),
    describeFoot(t('Nothing is created until you save the draft.'), describeCancel(), draftButton(t('Draft it'), submit)),
  ];
}

function describeThinking() {
  const host = h('span', { class: 'describe-mascot' });
  dropMascots('describe');
  host.append(liveMascot('describe', { avatarSeed: 'drafting', avatarColor: '#8b5cf6' }, 'working', 36));
  return [
    describeIntro(false),
    h('div', { class: 'describe-box dim' }, h('p', { class: 'describe-readonly' }, describe.sentence)),
    h(
      'div',
      { class: 'describe-working', role: 'status' },
      host,
      h(
        'div',
        { class: 'describe-working-body' },
        h('div', { class: 'describe-working-line' }, h('span', { class: 'bots-glyph describe-spin', dataset: { spin: '1' } }, '⠹'), h('strong', null, t('Drafting your bot…')), h('span', { class: 'describe-hint' }, t('{agent} · usually under 20 s', { agent: label(describe.agent) }))),
        h('span', { class: 'describe-bar', style: 'width:90%' }),
        h('span', { class: 'describe-bar', style: 'width:62%' }),
      ),
    ),
    engineNote(),
    describeFoot(t('Nothing is created until you save the draft.'), describeCancel()),
  ];
}

function instructionsPreview(text) {
  const lines = text.split('\n').map((line) => line.trim()).filter(Boolean);
  const more = lines.length - 2;
  return h('div', { class: 'describe-preview' }, ...lines.slice(0, 2).map((line) => h('p', null, line)), more > 0 ? h('p', { class: 't-faint' }, t('+ {count} more lines', { count: more })) : null);
}

function connectorPills(draft) {
  const rows = botConnectorRows(connectorsList(), draft.connectors).filter((row) => row.on);
  if (!rows.length) return null;
  const states = { working: t('connected'), needsLogin: t('needs login'), off: t('turned off'), gone: t('not connected') };
  return h(
    'div',
    { class: 'describe-field' },
    h('span', { class: 'describe-label' }, t('Connectors')),
    h('div', { class: 'describe-pills' }, ...rows.map((row) => h('span', { class: 'describe-pill', dataset: { id: row.id } }, connectorTile(row.id, row.name, true), h('strong', null, row.name), h('span', { class: row.state === 'working' ? 't-green' : 't-yellow' }, states[row.state] || row.state)))),
  );
}

function describeDraft() {
  const { draft, notes, seed } = describe;
  const folderLine = `${label(draft.agent)} · ${draft.folder}`;
  const kind = h('div', { class: 'describe-pair' },
    h('div', { class: 'describe-field' }, h('span', { class: 'describe-label' }, t('Schedule')), h('div', { class: 'describe-value' }, scheduleLine(draft, scheduleText))),
    h('div', { class: 'describe-field' }, h('span', { class: 'describe-label' }, t('Autonomy')), h('div', { class: 'describe-value tpl-level', dataset: { level: draft.autonomy } }, h('span', { class: 'tpl-dot' }), h('strong', null, templateAutonomy(draft.autonomy)))),
  );
  const noteBox = notes.length ? h('div', { class: 'describe-notes' }, h('span', { class: 'describe-caps' }, t('Notes from the draft')), ...notes.map((note) => h('div', { class: 'describe-note' }, h('span', { class: 'describe-note-mark' }, '!'), h('span', null, hubText(note))))) : null;
  return [
    describeHead(t('Here is the draft'), t('Nothing is created yet. Edit it, or save it as it is.'), true),
    h('div', { class: 'describe-summary' }, stillMascot({ avatarSeed: seed, avatarColor: null }, 'idle', 56), h('div', { class: 'describe-summary-text' }, h('strong', null, draft.name), h('span', null, folderLine))),
    h('div', { class: 'describe-field' }, h('span', { class: 'describe-label' }, t('Instructions')), instructionsPreview(draft.instructions)),
    kind,
    connectorPills(draft),
    noteBox,
    describeFoot(t('Saved turned off. You pick when to start it.'), h('button', { class: 'button', type: 'button', onclick: () => { describe = { ...describe, status: 'input' }; paintDescribe(); } }, t('Try again')), h('button', { class: 'button primary', type: 'button', 'data-focus': '', onclick: editDraft }, t('Edit and save'))),
  ];
}

function describeError() {
  const hint = t('Try again, or make the sentence more specific about what to check and when.');
  const detail = describe.problem ? `${capitalized(hubText(describe.problem))}. ${hint}` : hint;
  return [
    describeIntro(false),
    h('div', { class: 'describe-error', role: 'alert' }, h('span', { class: 'describe-error-mark' }, '×'), h('div', { class: 'describe-error-text' }, h('strong', null, t('Could not draft the bot. Nothing was created.')), h('span', null, detail))),
    h('div', { class: 'describe-box' }, h('p', { class: 'describe-readonly' }, describe.sentence)),
    engineNote(),
    describeFoot(t('Your description is kept.'), describeCancel(), draftButton(t('Try again'), runDescribe)),
  ];
}

function paintDescribe() {
  const dialog = $('dialog');
  const parts = { input: describeInput, thinking: describeThinking, draft: describeDraft, error: describeError }[describe.status]();
  if (describe.status !== 'thinking') dropMascots('describe');
  dialog.replaceChildren(h('div', { class: 'describe' }, ...parts.filter(Boolean)));
  const focus = dialog.querySelector('[data-focus]');
  if (focus) focus.focus();
}

function editDraft() {
  const { draft, notes, seed } = describe;
  closeDescribe();
  go({ name: 'edit', id: null, source: { kind: 'draft', draft, notes, seed } });
}

export function openDescribe() {
  const dialog = $('dialog');
  if (describe) endDescribe();
  const kinds = profileKinds(state.overview && state.overview.kinds);
  describe = { ...newDescribe(currentWhere(), kinds[0] || ''), seed: randomSeed() };
  askConnectors();
  dialog.classList.add('describe-dialog');
  dialog.addEventListener('close', onDescribeClose);
  paintDescribe();
  if (!dialog.open) dialog.showModal();
}

export function renderBots() {
  if (state.active !== BOTS_TAB) return;
  const host = $('bots-view');
  if (remote()) {
    if (painted !== 'remote') {
      painted = 'remote';
      dropMascots('page');
      host.replaceChildren(h('p', { class: 'bots-note' }, t('Bots belong to each computer. Switch back to this computer to change them.')));
    }
    return;
  }
  if (screen.name === 'chat') {
    paintChat();
    return;
  }
  if (screen.name === 'group') {
    paintGroup();
    return;
  }
  if (screen.name === 'templates') {
    paintTemplates();
    return;
  }
  const bot = screen.id === undefined || screen.id === null ? null : botById(screen.id);
  if (screen.name === 'edit') {
    if (!editor) {
      if (painted !== 'loading') {
        painted = 'loading';
        host.replaceChildren(h('p', { class: 'bots-note' }, t('Loading…')));
      }
      return;
    }
    const signature = `edit:${editor.id}:${editor.serial}:${language()}`;
    if (painted === signature) return;
    painted = signature;
    dropMascots('page');
    const scroll = host.scrollTop;
    host.replaceChildren(...editorScreen().filter(Boolean));
    host.scrollTop = scroll;
    return;
  }
  const waiting = bot && screen.name === 'history' ? findAgent(bot.waiting) : null;
  const signature = JSON.stringify([screen, store.listed, store.list, bot, [...openRuns], language(), Math.floor(now() / 15_000), waiting && waiting.activity, channelsSignature()]);
  if (painted === signature) return;
  painted = signature;
  dropMascots('page');
  const scroll = host.scrollTop;
  if (screen.name === 'history') {
    host.replaceChildren(...(bot ? historyScreen(bot) : [h('p', { class: 'bots-note' }, t('Loading…'))]));
  } else {
    host.replaceChildren(...listScreen());
  }
  host.scrollTop = scroll;
}

export function renderBotsNav() {
  const section = $('bots-section');
  const nav = $('bots-nav');
  const head = $('open-bots');
  section.hidden = remote() || !state.overview;
  if (section.hidden) return;
  const bots = store.list;
  const needs = needsCount(bots);
  const signature = JSON.stringify([bots.map((bot) => [bot.id, bot.name, bot.avatarSeed, bot.avatarColor, botMood(bot, now())]), needs, state.active === BOTS_TAB ? screen : null, store.listed, language(), groupsSignature()]);
  if (nav.dataset.signature === signature) return;
  nav.dataset.signature = signature;
  dropMascots('nav');
  head.replaceChildren(h('span', { class: 'caps' }, t('Bots')), h('span', { class: `bots-nav-note${needs ? ' t-yellow' : ''}` }, needs ? t('{count} needs you', { count: needs }) : bots.length || !store.listed ? '' : t('none yet')));
  const rows = bots.map((bot) => {
    const current = state.active === BOTS_TAB && screen.id === bot.id && screen.name !== 'edit' && screen.name !== 'group';
    return h(
      'button',
      { class: `session-row bot-row${current ? ' active' : ''}`, type: 'button', 'aria-current': String(current), dataset: { bot: String(bot.id) }, title: bot.name, onclick: () => openBot(bot.id) },
      avatar('nav', bot, 20, { follow: false }),
      h('span', { class: 'session-name', style: `color:${botColor(bot)}` }, bot.name),
      needsYou(bot) ? h('span', { class: 'bot-badge', role: 'img', 'aria-label': t('Waiting for your approval') }, '1') : null,
    );
  });
  const create = !bots.length && store.listed
    ? [h('button', { class: 'session-row new-session', type: 'button', onclick: () => { actions.openPage(BOTS_TAB); go({ name: 'edit', id: null }); } }, h('span', { class: 'chevron' }, svg(ICON_PLUS)), h('span', { class: 'session-name' }, t('New bot')))]
    : [];
  nav.replaceChildren(...rows, ...create, ...groupsNav());
}

function tick() {
  if (!state.overview || remote()) return;
  tickGroups();
  renderBotsNav();
  if (state.active !== BOTS_TAB) return;
  if (screen.name === 'chat') {
    const messages = store.chats.get(screen.id) || [];
    if (thinking(messages) && Date.now() - lastChatAsk > CHAT_POLL_MS) {
      lastChatAsk = Date.now();
      send(chatMessage(screen.id));
    }
  }
  if (screen.name !== 'edit' && Date.now() - lastAsk > BOTS_REFRESH_MS) ask();
  renderBots();
}

export function botsTab() {
  if (screen.name === 'group' || screen.id === undefined || screen.id === null) return null;
  const bot = store.list.find((one) => one.id === screen.id);
  return bot ? { name: bot.name, sub: t('Bot'), html: mascotSvg(bot, 'idle', 16), key: [bot.id, bot.name, bot.avatarSeed, bot.avatarColor] } : null;
}

export function initBots(botActions) {
  actions = { ...actions, ...botActions };
  initGroups({ bots: botsList, now, onPage: () => state.active === BOTS_TAB, go, openGroup, refresh: () => refreshBots(), repaint: renderBotsNav, stillMascot, liveMascot, dropMascots, botColor });
  $('open-bots').addEventListener('click', () => {
    actions.openPage(BOTS_TAB);
    go({ name: 'list' });
  });
  setInterval(tick, 1000);
}
