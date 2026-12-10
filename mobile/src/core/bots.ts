import { AppState } from 'react-native';

import type { TextTone } from './agents';
import { atLeast } from './chat';
import type { DeviceLink } from './link';
import type { MascotMood } from './mascot';
import { colorOf } from './mascot';
import { canSayGroup, groupSayMessage, readGroup, readGroupChat, readGroups } from './groups';
import { label } from './agents';
import type { AgentKind, BotAutonomy, BotDraftBody, BotMessage, BotRun, BotRunTrigger, BotSchedule, BotView, BridgeMsg, GroupMessage, GroupView, PhoneMsg, TelegramMsg, Template, TemplateCategory, Tone } from './protocol';
import { money } from './spend';
import { Store } from './store';

export type BotsScreen = 'list' | 'history' | 'approval' | 'chat' | 'group' | 'templates';
export type BotsStatus = 'loading' | 'ready' | 'error';
export type BotAction = 'runBot' | 'pauseBot' | 'resumeBot' | 'approveBot' | 'denyBot';

export type BotsState = {
  screen: BotsScreen | null;
  status: BotsStatus;
  bots: BotView[] | null;
  selected: number | null;
  detail: BotView | null;
  chat: BotMessage[] | null;
  sending: boolean;
  groups: GroupView[] | null;
  selectedGroup: number | null;
  groupDetail: GroupView | null;
  groupChat: GroupMessage[] | null;
  telegram: TelegramView | null;
  templates: Template[] | null;
  draft: BotDrafted | null;
  drafting: boolean;
  draftProblem: boolean;
  installing: Install | null;
};

export type BotDrafted = { draft: BotDraftBody; notes: string[] };
export type Install = { draft: BotDraftBody | null; avatarSeed: string; avatarColor: string | null; known: number[]; turnOn: boolean };

export type TelegramView = Omit<TelegramMsg, 'type'>;
export type TelegramChange = { enabled?: boolean; defaultBot?: number };

export type RunLine = {
  mark: string;
  text: string;
  tone: TextTone;
};

type Source = Pick<DeviceLink, 'send' | 'listen' | 'version'>;

const BOTS_SINCE = [0, 2, 63];
const SECOND_MS = 1000;
const MINUTE_MS = 60 * SECOND_MS;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const MINUTES_PER_HOUR = 60;
const WEEKDAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const WORK_WEEK = [1, 2, 3, 4, 5];
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const DAYS_IN_WEEK = 7;
const LOCAL_ID = -1;
const SEED_LENGTH = 8;
const RECENT_FOLDERS = 6;
const SEED_CHARS = 'abcdefghijklmnopqrstuvwxyz0123456789';

export const BOTS_WAIT_MS = 20000;
export const BOTS_POLL_MS = 5000;
export const BOTS_REFRESH_MS = 1000;
export const SAY_WAIT_MS = 120000;
export const RECENT_MS = 10 * MINUTE_MS;
export const CHAT_LIMIT = 50;
export const MAX_SAY_CHARS = 8000;

const INITIAL: BotsState = { screen: null, status: 'loading', bots: null, selected: null, detail: null, chat: null, sending: false, groups: null, selectedGroup: null, groupDetail: null, groupChat: null, telegram: null, templates: null, draft: null, drafting: false, draftProblem: false, installing: null };

export const DESCRIBE_NOTE = 'Each draft uses one call to the chosen agent.';
export const INSTALL_NOTE = 'Created turned off. Turn it on from your bots list.';
export const MAX_SENTENCE = 1000;
export const ALL_TEMPLATES = 'all';
export const DRAFT_WAIT_MS = 90000;
const DRAFT_PROBLEMS: RegExp[] = [
  /^describe the bot /,
  /^the agent (did not answer with a bot description|proposed )/,
  /^another draft is still being written/i,
  /^that template does not exist/,
  /^(give the bot a name|a bot name can have|choose the folder of the bot|that folder path is too long|write what the bot should do|the instructions can have|a bot needs an AI agent|that (model name|effort level|connector name) is not valid|that agent has no effort setting|choose when the bot runs|a bot can have up to|the daily spending cap)/,
];

export function isDraftProblem(text: string, agent: AgentKind | null): boolean {
  return DRAFT_PROBLEMS.some(rule => rule.test(text)) || (agent !== null && text.startsWith(label(agent)));
}

export function botsCapable(version: string | null): boolean {
  return atLeast(version, BOTS_SINCE);
}

export function botAction(type: BotAction, id: number): PhoneMsg {
  return { type, id };
}

export function draftFromTemplateMessage(template: string, folder: string, agent: AgentKind): PhoneMsg {
  return { type: 'draftFromTemplate', template, folder: folder.trim(), agent };
}

export function draftFromSentenceMessage(sentence: string, folder: string, agent: AgentKind): PhoneMsg {
  return { type: 'draftFromSentence', sentence: sentence.trim(), folder: folder.trim(), agent };
}

export function canDescribe(sentence: string, folder: string, drafting: boolean): boolean {
  const length = [...sentence.trim()].length;
  return !drafting && length > 0 && length <= MAX_SENTENCE && folder.trim().length > 0;
}

export function recentFolders(agents: { cwd: string }[]): string[] {
  return [...new Set([...agents].reverse().map(agent => agent.cwd).filter(Boolean))].slice(0, RECENT_FOLDERS);
}

export function readTemplates(message: BridgeMsg): Template[] | null {
  return message.type === 'botTemplates' && Array.isArray(message.templates) ? message.templates : null;
}

export function readDraft(message: BridgeMsg): BotDrafted | null {
  return message.type === 'botDraft' && message.draft ? { draft: message.draft, notes: Array.isArray(message.notes) ? message.notes : [] } : null;
}

export function filterTemplates(templates: Template[], category: TemplateCategory | typeof ALL_TEMPLATES): Template[] {
  return category === ALL_TEMPLATES ? templates : templates.filter(template => template.category === category);
}

function autonomyLine(autonomy: BotAutonomy): string {
  return autonomy === 'askBefore' ? 'asks first' : autonomy === 'fullAccess' ? 'full access' : 'own folder';
}

export function templateLine(template: Pick<Template, 'schedule' | 'autonomy'>): string {
  const when = template.schedule ? scheduleText(template.schedule) : 'manual';
  return `${when} · ${autonomyLine(template.autonomy)}`;
}

export function draftLine(draft: Pick<BotDraftBody, 'triggers' | 'autonomy' | 'connectors'>): string {
  const line = `${triggerText(draft)} · ${autonomyLine(draft.autonomy)}`;
  return draft.connectors && draft.connectors.length ? `${line} · uses ${draft.connectors.join(', ')}` : line;
}

export function afterSaveMessages(id: number, install: Pick<Install, 'avatarSeed' | 'avatarColor'>): PhoneMsg[] {
  return [{ type: 'setBotAvatar', id, seed: install.avatarSeed, color: install.avatarColor }];
}

export function sayMessage(id: number, text: string): PhoneMsg {
  return { type: 'botSay', id, text: text.trim() };
}

const TRIGGER_NAMES: Record<BotRunTrigger, string> = { manual: 'Manual', schedule: 'Schedule', webhook: 'Webhook', telegram: 'Telegram' };

export function startedBy(run: Pick<BotRun, 'trigger'>): string | null {
  return run.trigger && Object.prototype.hasOwnProperty.call(TRIGGER_NAMES, run.trigger) ? TRIGGER_NAMES[run.trigger] : null;
}

export function webhookOffMessage(id: number): PhoneMsg {
  return { type: 'setBotWebhook', id, action: 'off' };
}

export function webhookLine(bot: Pick<BotView, 'webhook'>): { on: boolean; url: string | null; text: string } {
  if (!bot.webhook) return { on: false, url: null, text: 'Off. Turn it on from Octo on the computer.' };
  const url = bot.webhook.url || null;
  return { on: true, url, text: url ? 'On' : 'On, but remote access is off on the computer' };
}

export function checkLine(bot: Pick<BotView, 'check'>): string | null {
  return bot.check ? `${bot.check.command} · stops after ${bot.check.timeoutSecs}s` : null;
}

export function readTelegram(message: BridgeMsg): TelegramView | null {
  if (message.type !== 'telegram' || typeof message.configured !== 'boolean') return null;
  const { type: _type, ...view } = message;
  return { ...view, contacts: Array.isArray(view.contacts) ? view.contacts : [] };
}

export function telegramLine(view: TelegramView | null): { text: string; tone: TextTone } {
  if (!view) return { text: 'Reading Telegram…', tone: 'faint' };
  if (!view.configured) return { text: 'Not set up. Add the bot token in Octo on the computer.', tone: 'muted' };
  const handle = view.username ? `@${view.username}` : 'Telegram';
  if (view.problem) return { text: `${handle}: ${view.problem}`, tone: 'yellow' };
  return { text: `${handle} · ${view.enabled ? 'on' : 'off'}`, tone: view.enabled ? 'green' : 'muted' };
}

export function telegramChange(change: TelegramChange): PhoneMsg {
  const message: Extract<PhoneMsg, { type: 'setTelegram' }> = { type: 'setTelegram' };
  if (change.enabled !== undefined) message.enabled = change.enabled;
  if (change.defaultBot !== undefined) message.defaultBot = change.defaultBot;
  return message;
}

export function readBots(message: BridgeMsg): BotView[] | null {
  return message.type === 'bots' && Array.isArray(message.bots) ? message.bots : null;
}

export function readBot(message: BridgeMsg): BotView | null {
  if (message.type !== 'bot' || typeof message.id !== 'number' || !Array.isArray(message.history)) return null;
  const { type: _type, ...bot } = message;
  return bot;
}

export function readChat(message: BridgeMsg): { id: number; messages: BotMessage[] } | null {
  return message.type === 'botChat' && Array.isArray(message.messages) ? { id: message.id, messages: message.messages } : null;
}

export function failedRun(run: BotRun | null | undefined): boolean {
  return Boolean(run) && (run?.result === 'failed' || run?.result === 'testsFailed');
}

export function pausedBot(bot: BotView, now: number): boolean {
  return !bot.enabled || (typeof bot.pausedUntil === 'number' && bot.pausedUntil > now);
}

export function botMood(bot: BotView, now: number): MascotMood {
  if (bot.running) return 'working';
  if (bot.waiting !== null && bot.waiting !== undefined) return 'waiting';
  if (failedRun(bot.last)) return 'failed';
  if (pausedBot(bot, now)) return 'asleep';
  const last = bot.last;
  if (last && (last.result === 'done' || last.result === 'passed') && now - (last.ended || last.at) <= RECENT_MS) return 'responded';
  return 'idle';
}

export function nameColor(bot: Pick<BotView, 'id' | 'avatarSeed' | 'avatarColor'>): string {
  return bot.avatarColor || colorOf(bot.avatarSeed || `bot-${bot.id}`);
}

export function needsApproval(bots: BotView[] | null): BotView[] {
  return (bots || []).filter(bot => bot.waiting !== null && bot.waiting !== undefined);
}

export function spentTotal(bots: BotView[]): number {
  return bots.reduce((total, bot) => total + (bot.spentToday || 0), 0);
}

export function entryLine(bots: BotView[] | null): string {
  if (!bots) return 'Agents that work on their own';
  const needs = needsApproval(bots).length;
  if (needs) return `${needs} ${needs === 1 ? 'needs' : 'need'} approval`;
  return bots.length ? `${bots.length} ${bots.length === 1 ? 'bot' : 'bots'}` : 'No bots yet';
}

export function durationText(ms: number | null | undefined): string {
  const total = Math.max(0, Math.round((ms || 0) / SECOND_MS));
  if (total < 60) return `${total}s`;
  const minutes = Math.floor(total / 60);
  if (minutes < MINUTES_PER_HOUR) return `${minutes}m ${String(total % 60).padStart(2, '0')}s`;
  return `${Math.floor(minutes / MINUTES_PER_HOUR)}h ${String(minutes % MINUTES_PER_HOUR).padStart(2, '0')}m`;
}

export function costText(run: Pick<BotRun, 'cost' | 'unpriced'>): string {
  if (run.unpriced && !run.cost) return 'no price';
  return money(run.cost || 0);
}

function clock(minutes: number): string {
  return `${String(Math.floor(minutes / MINUTES_PER_HOUR)).padStart(2, '0')}:${String(minutes % MINUTES_PER_HOUR).padStart(2, '0')}`;
}

function clockOf(date: Date): string {
  return clock(date.getHours() * MINUTES_PER_HOUR + date.getMinutes());
}

function startOfDay(ms: number): number {
  const date = new Date(ms);
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

function daysAway(at: number, now: number): number {
  return Math.round((startOfDay(at) - startOfDay(now)) / DAY_MS);
}

export function whenText(at: number, now: number): string {
  const date = new Date(at);
  const away = daysAway(at, now);
  if (away === 0) return `Today ${clockOf(date)}`;
  if (away === -1) return `Yesterday ${clockOf(date)}`;
  if (away < 0 && away > -DAYS_IN_WEEK) return `${WEEKDAYS[date.getDay()]} ${clockOf(date)}`;
  return `${MONTHS[date.getMonth()]} ${date.getDate()}`;
}

function scheduleText(schedule: BotSchedule): string {
  if (schedule.kind === 'daily') return `daily ${clock(schedule.at)}`;
  if (schedule.kind === 'every') return `every ${schedule.hours}h`;
  const days = [...schedule.days].sort((a, b) => a - b);
  const work = days.length === WORK_WEEK.length && days.every((day, at) => day === WORK_WEEK[at]);
  return `${work ? 'weekdays' : days.map(day => WEEKDAYS[day]).join(', ')} ${clock(schedule.at)}`;
}

export function triggerText(bot: Pick<BotView, 'triggers'>): string {
  const [first, ...more] = bot.triggers.schedules;
  if (!first) return 'manual only';
  return more.length ? `${scheduleText(first)} +${more.length}` : scheduleText(first);
}

export function nextText(bot: BotView, now: number): string | null {
  if (typeof bot.nextDue !== 'number' || !bot.triggers.schedules.length) return null;
  return daysAway(bot.nextDue, now) === 0 ? `next ${clockOf(new Date(bot.nextDue))}` : `next ${WEEKDAYS[new Date(bot.nextDue).getDay()]}`;
}

export function scheduleLine(bot: BotView, now: number): string {
  const next = nextText(bot, now);
  return next ? `${triggerText(bot)} · ${next}` : triggerText(bot);
}

export function runLine(run: BotRun): RunLine {
  const first = run.summary.split('\n')[0].trim();
  switch (run.result) {
    case 'running':
      return { mark: '…', text: 'Running', tone: 'link' };
    case 'done':
    case 'passed':
      return { mark: '✓', text: first || run.note || 'Done', tone: 'green' };
    case 'failed':
    case 'testsFailed':
      return { mark: '×', text: run.note ? `Failed: ${run.note}` : 'Failed', tone: 'red' };
    case 'skippedCap':
      return { mark: '!', text: 'Skipped: over the daily cap', tone: 'yellow' };
    case 'skippedRunning':
      return { mark: '!', text: 'Skipped: still running', tone: 'yellow' };
    case 'skippedCheck':
      return { mark: '!', text: 'Skipped: nothing new', tone: 'yellow' };
  }
}

export function botLine(bot: BotView, now: number): RunLine {
  if (bot.waiting !== null && bot.waiting !== undefined) return { mark: '‖', text: 'Waiting for your approval', tone: 'yellow' };
  if (bot.running) return { mark: '…', text: 'Running', tone: 'link' };
  if (typeof bot.pausedUntil === 'number' && bot.pausedUntil > now) return { mark: '!', text: bot.dailyCap ? `Paused: over the ${money(bot.dailyCap)} daily cap` : 'Paused', tone: 'yellow' };
  if (!bot.enabled) return { mark: '!', text: 'Paused', tone: 'muted' };
  return bot.last ? runLine(bot.last) : { mark: '', text: 'Has not run yet', tone: 'faint' };
}

export function runCounts(history: BotRun[]): { runs: number; done: number; failed: number } {
  return {
    runs: history.length,
    done: history.filter(run => run.result === 'done' || run.result === 'passed').length,
    failed: history.filter(failedRun).length,
  };
}

export function capLine(bot: BotView): string | null {
  return bot.dailyCap ? `${money(bot.spentToday)} of ${money(bot.dailyCap)} today` : null;
}

export function autonomyText(bot: BotView): string {
  return { folderOnly: 'Folder only', askBefore: 'Ask before acting', fullAccess: 'Full access' }[bot.effectiveAutonomy];
}

export function thinkingIn(messages: BotMessage[] | null): boolean {
  return Boolean(messages) && (messages || []).some(message => message.status === 'thinking');
}

export function canSay(messages: BotMessage[] | null, sending: boolean, text: string): boolean {
  const trimmed = text.trim();
  return Boolean(trimmed) && trimmed.length <= MAX_SAY_CHARS && !sending && !thinkingIn(messages);
}

function isForeground(state: string | null | undefined): boolean {
  return state !== 'background' && state !== 'inactive';
}

export class BotsFeed {
  readonly store = new Store<BotsState>(INITIAL);
  private waiter: ReturnType<typeof setTimeout> | null = null;
  private sayer: ReturnType<typeof setTimeout> | null = null;
  private refresher: ReturnType<typeof setTimeout> | null = null;
  private drafter: ReturnType<typeof setTimeout> | null = null;
  private draftAgent: AgentKind | null = null;
  private poller: ReturnType<typeof setInterval> | null = null;
  private readonly unlisten: () => void;
  private readonly appState: { remove(): void };
  private foreground = isForeground(AppState.currentState);

  constructor(private readonly link: Source) {
    this.unlisten = link.listen(message => this.hear(message));
    this.appState = AppState.addEventListener('change', state => this.follow(state));
  }

  capable(): boolean {
    return botsCapable(this.link.version);
  }

  prefetch(): void {
    if (this.capable()) this.link.send({ type: 'bots' });
  }

  open(screen: BotsScreen = 'list', id: number | null = null): void {
    if (!this.capable()) return;
    const state = this.store.get();
    const same = id !== null && id === state.selected;
    this.store.patch({ screen, selected: id, detail: same ? state.detail : null, chat: same ? state.chat : null, sending: same ? state.sending : false, selectedGroup: null, groupDetail: null, groupChat: null, status: state.bots ? 'ready' : 'loading' });
    this.request();
    this.startPolling();
    if (!state.bots) this.startWaiting();
  }

  openGroup(id: number): void {
    if (!this.capable()) return;
    const state = this.store.get();
    const same = id === state.selectedGroup;
    this.store.patch({ screen: 'group', selected: null, detail: null, chat: null, selectedGroup: id, groupDetail: same ? state.groupDetail : null, groupChat: same ? state.groupChat : null, sending: same ? state.sending : false, status: state.bots ? 'ready' : 'loading' });
    this.request();
    this.startPolling();
    if (!state.bots) this.startWaiting();
  }

  pick(id: number, screen: BotsScreen): void {
    this.open(screen, id);
  }

  show(screen: BotsScreen): void {
    const { selected } = this.store.get();
    this.open(screen, selected);
  }

  back(): void {
    const { screen } = this.store.get();
    if (screen === 'history' || screen === 'approval' || screen === 'chat' || screen === 'group' || screen === 'templates') this.open('list');
    else this.close();
  }

  close(): void {
    this.store.patch({ screen: null, selected: null, detail: null, chat: null, sending: false, selectedGroup: null, groupDetail: null, groupChat: null });
    this.clearWaiter();
    this.clearSayer();
    this.clearRefresher();
    this.stopPolling();
  }

  retry(): void {
    this.store.patch({ status: 'loading' });
    this.request();
    this.startWaiting();
  }

  act(type: BotAction, id: number): void {
    this.link.send(botAction(type, id));
    this.clearRefresher();
    this.refresher = setTimeout(() => this.request(), BOTS_REFRESH_MS);
  }

  turnWebhookOff(id: number): void {
    this.link.send(webhookOffMessage(id));
    this.clearRefresher();
    this.refresher = setTimeout(() => this.request(), BOTS_REFRESH_MS);
  }

  openTemplates(): void {
    if (!this.capable()) return;
    this.open('templates');
    this.link.send({ type: 'botTemplates' });
  }

  install(template: Template, folder: string, agent: AgentKind): void {
    this.draftAgent = agent;
    this.link.send(draftFromTemplateMessage(template.id, folder, agent));
    this.store.patch({ drafting: true, draftProblem: false, installing: { draft: null, avatarSeed: template.avatarSeed, avatarColor: template.avatarColor, known: [], turnOn: false } });
    this.startDraftWait();
  }

  describe(sentence: string, folder: string, agent: AgentKind): void {
    this.draftAgent = agent;
    this.link.send(draftFromSentenceMessage(sentence, folder, agent));
    this.store.patch({ drafting: true, draft: null, draftProblem: false, installing: null });
    this.startDraftWait();
  }

  saveDraft(): void {
    const { draft, bots } = this.store.get();
    if (!draft) return;
    const seed = Array.from({ length: SEED_LENGTH }, () => SEED_CHARS[Math.floor(Math.random() * SEED_CHARS.length)]).join('');
    this.save(draft.draft, seed, null, bots);
    this.store.patch({ draft: null });
  }

  clearDraft(): void {
    this.clearDrafter();
    this.store.patch({ draft: null, drafting: false, draftProblem: false, installing: null });
  }

  setTelegram(change: TelegramChange): void {
    this.link.send(telegramChange(change));
  }

  say(text: string): boolean {
    const state = this.store.get();
    if (state.selected === null || !canSay(state.chat, state.sending, text)) return false;
    this.link.send(sayMessage(state.selected, text));
    const mine: BotMessage = { id: LOCAL_ID, at: Date.now(), author: 'user', text: text.trim(), status: 'done' };
    this.store.patch({ chat: [...(state.chat || []), mine], sending: true });
    this.clearSayer();
    this.sayer = setTimeout(() => this.store.patch({ sending: false }), SAY_WAIT_MS);
    return true;
  }

  sayGroup(text: string): boolean {
    const state = this.store.get();
    if (state.selectedGroup === null || !canSayGroup(state.sending, text, MAX_SAY_CHARS)) return false;
    this.link.send(groupSayMessage(state.selectedGroup, text));
    const mine: GroupMessage = { id: LOCAL_ID, at: Date.now(), author: 'user', text: text.trim(), status: 'done' };
    this.store.patch({ groupChat: [...(state.groupChat || []), mine], sending: true });
    this.clearSayer();
    this.sayer = setTimeout(() => this.store.patch({ sending: false }), SAY_WAIT_MS);
    return true;
  }

  clearGroupChat(): void {
    const { selectedGroup } = this.store.get();
    if (selectedGroup !== null) this.link.send({ type: 'groupChatClear', id: selectedGroup });
  }

  clearChat(): void {
    const { selected } = this.store.get();
    if (selected !== null) this.link.send({ type: 'botChatClear', id: selected });
  }

  dispose(): void {
    this.unlisten();
    this.appState.remove();
    this.clearWaiter();
    this.clearSayer();
    this.clearRefresher();
    this.clearDrafter();
    this.stopPolling();
  }

  private request(): void {
    const { screen, selected, selectedGroup } = this.store.get();
    if (screen === null || !this.capable()) return;
    this.link.send({ type: 'bots' });
    if (screen === 'list' || screen === 'group') this.link.send({ type: 'groups' });
    if (screen === 'list') this.link.send({ type: 'telegram' });
    if (screen === 'group' && selectedGroup !== null) {
      this.link.send({ type: 'group', id: selectedGroup, limit: CHAT_LIMIT });
      return;
    }
    if (selected === null) return;
    this.link.send({ type: 'bot', id: selected });
    if (screen === 'chat') this.link.send({ type: 'botChat', id: selected, limit: CHAT_LIMIT });
  }

  private save(draft: BotDraftBody, avatarSeed: string, avatarColor: string | null, bots: BotView[] | null): void {
    const install: Install = { draft, avatarSeed, avatarColor, known: (bots || []).map(bot => bot.id), turnOn: false };
    this.store.patch({ installing: install });
    this.link.send({ type: 'saveBot', bot: draft, off: !install.turnOn });
  }

  private hearDraft(message: BridgeMsg): boolean {
    const templates = readTemplates(message);
    if (templates) {
      this.store.patch({ templates });
      return true;
    }
    const drafted = readDraft(message);
    if (!drafted) return false;
    this.clearDrafter();
    const { installing, bots } = this.store.get();
    if (installing && !installing.draft) {
      this.save(drafted.draft, installing.avatarSeed, installing.avatarColor, bots);
      this.store.patch({ drafting: false });
      return true;
    }
    this.store.patch({ draft: drafted, drafting: false });
    return true;
  }

  private hearSaved(message: BridgeMsg): void {
    const { installing } = this.store.get();
    if (!installing || !installing.draft || message.type !== 'bot' || installing.known.includes(message.id) || message.name !== installing.draft.name) return;
    for (const follow of afterSaveMessages(message.id, installing)) this.link.send(follow);
    this.store.patch({ installing: null });
    this.link.send({ type: 'bots' });
  }

  private hear(message: BridgeMsg): void {
    if (message.type === 'notice' && (message.tone === 'error' || message.tone === 'warn')) {
      const { drafting, installing } = this.store.get();
      if (drafting && isDraftProblem(message.text, this.draftAgent)) {
        this.clearDrafter();
        this.store.patch({ drafting: false, draftProblem: true, installing: null });
        return;
      }
      if (installing && installing.draft) this.store.patch({ installing: null });
      this.onProblem(message.tone);
      return;
    }
    if (this.hearDraft(message)) return;
    this.hearSaved(message);
    const bots = readBots(message);
    if (bots) {
      this.clearWaiter();
      this.store.patch({ bots, status: 'ready' });
      return;
    }
    const bot = readBot(message);
    if (bot) {
      const state = this.store.get();
      const listed = state.bots ? state.bots.map(item => (item.id === bot.id ? bot : item)) : state.bots;
      this.store.patch({ bots: listed, detail: bot.id === state.selected ? bot : state.detail });
      return;
    }
    const telegram = readTelegram(message);
    if (telegram) {
      this.store.patch({ telegram });
      return;
    }
    const groups = readGroups(message);
    if (groups) {
      this.store.patch({ groups });
      return;
    }
    const group = readGroup(message);
    if (group) {
      const state = this.store.get();
      this.store.patch({ groups: state.groups ? state.groups.map(item => (item.id === group.id ? group : item)) : state.groups, groupDetail: group.id === state.selectedGroup ? group : state.groupDetail });
      return;
    }
    const groupChat = readGroupChat(message);
    if (groupChat) {
      if (groupChat.id === this.store.get().selectedGroup) {
        this.clearSayer();
        this.store.patch({ groupChat: groupChat.messages, sending: false });
      }
      return;
    }
    const chat = readChat(message);
    if (chat && chat.id === this.store.get().selected) {
      this.clearSayer();
      this.store.patch({ chat: chat.messages, sending: false });
    }
  }

  private onProblem(tone: Tone): void {
    const state = this.store.get();
    if (tone === 'error' && state.screen !== null && state.status === 'loading') {
      this.fail();
      return;
    }
    if (state.sending) {
      this.clearSayer();
      this.store.patch({ sending: false });
      this.request();
    }
  }

  private fail(): void {
    this.clearWaiter();
    const state = this.store.get();
    if (state.screen !== null && state.status === 'loading') this.store.patch({ status: 'error' });
  }

  private startWaiting(): void {
    this.clearWaiter();
    this.waiter = setTimeout(() => this.fail(), BOTS_WAIT_MS);
  }

  private follow(state: string): void {
    this.foreground = isForeground(state);
    if (!this.foreground) {
      this.stopPolling();
      return;
    }
    if (this.store.get().screen === null) return;
    this.request();
    this.startPolling();
  }

  private startPolling(): void {
    if (!this.poller && this.foreground) this.poller = setInterval(() => this.request(), BOTS_POLL_MS);
  }

  private stopPolling(): void {
    if (this.poller) clearInterval(this.poller);
    this.poller = null;
  }

  private startDraftWait(): void {
    this.clearDrafter();
    this.drafter = setTimeout(() => this.store.patch({ drafting: false, draftProblem: true, installing: null }), DRAFT_WAIT_MS);
  }

  private clearDrafter(): void {
    if (this.drafter) clearTimeout(this.drafter);
    this.drafter = null;
  }

  private clearWaiter(): void {
    if (this.waiter) clearTimeout(this.waiter);
    this.waiter = null;
  }

  private clearSayer(): void {
    if (this.sayer) clearTimeout(this.sayer);
    this.sayer = null;
  }

  private clearRefresher(): void {
    if (this.refresher) clearTimeout(this.refresher);
    this.refresher = null;
  }
}
