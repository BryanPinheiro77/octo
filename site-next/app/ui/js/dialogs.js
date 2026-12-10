import { $, floating, h } from './dom.js';
import { t, hubText } from './i18n.js';
import { motionMs } from './motion.js';
import { sgrRuns } from './palette.js';
import { diffPositions } from './diffnotes.js';
import { call } from './transport.js';

let menuClosing = null;
let menuOnClose = null;
let diffReviewOpen = false;

function open(title, body, actions) {
  const dialog = $('dialog');
  dialog.replaceChildren(
    h('div', { class: 'dialog-body' }, h('span', { class: 'dialog-title' }, title), body),
    h('div', { class: 'dialog-actions' }, actions),
  );
  if (!dialog.open) dialog.showModal();
  return dialog;
}

function close() {
  const dialog = $('dialog');
  if (dialog.open) dialog.close();
}

const MENU_GAP = 6;
const MENU_MARGIN = 8;
const MENU_MIN_HEIGHT = 120;

export function menuShown() {
  return !$('menu').hidden && menuClosing === null;
}

function menuEnded() {
  const onClose = menuOnClose;
  menuOnClose = null;
  if (onClose) onClose();
}

export function closeMenu() {
  const menu = $('menu');
  if (menu.hidden || menuClosing !== null) return;
  menuEnded();
  menu.classList.add('closing');
  menuClosing = setTimeout(() => {
    menuClosing = null;
    menu.classList.remove('closing');
    menu.hidden = true;
  }, motionMs('--motion-fast'));
}

export function menuItem(text, act) {
  return h(
    'button',
    {
      class: 'menu-item',
      type: 'button',
      role: 'menuitem',
      onclick: () => {
        closeMenu();
        act();
      },
    },
    h('span', null, text),
  );
}

export function openMenu(anchor, items, above, onClose = null) {
  const menu = $('menu');
  menuEnded();
  menuOnClose = onClose;
  clearTimeout(menuClosing);
  menuClosing = null;
  menu.classList.remove('closing');
  menu.dataset.side = above ? 'above' : 'below';
  menu.replaceChildren(...items);
  menu.hidden = false;
  const box = anchor.getBoundingClientRect();
  const frame = floating(menu);
  const room = above ? box.top - MENU_GAP - MENU_MARGIN : frame.view.height - box.bottom - MENU_GAP - MENU_MARGIN;
  menu.style.maxHeight = `${Math.max(MENU_MIN_HEIGHT, room) / frame.scale}px`;
  const spot = floating(menu);
  const left = Math.min(box.left, spot.view.width - spot.width - MENU_MARGIN);
  spot.moveTo(Math.max(MENU_MARGIN, left), above ? Math.max(MENU_MARGIN, box.top - spot.height - MENU_GAP) : box.bottom + MENU_GAP);
}

export function confirm({ title, text, code, action, danger }) {
  return new Promise((resolve) => {
    const dialog = $('dialog');
    const done = (answer) => {
      dialog.removeEventListener('close', cancel);
      close();
      resolve(answer);
    };
    const cancel = () => done(false);
    const yes = h('button', { class: danger ? 'button warn' : 'button primary', type: 'button', onclick: () => done(true) }, action);
    open(title, [h('p', { class: 'dialog-text' }, text), code ? h('pre', { class: 'dialog-command selectable' }, code) : null], [
      h('button', { class: 'button', type: 'button', onclick: cancel }, t('Cancel')),
      yes,
    ]);
    dialog.addEventListener('close', cancel, { once: true });
    yes.focus();
  });
}

export function ask({ title, text, value, action, placeholder, maxLength }) {
  return new Promise((resolve) => {
    const dialog = $('dialog');
    const field = h('input', { class: 'field', value: value || '', placeholder: placeholder || '', spellcheck: 'false', maxlength: maxLength ? String(maxLength) : null });
    const done = (answer) => {
      dialog.removeEventListener('close', cancel);
      close();
      resolve(answer);
    };
    const cancel = () => done(null);
    const submit = () => {
      const answer = field.value.trim();
      if (answer) done(answer);
    };
    field.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        submit();
      }
    });
    open(title, [text ? h('p', { class: 'dialog-text' }, text) : null, field], [
      h('button', { class: 'button', type: 'button', onclick: cancel }, t('Cancel')),
      h('button', { class: 'button primary', type: 'button', onclick: submit }, action),
    ]);
    dialog.addEventListener('close', cancel, { once: true });
    field.focus();
    field.select();
  });
}

const DIFF_LINES = 4000;

function diffLine(line, style) {
  const runs = sgrRuns(line, style);
  const spans = runs.map((run) => {
    const css = [run.color ? `color:${run.color}` : '', run.bold ? 'font-weight:700' : '', run.dim ? 'opacity:0.6' : ''].filter(Boolean).join(';');
    return css ? h('span', { style: css }, run.text) : run.text;
  });
  return h('div', { class: 'diff-line' }, spans.length ? spans : ' ');
}

export function showDiff(message) {
  const dialog = $('dialog');
  // Diff requests can finish out of order; never replace an open review draft.
  if (diffReviewOpen && dialog.open) return;
  const lines = message.text.split('\n').slice(0, DIFF_LINES);
  const positions = diffPositions(lines);
  const style = { color: null, bold: false, dim: false };
  let focusedLine = positions.findIndex(Boolean);
  const addressable = positions.flatMap((position, index) => position ? [index] : []);
  const shown = lines.map((line, index) => {
    const node = diffLine(line, style);
    if (positions[index]) {
      node.dataset.index = index;
      node.tabIndex = index === focusedLine ? 0 : -1;
      node.setAttribute('role', 'button');
      node.setAttribute('aria-label', t('Add a note on {path}:{line}', positions[index]));
    }
    return node;
  });
  const notes = new Map();
  let editor = null;
  let sending = false;
  const summary = h('textarea', { class: 'field diff-summary', rows: '3', placeholder: t('General observation'), 'aria-label': t('General observation') });
  const error = h('p', { class: 'dialog-text', role: 'alert' });
  const submit = h('button', { class: 'button primary', type: 'button', onclick: async () => {
    if (editor || sending) return;
    sending = true;
    discard.hidden = true;
    update();
    try {
      const entries = [...notes].map(([index, note]) => ({
        ...positions[index], quote: [...sgrRuns(lines[index]).map((run) => run.text).join('').slice(1)].slice(0, 200).join(''), text: note.text,
      }));
      const reply = await call({ type: 'reviewNotes', agent: message.agent, notes: entries, summary: summary.value });
      const problem = reply.find((item) => item.type === 'notice' && (item.tone === 'warn' || item.tone === 'error'));
      if (problem) throw new Error(hubText(problem.text));
      if (!reply.some((item) => item.type === 'notice' && item.tone === 'success')) throw new Error(t('The agent did not accept the review notes.'));
      notes.clear();
      summary.value = '';
      if (dialog.contains(summary)) close();
    } catch (err) {
      error.textContent = String(err);
    } finally {
      sending = false;
      update();
    }
  } }, '');
  function update() {
    submit.textContent = notes.size ? t('Send {count} notes to the agent', { count: notes.size }) : t('Send observation');
    summary.disabled = sending;
    submit.disabled = sending || !!editor || (!notes.size && !summary.value.trim());
  }
  function focusLine(index) {
    if (focusedLine >= 0) shown[focusedLine].tabIndex = -1;
    focusedLine = index;
    shown[index].tabIndex = 0;
    shown[index].focus();
  }
  function cancelEditor() {
    if (!editor) return;
    const index = editor.index;
    editor.node.remove();
    editor = null;
    focusLine(index);
    if (notes.has(index)) notes.get(index).node.hidden = false;
    update();
  }
  function edit(index) {
    if (sending) return;
    if (editor) {
      editor.field.focus();
      return;
    }
    focusLine(index);
    const saved = notes.get(index);
    if (saved) saved.node.hidden = true;
    const field = h('textarea', { class: 'field', rows: '3', 'aria-label': t('Line note'), placeholder: t('Line note') });
    field.value = saved?.text || '';
    const save = () => {
      if (!field.value.trim()) return;
      const text = field.value;
      cancelEditor();
      saved?.node.remove();
      const node = h('div', { class: 'diff-note', dataset: { noteIndex: index } },
        h('div', { class: 'diff-note-text' }, text),
        h('button', { class: 'button tiny', type: 'button', dataset: { noteAction: 'edit' } }, t('Edit')),
        h('button', { class: 'button tiny', type: 'button', dataset: { noteAction: 'remove' } }, t('Remove')));
      notes.set(index, { text, node });
      shown[index].after(node);
      update();
    };
    const node = h('div', { class: 'diff-note' }, field,
      h('span', { class: 'detail-note' }, t('Ctrl/Cmd+Enter to save · Esc to cancel')),
      h('button', { class: 'button tiny', type: 'button', onclick: save }, t('Save')),
      h('button', { class: 'button tiny', type: 'button', onclick: cancelEditor }, t('Cancel')));
    field.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        cancelEditor();
      } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        save();
      }
    });
    editor = { index, node, field };
    shown[index].after(node);
    update();
    field.focus();
  }
  const body = h('pre', { class: 'diff selectable' }, shown);
  body.addEventListener('click', (event) => {
    const action = event.target.closest('[data-note-action]');
    if (action) {
      const index = Number(action.closest('[data-note-index]').dataset.noteIndex);
      if (sending || editor) return;
      if (action.dataset.noteAction === 'edit') edit(index);
      else {
        notes.get(index).node.remove();
        notes.delete(index);
        update();
      }
      return;
    }
    const line = event.target.closest('.diff-line[data-index]');
    if (line) edit(Number(line.dataset.index));
  });
  body.addEventListener('keydown', (event) => {
    if (!event.target.matches('.diff-line[data-index]')) return;
    const index = Number(event.target.dataset.index);
    const at = addressable.indexOf(index);
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      edit(index);
    } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
      event.preventDefault();
      const to = event.key === 'Home' ? 0 : event.key === 'End' ? addressable.length - 1 : Math.max(0, Math.min(addressable.length - 1, at + (event.key === 'ArrowDown' ? 1 : -1)));
      focusLine(addressable[to]);
    }
  });
  summary.addEventListener('input', update);
  const discard = h('div', { class: 'diff-discard', hidden: true },
    h('p', { class: 'dialog-text' }, t('Discard unsent review notes?')),
    h('button', { class: 'button', type: 'button', onclick: () => { discard.hidden = true; } }, t('Cancel')),
    h('button', { class: 'button warn', type: 'button', onclick: close }, t('Discard')));
  const requestClose = () => {
    if (sending) return;
    if (notes.size || summary.value.trim() || editor?.field.value.trim()) {
      discard.hidden = false;
      discard.querySelector('button').focus();
    } else close();
  };
  const cancel = (event) => {
    event.preventDefault();
    requestClose();
  };
  dialog.classList.add('wide');
  open(t('Changes on {branch}', { branch: message.branch }), [
    message.text.trim() ? body : h('p', { class: 'dialog-text' }, t('No changes on this branch yet.')),
    message.truncated || message.text.split('\n').length > DIFF_LINES ? h('span', { class: 'detail-note' }, t('The diff is too long to show whole; the rest is on the branch.')) : null,
    summary, error, discard,
  ], [h('button', { class: 'button', type: 'button', onclick: requestClose }, t('Close')), submit]);
  diffReviewOpen = true;
  dialog.addEventListener('cancel', cancel);
  dialog.addEventListener('close', () => {
    diffReviewOpen = false;
    dialog.classList.remove('wide');
    dialog.removeEventListener('cancel', cancel);
  }, { once: true });
  update();
}

function report(title, text, empty, notes) {
  const dialog = $('dialog');
  const style = { color: null, bold: false, dim: false };
  const shown = text.split('\n').slice(-DIFF_LINES).map((line) => diffLine(line, style));
  const body = text.trim() ? h('pre', { class: 'diff selectable' }, shown) : h('p', { class: 'dialog-text' }, empty);
  dialog.classList.add('wide');
  open(title, [body, notes], [h('button', { class: 'button primary', type: 'button', onclick: close }, t('Close'))]);
  dialog.addEventListener('close', () => dialog.classList.remove('wide'), { once: true });
}

export function showTests(message) {
  const notes = message.truncated ? [h('span', { class: 'detail-note' }, t('Only the end of the output is shown.'))] : [];
  report(`${message.command} · ${t(message.state)}`, message.text, t('The test printed nothing.'), notes);
}

export function showCompare(message) {
  report(t('Race · {title}', { title: message.title }), message.text, t('No agent of the race changed anything yet.'), []);
}

export { close as closeDialog, open as openDialog };
