import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h } from './dom.js';
import { t } from './i18n.js';
import { now } from './state.js';
import { send } from './transport.js';
import { KEEP_DAYS, emptyMessage, isSession, itemLines, purgeMessage, restoreMessage, trashMessage } from './trash.js';

let items = null;

export const trashShown = () => Boolean($('dialog').open && $('dialog').querySelector('.trash'));

function row(item) {
  const lines = itemLines(item, now());
  return h(
    'div',
    { class: 'trash-row', dataset: { item: String(item.id) } },
    h(
      'div',
      { class: 'trash-main' },
      h('span', { class: 'trash-name', style: lines.color ? `color:${lines.color}` : '', title: lines.title }, lines.title),
      h('span', { class: 'trash-meta t-faint' }, lines.meta),
      h('span', { class: 'trash-meta t-faint' }, [lines.keeps, lines.expires].filter(Boolean).join(' · ')),
    ),
    h(
      'div',
      { class: 'trash-actions' },
      h('button', { class: 'button tiny', type: 'button', onclick: () => send(restoreMessage(item.id)) }, t('Restore')),
      h('button', { class: 'button tiny warn', type: 'button', onclick: () => purge(item) }, t('Delete forever')),
    ),
  );
}

function body() {
  const list = items || [];
  return [
    h('span', { class: 'detail-note' }, t('Deleted agents and sessions stay here for {days} days, with their worktrees and history.', { days: KEEP_DAYS })),
    list.length ? h('div', { class: 'trash-list' }, list.map(row)) : items === null ? null : h('span', { class: 'detail-note' }, t('The trash is empty.')),
  ];
}

function draw() {
  const empty = !items || !items.length;
  openDialog(t('Trash'), h('div', { class: 'trash' }, body()), [
    h('button', { class: 'button warn', type: 'button', disabled: empty, onclick: emptyAll }, t('Empty trash')),
    h('button', { class: 'button primary', type: 'button', onclick: closeDialog }, t('Close')),
  ]);
}

async function purge(item) {
  const sure = await confirm({
    title: t('Delete {name} forever?', { name: item.name }),
    text: isSession(item)
      ? `${t('The agents and their recorded output are deleted.')}${item.worktrees ? ` ${t('Their worktrees and branches are deleted too.')}` : ''}`
      : `${t('The agent and its recorded output are deleted.')}${item.branch ? ` ${t('Its worktree and the {branch} branch are deleted too.', { branch: item.branch })}` : ''}`,
    action: t('Delete forever'),
    danger: true,
  });
  if (sure) send(purgeMessage(item.id));
  reopen();
}

async function emptyAll() {
  const count = items ? items.length : 0;
  if (!count) return;
  const sure = await confirm({
    title: t('Empty the trash?'),
    text: t('Everything in the trash is deleted for good, with the worktrees and branches of its agents.'),
    action: t('Empty trash'),
    danger: true,
  });
  if (sure) send(emptyMessage());
  reopen();
}

function reopen() {
  draw();
  send(trashMessage());
}

export function openTrash() {
  reopen();
}

export function onTrash(message) {
  items = Array.isArray(message.items) ? message.items : [];
  if (trashShown()) draw();
}
