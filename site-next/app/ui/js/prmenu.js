import { activeDevice } from './device.js';
import { closeDialog, menuItem, openDialog } from './dialogs.js';
import { $, h } from './dom.js';
import { t } from './i18n.js';
import { canOpenPr, commentsMessage, defaultFiles, fixMessage, hasPr, openPrMessage, prChip, reviewedPrMessage } from './pr.js';
import { agents, findAgent } from './state.js';
import { toast } from './toast.js';
import { invoke, send } from './transport.js';

export const canPr = () => !activeDevice();

export function openPrPage(url) {
  invoke('open_link', { url }).catch((err) => toast(String(err), 'warn'));
}

export function openPullRequest(agent) {
  if (hasPr(agent)) return openPrPage(agent.pr.url);
  send(openPrMessage(agent));
}

export function prItems(agent) {
  if (!canPr()) return [];
  if (hasPr(agent)) {
    const comments = commentsMessage(agent);
    return [
      menuItem(t('View pull request #{number}', { number: agent.pr.number }), () => openPrPage(agent.pr.url)),
      ...(comments ? [menuItem(t('Send review comments to the agent'), () => send(comments))] : []),
    ];
  }
  return canOpenPr(agent, agents()) ? [menuItem(t('Open pull request'), () => send(openPrMessage(agent)))] : [];
}

export function prFlag(agent, short = false) {
  return canPr() ? prChip(agent, { short, open: openPrPage }) : null;
}

function fileRow(file, box) {
  const risk = file.sensitive ? 'secret' : file.untracked ? 'new' : '';
  const tag = file.sensitive ? t('looks like a secret · only if you check it') : file.untracked ? t('new file') : '';
  return h('label', { class: 'pr-file', dataset: { risk } }, box, h('span', { class: 'pr-file-path selectable' }, file.path), tag ? h('span', { class: 'pr-file-tag' }, tag) : null);
}

export function askPrPreview(message) {
  const agent = findAgent(message.agent);
  if (!agent) return;
  const dialog = $('dialog');
  const title = h('input', { class: 'field', value: message.title, spellcheck: 'false', 'aria-label': t('Title') });
  const body = h('textarea', { class: 'field pr-body', spellcheck: 'false', 'aria-label': t('Description') });
  body.value = message.body;
  const commit = h('input', { class: 'field', value: message.message, spellcheck: 'false', 'aria-label': t('Commit message') });
  const wanted = new Set(defaultFiles(message.files));
  const boxes = message.files.map((file) => ({ file, box: h('input', { class: 'octo-check', type: 'checkbox', checked: wanted.has(file.path) }) }));
  const done = (answer) => {
    dialog.removeEventListener('close', cancel);
    dialog.classList.remove('pr-review');
    closeDialog();
    if (answer) send(answer);
  };
  const cancel = () => done(null);
  const submit = () => {
    const files = boxes.filter(({ box }) => box.checked).map(({ file }) => file.path);
    if (!title.value.trim()) return title.focus();
    if (files.length && !commit.value.trim()) return commit.focus();
    done(reviewedPrMessage(agent, { title: title.value.trim(), body: body.value, commit: commit.value.trim(), files }));
  };
  const changes = message.files.length
    ? [
        h('span', { class: 'pr-label' }, t('Files to commit')),
        h('div', { class: 'pr-files' }, boxes.map(({ file, box }) => fileRow(file, box))),
        h('span', { class: 'pr-label' }, t('Commit message')),
        commit,
      ]
    : [h('p', { class: 'dialog-text' }, t('Nothing is waiting to be committed · the branch is pushed as it is.'))];
  dialog.classList.add('pr-review');
  openDialog(t('Open pull request'), [
    h('p', { class: 'dialog-text' }, t('Nothing is committed or pushed until you open it. Review what {branch} publishes.', { branch: agent.branch })),
    h('span', { class: 'pr-label' }, t('Title')),
    title,
    h('span', { class: 'pr-label' }, t('Description')),
    body,
    ...changes,
  ], [
    h('button', { class: 'button', type: 'button', onclick: cancel }, t('Cancel')),
    h('button', { class: 'button primary', type: 'button', onclick: submit }, t('Open pull request')),
  ]);
  dialog.addEventListener('close', cancel, { once: true });
  title.focus();
  title.select();
}

export function askToFix(agent) {
  const message = fixMessage(agent);
  if (!message) return toast(t('{name} cannot take a message now.', { name: agent.name }), 'warn');
  send(message);
  toast(t('Asked {name} to fix the checks', { name: agent.name }), 'success');
}
