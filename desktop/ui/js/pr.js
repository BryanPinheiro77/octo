import { h } from './dom.js';
import { liveContinuation } from './handoff.js';
import { t } from './i18n.js';
import { queueMessage, queueable } from './queue.js';

export const CHECK_TONES = { passing: 'pass', pending: 'wait', failing: 'fail' };
export const PR_STATE_TONES = { merged: 'merged', closed: 'closed' };
const TERMINAL = 'terminal';

export function hasWork(agent) {
  return Boolean(agent) && Boolean(agent.changes) && agent.changes.files > 0;
}

export function canOpenPr(agent, agents = []) {
  return Boolean(agent) && Boolean(agent.branch) && !agent.pr && hasWork(agent) && !liveContinuation(agent, agents);
}

export function hasPr(agent) {
  return Boolean(agent) && Boolean(agent.pr);
}

export function openPrMessage(agent, commit) {
  const message = { type: 'openPr', agent: agent.id };
  return commit ? { ...message, commit } : message;
}

export function reviewedPrMessage(agent, { title, body, commit, files }) {
  const message = { type: 'openPr', agent: agent.id, title, body, files };
  return files.length ? { ...message, commit } : message;
}

export function defaultFiles(files) {
  return files.filter((file) => !file.sensitive).map((file) => file.path);
}

export function prTone(pr) {
  if (!pr) return null;
  if (PR_STATE_TONES[pr.state]) return PR_STATE_TONES[pr.state];
  return CHECK_TONES[pr.checks] || 'none';
}

export function prTitle(pr) {
  if (pr.state === 'merged') return t('Pull request #{number} · merged', { number: pr.number });
  if (pr.state === 'closed') return t('Pull request #{number} · closed', { number: pr.number });
  if (pr.checks === 'failing') return pr.failing && pr.failing.length ? t('Pull request #{number} · checks failing: {names}', { number: pr.number, names: pr.failing.join(', ') }) : t('Pull request #{number} · checks failing', { number: pr.number });
  if (pr.checks === 'pending') return t('Pull request #{number} · checks running', { number: pr.number });
  if (pr.checks === 'passing') return t('Pull request #{number} · checks passing', { number: pr.number });
  return t('Pull request #{number}', { number: pr.number });
}

export function prSignature(agent) {
  const pr = agent && agent.pr;
  return pr ? [pr.number, pr.state, pr.checks, pr.failing] : null;
}

export function prChip(agent, { short = false, open = null } = {}) {
  const pr = agent && agent.pr;
  if (!pr) return null;
  const title = prTitle(pr);
  const props = { class: `pr-flag${short ? ' short' : ''}`, dataset: { tone: prTone(pr) }, title, 'aria-label': title };
  const text = short ? `#${pr.number}` : t('PR #{number}', { number: pr.number });
  if (!open) return h('span', { ...props, role: 'img' }, h('span', { class: 'pr-dot' }), text);
  return h('button', { ...props, type: 'button', onclick: (event) => { event.stopPropagation(); open(pr.url); } }, h('span', { class: 'pr-dot' }), text);
}

export function failingSignature(agent) {
  const pr = agent.pr;
  if (!pr || pr.state !== 'open' || pr.checks !== 'failing') return '';
  return (pr.failing || []).join('\n') || 'failing';
}

export function detectChecksAlerts(previous, agents, sent = new Map()) {
  const alerts = [];
  const remember = [];
  const signatures = new Map();
  const remembered = new Map(sent);
  const alerted = (agent) => (remembered.has(agent.id) ? remembered.get(agent.id) : agent.pr.alerted || '');
  const note = (agent, signature) => {
    if (alerted(agent) === signature) return;
    remembered.set(agent.id, signature);
    remember.push({ agent: agent.id, signature });
  };
  for (const agent of agents) {
    const signature = failingSignature(agent);
    signatures.set(agent.id, signature);
    if (!agent.pr || agent.kind === TERMINAL) continue;
    if (agent.pr.checks === 'passing' && agent.pr.state === 'open') note(agent, '');
    const before = previous.get(agent.id);
    if (before === undefined || !signature || signature === before || signature === alerted(agent)) continue;
    alerts.push(agent);
    note(agent, signature);
  }
  return { alerts, signatures, remember, remembered };
}

export function checksAlert(agent) {
  return {
    id: agent.id,
    name: agent.name,
    kind: agent.kind,
    state: 'done',
    cause: { checks: agent.pr.number },
    session: agent.session,
    project: agent.project,
    cwd: agent.cwd,
    activity: t('Checks failing on pull request #{number}', { number: agent.pr.number }),
  };
}

export function checksNotice(agent) {
  const names = agent.pr.failing || [];
  const base = t('{name}: checks failing on PR #{number}', { name: agent.name, number: agent.pr.number });
  return names.length ? `${base} · ${names.join(', ')}` : base;
}

export function fixText(agent) {
  const names = agent.pr.failing || [];
  const which = names.length ? `: ${names.join(', ')}` : '';
  return `The checks of pull request #${agent.pr.number} are failing${which}. Look at why they fail, fix it and push the fix to the same branch.`;
}

export function commentsMessage(agent) {
  return agent.pr?.state === 'open' && queueable(agent) ? { type: 'prComments', agent: agent.id } : null;
}

export function fixMessage(agent) {
  return agent.pr && queueable(agent) ? queueMessage(agent, fixText(agent)) : null;
}
