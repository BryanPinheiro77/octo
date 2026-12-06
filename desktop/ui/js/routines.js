import { label } from './format.js';
import { language, t } from './i18n.js';

export const MAX_ROUTINES = 50;
export const MAX_ROUTINE_NAME = 24;
export const MAX_ROUTINE_FOLDER = 1024;
export const MAX_ROUTINE_INSTRUCTION = 4000;
export const MAX_EVERY_HOURS = 24;
export const MAX_ROUTINE_HISTORY = 20;
export const SCHEDULE_KINDS = ['daily', 'weekdays', 'every'];
export const MISSED_POLICIES = ['skip', 'runOnOpen'];
export const WEEK_ORDER = [1, 2, 3, 4, 5, 6, 0];

const DAY_MS = 86_400_000;
const FAILED_RESULTS = ['testsFailed', 'failed'];
const FINAL_RESULTS = ['done', 'passed', 'testsFailed', 'failed'];
const TIME = /^([01]?\d|2[0-3]):([0-5]\d)$/;
const DEFAULT_TIME = '09:00';
const DEFAULT_DAYS = [1, 2, 3, 4, 5];
const DEFAULT_HOURS = 6;

export const routinesOf = (overview) => (overview && Array.isArray(overview.routines) ? overview.routines : []);

export const pad = (number) => String(number).padStart(2, '0');

export function formatTime(minutes) {
  return `${pad(Math.floor(minutes / 60))}:${pad(minutes % 60)}`;
}

export function parseTime(text) {
  const found = TIME.exec(String(text).trim());
  return found ? Number(found[1]) * 60 + Number(found[2]) : null;
}

export function weekdayName(day) {
  return [t('Sun'), t('Mon'), t('Tue'), t('Wed'), t('Thu'), t('Fri'), t('Sat')][day] || '';
}

export const emptyForm = (agent, folder = '') => ({
  name: '',
  folder,
  agent,
  instruction: '',
  kind: 'daily',
  time: DEFAULT_TIME,
  days: [...DEFAULT_DAYS],
  hours: DEFAULT_HOURS,
  missed: 'skip',
});

export function formOf(routine) {
  const { schedule } = routine;
  return {
    ...emptyForm(routine.agent, routine.folder),
    name: routine.name,
    instruction: routine.instruction,
    kind: schedule.kind,
    time: schedule.kind === 'every' ? DEFAULT_TIME : formatTime(schedule.at),
    days: schedule.kind === 'weekdays' ? [...schedule.days] : [...DEFAULT_DAYS],
    hours: schedule.kind === 'every' ? schedule.hours : DEFAULT_HOURS,
    missed: routine.missed,
  };
}

export function scheduleOf(form) {
  if (form.kind === 'every') return { kind: 'every', hours: Number(form.hours) };
  const at = parseTime(form.time);
  if (form.kind === 'weekdays') return { kind: 'weekdays', days: [...new Set(form.days)].sort((a, b) => a - b), at };
  return { kind: 'daily', at };
}

export function draftOf(form) {
  return {
    name: form.name.trim(),
    folder: form.folder.trim(),
    agent: form.agent,
    instruction: form.instruction.trim(),
    schedule: scheduleOf(form),
    missed: form.missed,
  };
}

export function validateForm(form, routines = [], editing = null) {
  const name = form.name.trim();
  if (!name) return { field: 'name', message: t('Give the routine a name') };
  if ([...name].length > MAX_ROUTINE_NAME) return { field: 'name', message: t('A routine name can have up to {max} characters', { max: MAX_ROUTINE_NAME }) };
  if (routines.some((routine) => routine.id !== editing && routine.name.toLowerCase() === name.toLowerCase())) return { field: 'name', message: t('There is already a routine with that name') };
  if (editing === null && routines.length >= MAX_ROUTINES) return { field: 'name', message: t('Too many routines; delete some first') };
  const folder = form.folder.trim();
  if (!folder) return { field: 'folder', message: t('Choose the project folder') };
  if ([...folder].length > MAX_ROUTINE_FOLDER) return { field: 'folder', message: t('That folder path is too long') };
  if (!form.agent) return { field: 'agent', message: t('Choose an agent') };
  const instruction = form.instruction.trim();
  if (!instruction) return { field: 'instruction', message: t('Write what the agent should do') };
  if ([...instruction].length > MAX_ROUTINE_INSTRUCTION) return { field: 'instruction', message: t('The instruction can have up to {max} characters', { max: MAX_ROUTINE_INSTRUCTION }) };
  if (form.kind === 'every') {
    const hours = Number(form.hours);
    if (!Number.isInteger(hours) || hours < 1 || hours > MAX_EVERY_HOURS) return { field: 'hours', message: t('Repeat every 1 to {max} hours', { max: MAX_EVERY_HOURS }) };
    return null;
  }
  if (parseTime(form.time) === null) return { field: 'time', message: t('Enter the time as HH:MM') };
  if (form.kind === 'weekdays' && !form.days.length) return { field: 'days', message: t('Choose at least one day') };
  return null;
}

export function scheduleText(schedule) {
  if (schedule.kind === 'every') return schedule.hours === 1 ? t('Every hour') : t('Every {hours} hours', { hours: schedule.hours });
  const time = formatTime(schedule.at);
  if (schedule.kind === 'daily') return t('Every day at {time}', { time });
  const days = WEEK_ORDER.filter((day) => schedule.days.includes(day)).map(weekdayName).join(', ');
  return t('{days} at {time}', { days, time });
}

const startOfDay = (date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();

export function whenText(at, now) {
  const date = new Date(at);
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  const ahead = Math.round((startOfDay(date) - startOfDay(new Date(now))) / DAY_MS);
  if (ahead === 0) return t('Today at {time}', { time });
  if (ahead === 1) return t('Tomorrow at {time}', { time });
  if (ahead > 1 && ahead < 7) return t('{day} at {time}', { day: weekdayName(date.getDay()), time });
  return t('{date} at {time}', { date: date.toLocaleDateString(language(), { month: 'short', day: 'numeric' }), time });
}

export function nextRunText(routine, now) {
  if (!routine.enabled || routine.nextDue === null || routine.nextDue === undefined) return t('Off');
  if (routine.nextDue <= now) return t('Starting soon');
  return whenText(routine.nextDue, now);
}

export function resultText(result) {
  switch (result) {
    case 'running': return t('Running');
    case 'done': return t('Done');
    case 'passed': return t('Tests passed');
    case 'testsFailed': return t('Tests failed');
    case 'failed': return t('Failed');
    case 'skippedRunning': return t('Skipped: still running');
    default: return '';
  }
}

export function resultTone(result) {
  if (FAILED_RESULTS.includes(result)) return 'bad';
  if (result === 'passed' || result === 'done') return 'good';
  return result === 'running' ? 'busy' : 'quiet';
}

export const lastRun = (routine) => (routine.history && routine.history.length ? routine.history[0] : null);

export function lastResultText(routine, now) {
  const run = lastRun(routine);
  if (!run) return t('Never ran');
  return `${resultText(run.result)} · ${whenText(run.at, now)}`;
}

export const routineFailed = (result) => FAILED_RESULTS.includes(result);

export const saveRoutineMessage = (form) => ({ type: 'saveRoutine', routine: draftOf(form) });
export const updateRoutineMessage = (id, form) => ({ type: 'updateRoutine', id, routine: draftOf(form) });
export const deleteRoutineMessage = (id) => ({ type: 'deleteRoutine', id });
export const toggleRoutineMessage = (id, enabled) => ({ type: 'toggleRoutine', id, enabled });
export const runRoutineMessage = (id) => ({ type: 'runRoutine', id });

export function routineAgents(kinds) {
  return (kinds || []).filter((kind) => kind !== 'terminal').map((kind) => [kind, label(kind)]);
}

export function detectRoutineAlerts(previous, agents) {
  const alerts = [];
  const results = new Map();
  for (const agent of agents) {
    const result = agent.routine ? agent.routine.result : null;
    if (result) results.set(agent.id, result);
    if (!result || previous.get(agent.id) !== 'running' || !FINAL_RESULTS.includes(result)) continue;
    alerts.push({ agent, failed: routineFailed(result) });
  }
  return { alerts, results };
}

export function routineAlert({ agent, failed }) {
  return {
    id: agent.id,
    name: agent.name,
    kind: agent.kind,
    state: 'done',
    ...(failed ? { cause: 'routine' } : {}),
    session: agent.session,
    project: agent.project,
    cwd: agent.cwd,
    activity: failed ? t('Routine failed') : agent.activity,
  };
}

export function routineNotice({ agent, failed }) {
  return failed
    ? { text: t('{name}: routine failed · alt+n opens it', { name: agent.name }), tone: 'error' }
    : { text: t('{name} finished · alt+n opens it', { name: agent.name }), tone: 'success' };
}

export const runsAgent = (agent) => Boolean(agent.routine) && agent.routine.result === 'running';
