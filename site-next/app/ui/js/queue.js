import { alive } from './format.js';

export const MAX_QUEUED = 20;
export const MAX_QUEUED_CHARS = 4000;
const HOLDING = ['working', 'paused'];

export function queueable(agent) {
  return Boolean(agent) && agent.kind !== 'terminal' && alive(agent);
}

export function holdsMessages(agent) {
  return queueable(agent) && (agent.starting || HOLDING.includes(agent.state));
}

export function queued(agent) {
  return agent && Array.isArray(agent.queue) ? agent.queue : [];
}

export function queueMessage(agent, text) {
  const clean = text.trim();
  if (!clean || clean.length > MAX_QUEUED_CHARS) return null;
  if (holdsMessages(agent) && queueFull(agent)) return null;
  return { type: 'enqueue', agent: agent.id, text: clean, now: !holdsMessages(agent) };
}

export function queueFull(agent) {
  return queued(agent).length >= MAX_QUEUED;
}
