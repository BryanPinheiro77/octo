import { h } from './dom.js';
import { alive, label } from './format.js';
import { t } from './i18n.js';

export const DEFAULT_WARN = 80;
export const FULL_PLAN = 100;
export const USAGE_PROVIDERS = ['claude', 'codex', 'kilo', 'opencode', 'antigravity', 'grok', 'kimi'];
export const EXPIRED_LOGIN = 'login expired';

const TERMINAL = 'terminal';

export function warnPercent(overview) {
  const percent = Number(overview && overview.planWarn);
  return percent >= 1 && percent <= 100 ? percent : DEFAULT_WARN;
}

export function planUsed(entry, now) {
  if (!entry || !Array.isArray(entry.windows)) return null;
  const open = entry.windows.filter((window) => !window.resetsAt || window.resetsAt > now).map((window) => window.used);
  return open.length ? Math.max(...open) : null;
}

const entryOf = (usage, kind) => (Array.isArray(usage) ? usage.find((entry) => entry.kind === kind) : undefined);

export function planWarning(agent, usage, threshold, now) {
  if (!agent || !alive(agent) || agent.kind === TERMINAL) return null;
  const used = planUsed(entryOf(usage, agent.kind), now);
  if (used === null || used < threshold) return null;
  return { kind: agent.kind, used: Math.round(used) };
}

export function warningText(warning) {
  return t('{agent} plan at {percent}%', { agent: label(warning.kind), percent: warning.used });
}

function offered(kind, usage, threshold, now) {
  const entry = entryOf(usage, kind);
  if (!USAGE_PROVIDERS.includes(kind)) return { kind, used: null };
  if (!entry) return Array.isArray(usage) ? null : { kind, used: null };
  if (entry.problem === EXPIRED_LOGIN && !entry.windows.length) return null;
  const used = planUsed(entry, now);
  if (used === null) return { kind, used: null };
  return used >= threshold ? null : { kind, used };
}

export function handoffChoices(agent, kinds, usage, threshold, now) {
  if (!agent || agent.kind === TERMINAL) return [];
  const found = kinds.filter((kind) => kind !== TERMINAL && kind !== agent.kind).map((kind) => offered(kind, usage, threshold, now)).filter(Boolean);
  const measured = found.filter((choice) => choice.used !== null).sort((a, b) => a.used - b.used);
  return [...measured, ...found.filter((choice) => choice.used === null)];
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

export function handoffSignature(agent, usage, threshold, now) {
  const warning = planWarning(agent, usage, threshold, now);
  return [warning ? warning.used : null, agent.continuedIn, agent.continuedFrom];
}
