import { $, h } from './dom.js';
import { motionMs } from './motion.js';

const LIMIT = 4;

function dismiss(node) {
  node.classList.add('leaving');
  setTimeout(() => node.remove(), motionMs('--motion-base'));
}

const ACTION_MS = 15000;

export function toast(text, tone = 'info', action = null) {
  const host = $('toasts');
  const node = h('div', { class: 'toast', dataset: { tone } }, text);
  if (action) {
    node.classList.add('with-action');
    node.append(h('button', { class: 'button tiny', type: 'button', onclick: () => { dismiss(node); action.run(); } }, action.label));
  }
  host.append(node);
  const passing = () => host.querySelectorAll('.toast:not(.agent-update)');
  while (passing().length > LIMIT) passing()[0].remove();
  setTimeout(() => dismiss(node), action ? ACTION_MS : tone === 'error' ? 7000 : 4000);
}
