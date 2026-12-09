import { label, versionAtLeast } from './format.js';
import { hubText, t } from './i18n.js';
import { MAX_EVERY_HOURS, WEEK_ORDER, emptyForm as emptyScheduleForm, formOf as scheduleFormOf, parseTime, resultText, resultTone, scheduleOf, weekdayName, whenText } from './routines.js';
import { takesEffort } from './profiles.js';

export const BOTS_TAB = 'bots';
export const MAX_BOTS = 50;
export const MAX_BOT_NAME = 60;
export const MAX_BOT_FOLDER = 1024;
export const MAX_BOT_INSTRUCTIONS_BYTES = 32 * 1024;
export const MAX_BOT_SCHEDULES = 8;
export const MAX_BOT_HISTORY = 20;
export const MAX_CHAT_MESSAGE = 8000;
export const CHAT_PAGE = 50;
export const BOTS_REFRESH_MS = 30_000;
export const CHAT_POLL_MS = 4_000;
export const RECENT_RUN_MS = 10 * 60_000;
export const MICRO_PER_DOLLAR = 1_000_000;
export const AUTONOMY_LEVELS = ['folderOnly', 'askBefore', 'fullAccess'];
export const AVATAR_STYLES = ['flat', 'plush'];
export const CANDIDATES = 12;
export const MOODS_SHOWN = ['working', 'waiting', 'failed', 'asleep'];
export const DEFAULT_CHECK_TIMEOUT = 60;
export const MAX_CHECK_TIMEOUT = 600;
export const MAX_CHECK_COMMAND = 1024;
export const MAX_SENTENCE = 1000;
export const DRAFT_WAIT_MS = 90_000;
export const TEMPLATE_CATEGORIES = ['engineering', 'ops', 'research', 'personal'];
export const ALL_TEMPLATES = 'all';

const CAP_DIGITS = 6;
const MAX_CAP_WHOLE_DIGITS = 9;
const CAP = new RegExp(`^\\$?(\\d*)(?:\\.(\\d{0,${CAP_DIGITS}}))?$`);
const FAILED = ['testsFailed', 'failed'];
const GOOD = ['done', 'passed'];
const SKIPPED = ['skippedRunning', 'skippedCap', 'skippedCheck'];
const DAY_MS = 86_400_000;
const encoder = new TextEncoder();

export const botsOf = (message) => (message && Array.isArray(message.bots) ? message.bots.filter(Boolean) : []);

export const needsYou = (bot) => bot.waiting !== null && bot.waiting !== undefined;

export const needsCount = (bots) => bots.filter(needsYou).length;

export const isPaused = (bot) => !bot.enabled || Boolean(bot.pausedUntil);

export function botMood(bot, now) {
  if (needsYou(bot)) return 'waiting';
  if (bot.running) return 'working';
  if (isPaused(bot)) return 'asleep';
  const last = bot.last;
  if (!last) return 'idle';
  if (FAILED.includes(last.result)) return 'failed';
  if (GOOD.includes(last.result) && now - (last.ended || last.at) <= RECENT_RUN_MS) return 'responded';
  return 'idle';
}

export function statusColor(mood) {
  if (mood === 'waiting') return 'var(--color-waiting)';
  if (mood === 'working') return 'var(--color-working)';
  if (mood === 'failed') return 'var(--color-lost)';
  if (mood === 'asleep') return 'var(--color-text-faint)';
  return 'var(--color-done)';
}

export function autonomyText(level) {
  if (level === 'askBefore') return t('Ask before acting');
  if (level === 'fullAccess') return t('Full access');
  return t('Own folder only');
}

export function autonomyChip(level) {
  if (level === 'askBefore') return t('Ask first');
  if (level === 'fullAccess') return t('Full access');
  return t('Own folder');
}

export function autonomyHint(level) {
  if (level === 'askBefore') return t('Each risky action shows up in the app and on your phone for a one-tap approval.');
  if (level === 'fullAccess') return t('Runs commands and edits files without asking. Use with care.');
  return t('Reads and writes inside the project folder and nowhere else. It may ask before running commands.');
}

export const confinementWarning = (bot) => (bot.effectiveAutonomy && bot.effectiveAutonomy !== bot.autonomy ? t('This agent cannot be kept inside its folder, so it asks before acting instead.') : '');

export function parseCap(text) {
  const typed = String(text).trim();
  if (!typed) return { micros: null };
  const found = CAP.exec(typed);
  if (!found || (!found[1] && !found[2]) || found[1].length > MAX_CAP_WHOLE_DIGITS) return { error: t('Enter the cap in dollars, for example 5 or 2.50') };
  const whole = found[1] ? Number(found[1]) : 0;
  const fraction = found[2] ? Number(found[2].padEnd(CAP_DIGITS, '0')) : 0;
  const micros = whole * MICRO_PER_DOLLAR + fraction;
  return micros > 0 ? { micros } : { error: t('The daily cap must be more than zero') };
}

export function capText(micros) {
  if (micros === null || micros === undefined) return '';
  const fraction = String(micros % MICRO_PER_DOLLAR).padStart(CAP_DIGITS, '0').replace(/0+$/, '').padEnd(2, '0');
  return `${Math.floor(micros / MICRO_PER_DOLLAR)}.${fraction}`;
}

export const capShare = (spent, cap) => (cap ? Math.min(100, Math.round((100 * spent) / cap)) : 0);

export const scheduleEntry = (schedule) => {
  const { kind, time, days, hours } = scheduleFormOf({ agent: '', folder: '', name: '', instruction: '', schedule, missed: 'skip' });
  return { kind, time, days, hours };
};

export const newScheduleEntry = () => {
  const { kind, time, days, hours } = emptyScheduleForm('');
  return { kind, time, days, hours };
};

export function emptyForm(agent, folder = '') {
  return {
    name: '',
    instructions: '',
    agent,
    model: '',
    effort: '',
    folder,
    memory: true,
    autonomy: 'folderOnly',
    scheduled: false,
    manual: true,
    schedules: [newScheduleEntry()],
    connectors: [],
    cap: '',
    missed: 'skip',
    checkCommand: '',
    checkTimeout: String(DEFAULT_CHECK_TIMEOUT),
  };
}

export function formOf(bot) {
  const schedules = bot.triggers.schedules.map(scheduleEntry);
  return {
    name: bot.name,
    instructions: bot.instructions,
    agent: bot.agent,
    model: bot.model || '',
    effort: bot.effort || '',
    folder: bot.folder,
    memory: bot.memory,
    autonomy: bot.autonomy,
    scheduled: schedules.length > 0,
    manual: bot.triggers.manual,
    schedules: schedules.length ? schedules : [newScheduleEntry()],
    connectors: [...(bot.connectors || [])],
    cap: capText(bot.dailyCap),
    missed: bot.missed,
    checkCommand: bot.check ? bot.check.command : '',
    checkTimeout: String(bot.check ? bot.check.timeoutSecs : DEFAULT_CHECK_TIMEOUT),
  };
}

export function draftOf(form) {
  return {
    name: form.name.trim(),
    instructions: form.instructions.trim(),
    agent: form.agent,
    model: form.model.trim() || null,
    effort: takesEffort(form.agent) ? form.effort.trim() || null : null,
    folder: form.folder.trim(),
    memory: form.memory,
    autonomy: form.autonomy,
    triggers: form.scheduled ? { manual: form.manual, schedules: form.schedules.map(scheduleOf) } : { manual: true, schedules: [] },
    connectors: [...form.connectors],
    dailyCap: parseCap(form.cap).micros ?? null,
    missed: form.missed,
    check: checkOf(form),
  };
}

export function checkOf(form) {
  const command = form.checkCommand.trim();
  return command ? { command, timeoutSecs: Number(form.checkTimeout) } : null;
}

export function checkProblem(form) {
  const command = form.checkCommand.trim();
  if (!command) return null;
  if ([...command].length > MAX_CHECK_COMMAND) return { field: 'check', message: t('The check command can have up to {max} characters', { max: MAX_CHECK_COMMAND }) };
  const timeout = Number(form.checkTimeout);
  if (!/^\d+$/.test(String(form.checkTimeout).trim()) || timeout < 1 || timeout > MAX_CHECK_TIMEOUT) return { field: 'check-timeout', message: t('The check timeout is 1 to {max} seconds', { max: MAX_CHECK_TIMEOUT }) };
  return null;
}

function scheduleProblem(entry, index) {
  if (entry.kind === 'every') {
    const hours = Number(entry.hours);
    if (!Number.isInteger(hours) || hours < 1 || hours > MAX_EVERY_HOURS) return { field: `hours-${index}`, message: t('Repeat every 1 to {max} hours', { max: MAX_EVERY_HOURS }) };
    return null;
  }
  if (parseTime(entry.time) === null) return { field: `time-${index}`, message: t('Enter the time as HH:MM') };
  if (entry.kind === 'weekdays' && !entry.days.length) return { field: `days-${index}`, message: t('Choose at least one day') };
  return null;
}

export function validateForm(form, bots = [], editing = null) {
  const name = form.name.trim();
  if (!name) return { field: 'name', message: t('Give the bot a name') };
  if ([...name].length > MAX_BOT_NAME) return { field: 'name', message: t('A bot name can have up to {max} characters', { max: MAX_BOT_NAME }) };
  if (bots.some((bot) => bot.id !== editing && bot.name.toLowerCase() === name.toLowerCase())) return { field: 'name', message: t('There is already a bot with that name') };
  if (editing === null && bots.length >= MAX_BOTS) return { field: 'name', message: t('Too many bots; delete some first') };
  if (!form.agent) return { field: 'agent', message: t('Choose an agent') };
  const instructions = form.instructions.trim();
  if (!instructions) return { field: 'instructions', message: t('Write what the bot should do') };
  if (encoder.encode(instructions).length > MAX_BOT_INSTRUCTIONS_BYTES) return { field: 'instructions', message: t('The instructions can have up to {max} characters', { max: MAX_BOT_INSTRUCTIONS_BYTES }) };
  const folder = form.folder.trim();
  if (!folder) return { field: 'folder', message: t('Choose the folder of the bot') };
  if ([...folder].length > MAX_BOT_FOLDER) return { field: 'folder', message: t('That folder path is too long') };
  if (form.scheduled) {
    if (!form.schedules.length) return { field: 'schedule', message: t('Add a schedule or choose Manual') };
    if (form.schedules.length > MAX_BOT_SCHEDULES) return { field: 'schedule', message: t('A bot can have up to {max} schedules', { max: MAX_BOT_SCHEDULES }) };
    for (const [index, entry] of form.schedules.entries()) {
      const found = scheduleProblem(entry, index);
      if (found) return found;
    }
  }
  const cap = parseCap(form.cap);
  if (cap.error) return { field: 'cap', message: cap.error };
  return checkProblem(form);
}

export const SAVE_OFF_SINCE = '0.2.63';
export const saveOffCapable = (version, remote) => !remote || versionAtLeast(version, SAVE_OFF_SINCE);
export const saveBotMessage = (form, off = false) => ({ type: 'saveBot', bot: draftOf(form), off });
export const updateBotMessage = (id, form) => ({ type: 'updateBot', id, bot: draftOf(form) });
export const deleteBotMessage = (id) => ({ type: 'deleteBot', id });
export const runBotMessage = (id) => ({ type: 'runBot', id });
export const pauseBotMessage = (id) => ({ type: 'pauseBot', id });
export const resumeBotMessage = (id) => ({ type: 'resumeBot', id });
export const approveBotMessage = (id) => ({ type: 'approveBot', id });
export const denyBotMessage = (id) => ({ type: 'denyBot', id });
export const webhookMessage = (id, action) => ({ type: 'setBotWebhook', id, action });
export const botsMessage = () => ({ type: 'bots' });
export const botMessage = (id) => ({ type: 'bot', id });
export const chatMessage = (id) => ({ type: 'botChat', id, limit: CHAT_PAGE });
export const sayMessage = (id, text) => ({ type: 'botSay', id, text: text.trim() });
export const clearChatMessage = (id) => ({ type: 'botChatClear', id });

export function avatarMessage(id, avatar) {
  return { type: 'setBotAvatar', id, seed: avatar.seed, color: avatar.color || null, style: avatar.style };
}

export function validateSay(text) {
  const typed = text.trim();
  if (!typed) return t('Write a message for the bot');
  if ([...typed].length > MAX_CHAT_MESSAGE) return t('A message can have up to {max} characters', { max: MAX_CHAT_MESSAGE });
  return '';
}

export function mergeChat(known, incoming) {
  if (!incoming.length) return [];
  const byId = new Map(known.map((message) => [message.id, message]));
  for (const message of incoming) byId.set(message.id, message);
  return [...byId.values()].sort((a, b) => a.id - b.id).slice(-CHAT_PAGE * 2);
}

export const thinking = (messages) => {
  const last = messages[messages.length - 1];
  return Boolean(last) && last.author === 'bot' && last.status === 'thinking';
};

export const chatBlocked = (bot, messages) => thinking(messages) || needsYou(bot) || isPaused(bot);

export function chatHint(bot, messages) {
  if (needsYou(bot)) return t('Approve or deny what the bot asked first');
  if (isPaused(bot)) return t('This bot is paused. Resume it to talk to it');
  if (thinking(messages)) return t('Thinking…');
  return '';
}

export function lastLine(bot, now) {
  const last = bot.last;
  const when = last ? whenText(last.at, now) : '';
  if (needsYou(bot)) return { glyph: '‖', tone: 'waiting', text: t('Waiting for your approval'), when };
  if (bot.running) return { glyph: '⠋', tone: 'busy', text: t('Running…'), when, spin: true };
  if (bot.pausedUntil) return { glyph: '!', tone: 'waiting', text: t('Paused: over the daily cap'), when: '' };
  if (!bot.enabled) return { glyph: '!', tone: 'quiet', text: t('Paused'), when: '' };
  if (!last) return { glyph: '–', tone: 'quiet', text: t('Never ran'), when: '' };
  return { glyph: runGlyph(last.result), tone: resultTone(last.result), text: runText(last), when };
}

export function runGlyph(result) {
  if (FAILED.includes(result)) return '×';
  if (GOOD.includes(result)) return '✓';
  if (SKIPPED.includes(result)) return '!';
  if (result === 'running') return '⠋';
  return '–';
}

export function triggerText(trigger) {
  const labels = { manual: t('Manual'), schedule: t('Schedule'), webhook: t('Webhook'), telegram: t('Telegram') };
  return Object.hasOwn(labels, trigger) ? labels[trigger] : '';
}

export function runText(run) {
  if (run.summary) return run.summary;
  const text = resultText(run.result);
  return run.note ? `${text}: ${hubText(run.note)}` : text;
}

export function scheduleLine(bot, scheduleText) {
  const lines = bot.triggers.schedules.map(scheduleText);
  if (!lines.length) return t('Manual only');
  return lines.length === 1 ? lines[0] : t('{first} + {count} more', { first: lines[0], count: lines.length - 1 });
}

export function runTotals(bot, now) {
  const runs = bot.history || [];
  const since = now - 30 * DAY_MS;
  const recent = runs.filter((run) => run.at >= since);
  const priced = recent.filter((run) => run.cost);
  return {
    runs: runs.length,
    done: runs.filter((run) => GOOD.includes(run.result)).length,
    failed: runs.filter((run) => FAILED.includes(run.result)).length,
    skipped: runs.filter((run) => SKIPPED.includes(run.result)).length,
    cost: recent.reduce((sum, run) => sum + (run.cost || 0), 0),
    unpriced: recent.some((run) => run.unpriced),
    perRun: priced.length ? priced.reduce((sum, run) => sum + run.cost, 0) / priced.length : 0,
  };
}

const WORK_WEEK = [1, 2, 3, 4, 5];

export const botTemplatesMessage = () => ({ type: 'botTemplates' });
export const draftFromSentenceMessage = (sentence, folder, agent) => ({ type: 'draftFromSentence', sentence: sentence.trim(), folder: folder.trim(), agent });

export const templatesOf = (message) => (message && Array.isArray(message.templates) ? message.templates.filter(Boolean) : []);

export const draftReplyOf = (message) => (message && message.draft && Array.isArray(message.notes) ? { draft: message.draft, notes: message.notes } : null);

export function categoryLabel(category) {
  const labels = { engineering: t('Engineering'), ops: t('Ops'), research: t('Research'), personal: t('Personal') };
  return Object.hasOwn(labels, category) ? labels[category] : category;
}

export function categoryCounts(templates) {
  const counts = TEMPLATE_CATEGORIES.map((category) => ({ category, count: templates.filter((template) => template.category === category).length })).filter((entry) => entry.count > 0);
  return [{ category: ALL_TEMPLATES, count: templates.length }, ...counts];
}

export function filterTemplates(templates, category, query) {
  const words = query.trim().toLowerCase();
  return templates.filter((template) => {
    if (category !== ALL_TEMPLATES && template.category !== category) return false;
    return !words || `${template.name} ${template.description} ${categoryLabel(template.category)}`.toLowerCase().includes(words);
  });
}

const clockText = (minutes) => `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, '0')}`;

export function templateWhen(schedule) {
  if (!schedule) return t('Manual');
  if (schedule.kind === 'every') return t('Every {hours}h', { hours: schedule.hours });
  const time = clockText(schedule.at);
  if (schedule.kind === 'daily') return t('Daily {time}', { time });
  const days = WEEK_ORDER.filter((day) => schedule.days.includes(day));
  if (days.length === WORK_WEEK.length && WORK_WEEK.every((day) => days.includes(day))) return t('Weekdays {time}', { time });
  if (days.length === 1) {
    const plural = [t('Sundays'), t('Mondays'), t('Tuesdays'), t('Wednesdays'), t('Thursdays'), t('Fridays'), t('Saturdays')][days[0]];
    return t('{days} {time}', { days: plural, time });
  }
  return t('{days} {time}', { days: days.map(weekdayName).join(', '), time });
}

export function templateAutonomy(level) {
  if (level === 'askBefore') return t('Asks before acting');
  if (level === 'fullAccess') return t('Full access');
  return t('Own folder only');
}

export function formFromTemplate(template, agent, folder = '') {
  const form = emptyForm(agent, folder);
  const schedule = template.schedule || null;
  return {
    ...form,
    name: template.name,
    instructions: template.instructions,
    autonomy: template.autonomy,
    connectors: [...(template.connectors || [])],
    scheduled: Boolean(schedule),
    schedules: schedule ? [scheduleEntry(schedule)] : form.schedules,
  };
}

export const formFromDraft = (draft) => formOf({ ...draft, connectors: draft.connectors || [], triggers: draft.triggers || { manual: true, schedules: [] } });

export const afterSaveMessages = (id, saved) => [...(saved.pause ? [pauseBotMessage(id)] : []), avatarMessage(id, saved.avatar)];

export function validateSentence(sentence, folder) {
  const typed = sentence.trim();
  if (!typed) return { field: 'sentence', message: t('Describe the bot in one sentence') };
  if ([...typed].length > MAX_SENTENCE) return { field: 'sentence', message: t('Describe the bot in up to {max} characters', { max: MAX_SENTENCE }) };
  if (!folder.trim()) return { field: 'folder', message: t('Choose the folder of the bot') };
  return null;
}

export function newDescribe(folder, agent) {
  return { status: 'input', sentence: '', folder, agent, draft: null, notes: [], problem: '' };
}

export function describeAsk(current) {
  return { ...current, status: 'thinking', draft: null, notes: [], problem: '' };
}

const DRAFT_PROBLEMS = [
  /^describe the bot /,
  /^the agent (did not answer with a bot description|proposed )/,
  /^another draft is still being written/i,
  /^(give the bot a name|a bot name can have|choose the folder of the bot|that folder path is too long|write what the bot should do|the instructions can have|a bot needs an AI agent|that (model name|effort level|connector name) is not valid|that agent has no effort setting|choose when the bot runs|a bot can have up to|the daily spending cap)/,
];

export const isDraftProblem = (text, agent) => DRAFT_PROBLEMS.some((rule) => rule.test(text)) || Boolean(agent && text.startsWith(label(agent)));

export function describeReply(current, message) {
  if (!current || current.status !== 'thinking' || !message) return current;
  if (message.type === 'botDraft') {
    const reply = draftReplyOf(message);
    return reply ? { ...current, status: 'draft', draft: reply.draft, notes: reply.notes } : current;
  }
  if (message.type === 'notice' && (message.tone === 'warn' || message.tone === 'error') && isDraftProblem(String(message.text || ''), current.agent)) return { ...current, status: 'error', problem: String(message.text || '') };
  return current;
}

export const describeTimeout = (current) => (current && current.status === 'thinking' ? { ...current, status: 'error', problem: '' } : current);
