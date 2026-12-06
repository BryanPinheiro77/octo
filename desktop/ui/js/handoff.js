import { h } from './dom.js';
import { alive, label } from './format.js';
import { t } from './i18n.js';

export const DEFAULT_WARN = 80;
export const FULL_PLAN = 100;
export const MIN_WARN = 1;
export const MAX_WARN = 100;

const TERMINAL = 'terminal';

export function warnPercent(overview) {
  const percent = Number(overview && overview.planWarn);
  return percent >= MIN_WARN && percent <= MAX_WARN ? percent : DEFAULT_WARN;
}

export function clampWarn(value) {
  const percent = Math.round(Number(value));
  if (String(value).trim() === '' || !Number.isFinite(percent)) return DEFAULT_WARN;
  return Math.min(MAX_WARN, Math.max(MIN_WARN, percent));
}

export function planUsed(entry, now) {
  if (!entry || !Array.isArray(entry.windows)) return null;
  const open = entry.windows.filter((window) => !window.resetsAt || window.resetsAt > now).map((window) => window.used);
  return open.length ? Math.max(...open) : null;
}

const entryOf = (usage, kind) => (Array.isArray(usage) ? usage.find((entry) => entry.kind === kind) : undefined);

export function liveContinuation(agent, agents) {
  if (!agent || agent.continuedIn === undefined || agent.continuedIn === null) return false;
  return alive(agents.find((other) => other.id === agent.continuedIn));
}

export function planWarning(agent, usage, threshold, now, agents = []) {
  if (!agent || !alive(agent) || agent.kind === TERMINAL || liveContinuation(agent, agents)) return null;
  const used = planUsed(entryOf(usage, agent.kind), now);
  if (used === null || used < threshold) return null;
  return { kind: agent.kind, used: Math.round(used) };
}

export function warningText(warning) {
  return t('{agent} plan at {percent}%', { agent: label(warning.kind), percent: warning.used });
}

export function handoffChoices(agent, overview, agents = []) {
  if (!agent || agent.kind === TERMINAL || liveContinuation(agent, agents)) return [];
  const ranked = overview && overview.handoff ? overview.handoff[agent.kind] : null;
  return Array.isArray(ranked) ? ranked.map((choice) => ({ kind: choice.kind, used: choice.used === undefined ? null : choice.used })) : [];
}

export function choiceText(choice) {
  const name = label(choice.kind);
  return choice.used === null ? t('Continue in {agent}', { agent: name }) : t('Continue in {agent} · {percent}% used', { agent: name, percent: Math.round(choice.used) });
}

export function planChip(warning, { short = false, onclick = null, title = null } = {}) {
  const text = warningText(warning);
  const props = { class: `plan-flag${short ? ' short' : ''}${onclick ? ' actionable' : ''}`, title: title || text, 'aria-label': text };
  if (onclick) return h('button', { ...props, type: 'button', onclick }, short ? `${warning.used}%` : text);
  return h('span', { ...props, role: 'img' }, short ? `${warning.used}%` : text);
}

export function continueMessage(agent, kind) {
  return { type: 'continue', agent: agent.id, kind };
}

export function continuedNotes(agent) {
  const notes = [];
  if (agent.continuedIn !== undefined && agent.continuedIn !== null) notes.push(t('Continued in #{id}', { id: agent.continuedIn }));
  if (agent.continuedFrom !== undefined && agent.continuedFrom !== null) notes.push(t('Continued from #{id}', { id: agent.continuedFrom }));
  return notes;
}

export function handoffSignature(agent, usage, threshold, now, agents = []) {
  const warning = planWarning(agent, usage, threshold, now, agents);
  return [warning ? warning.used : null, agent.continuedIn, agent.continuedFrom, liveContinuation(agent, agents)];
}
