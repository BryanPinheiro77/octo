import { $, h, svg } from './dom.js';
import { alive } from './format.js';
import { t } from './i18n.js';
import { ICON_CHEVRON_DOWN, ICON_TRASH } from './icons.js';
import { toast } from './toast.js';
import { send } from './transport.js';

export const MAX_QUEUED = 20;
export const MAX_QUEUED_CHARS = 4000;
const HOLDING = ['working', 'paused'];
const MAX_HEIGHT = 120;

let editing = null;
let draft = '';

export function queueable(agent) {
  return Boolean(agent) && agent.kind !== 'terminal' && alive(agent);
}

export function holdsMessages(agent) {
  return queueable(agent) && (agent.starting || HOLDING.includes(agent.state));
}

export function queued(agent) {
  return agent && Array.isArray(agent.queue) ? agent.queue : [];
}

export function queueRows(list) {
  return list.map((item, index) => ({ item, position: index + 1, canUp: index > 0, canDown: index < list.length - 1 }));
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

export function queueNote(agent) {
  if (agent.state === 'paused') return t('The agent is waiting for your answer. Queued messages go out after it finishes its turn.');
  return t('Queued messages go out one at a time, each time the agent finishes its turn.');
}

export function queueSignature(agent) {
  return JSON.stringify([agent.id, holdsMessages(agent), queueable(agent), queued(agent), editing, agent.state === 'paused']);
}

function act(message) {
  send(message);
}

function stopEditing() {
  editing = null;
  draft = '';
}

function saveEdit(agent, item) {
  const text = draft.trim();
  const unchanged = text === item.text;
  stopEditing();
  if (text && !unchanged) act({ type: 'queueEdit', agent: agent.id, id: item.id, text });
  renderQueue(agent, true);
}

function grow(input) {
  input.style.height = 'auto';
  input.style.height = `${Math.min(input.scrollHeight, MAX_HEIGHT)}px`;
}

function editor(agent, item) {
  const input = h('textarea', {
    class: 'task queue-edit',
    rows: '1',
    maxlength: String(MAX_QUEUED_CHARS),
    spellcheck: 'false',
    'aria-label': t('Edit the queued message'),
    oninput: (event) => {
      draft = event.currentTarget.value;
      grow(event.currentTarget);
    },
    onkeydown: (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        stopEditing();
        renderQueue(agent, true);
      } else if (event.key === 'Enter' && !event.shiftKey) {
        event.preventDefault();
        saveEdit(agent, item);
      }
    },
  });
  input.value = draft;
  queueMicrotask(() => {
    grow(input);
    input.focus();
  });
  return h(
    'div',
    { class: 'queue-body' },
    input,
    h(
      'div',
      { class: 'queue-actions' },
      h('button', { class: 'button tiny primary', type: 'button', onclick: () => saveEdit(agent, item) }, t('Save')),
      h('button', { class: 'button tiny', type: 'button', onclick: () => { stopEditing(); renderQueue(agent, true); } }, t('Cancel')),
    ),
  );
}

function row(agent, entry) {
  const { item, position, canUp, canDown } = entry;
  if (editing === item.id) return h('div', { class: 'queue-item editing', dataset: { queued: String(item.id) } }, h('span', { class: 'queue-pos' }, String(position)), editor(agent, item));
  const move = (by) => () => act({ type: 'queueMove', agent: agent.id, id: item.id, by });
  return h(
    'div',
    { class: 'queue-item', dataset: { queued: String(item.id) } },
    h('span', { class: 'queue-pos' }, String(position)),
    h('span', { class: 'queue-text selectable', title: item.text }, item.text),
    h(
      'div',
      { class: 'queue-actions' },
      h('button', { class: 'icon-button queue-up', type: 'button', disabled: !canUp, title: t('Move up'), 'aria-label': t('Move up'), onclick: move(-1) }, svg(ICON_CHEVRON_DOWN)),
      h('button', { class: 'icon-button', type: 'button', disabled: !canDown, title: t('Move down'), 'aria-label': t('Move down'), onclick: move(1) }, svg(ICON_CHEVRON_DOWN)),
      h('button', { class: 'button tiny', type: 'button', onclick: () => { editing = item.id; draft = item.text; renderQueue(agent, true); } }, t('Edit')),
      h('button', { class: 'button tiny primary', type: 'button', title: t('Type it into the agent now'), onclick: () => act({ type: 'queueSendNow', agent: agent.id, id: item.id }) }, t('Send now')),
      h('button', { class: 'icon-button danger', type: 'button', title: t('Remove from the queue'), 'aria-label': t('Remove from the queue'), onclick: () => act({ type: 'queueRemove', agent: agent.id, id: item.id }) }, svg(ICON_TRASH)),
    ),
  );
}

export function renderQueue(agent, force = false) {
  const host = $('queue');
  const usable = queueable(agent);
  host.hidden = !usable;
  if (!usable) return;
  const list = queued(agent);
  if (editing !== null && !list.some((item) => item.id === editing)) stopEditing();
  const signature = queueSignature(agent);
  const holding = holdsMessages(agent);
  $('queue-send').textContent = holding ? t('Queue') : t('Send');
  $('queue-text').placeholder = holding ? t('Queue a message for when it finishes…') : t('Message the agent…');
  if (!force && $('queue-list').dataset.signature === signature) return;
  $('queue-list').dataset.signature = signature;
  $('queue-list').hidden = list.length === 0;
  $('queue-list').replaceChildren(
    h('div', { class: 'queue-head' }, h('span', { class: 'caps' }, t('Queue')), h('span', { class: 'detail-note' }, queueNote(agent))),
    ...queueRows(list).map((entry) => row(agent, entry)),
  );
}

function growText() {
  grow($('queue-text'));
}

export function initQueue(current) {
  const text = $('queue-text');
  $('queue-form').addEventListener('submit', (event) => {
    event.preventDefault();
    const agent = current();
    if (!agent) return;
    const message = queueMessage(agent, text.value);
    if (!message) {
      if (text.value.trim() && queueFull(agent)) toast(t('Up to {max} messages can be queued.', { max: MAX_QUEUED }), 'warn');
      return;
    }
    act(message);
    text.value = '';
    growText();
  });
  text.addEventListener('input', growText);
  text.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter' || event.shiftKey) return;
    event.preventDefault();
    $('queue-form').requestSubmit();
  });
}
