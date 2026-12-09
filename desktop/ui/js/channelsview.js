import { clockText } from './connectors.js';
import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h, svg } from './dom.js';
import { hubText, t } from './i18n.js';
import { ICON_LOCK, ICON_TRASH } from './icons.js';
import { toggle } from './settings.js';
import { now } from './state.js';
import { toast } from './toast.js';
import { send } from './transport.js';
import {
  TELEGRAM_LINK_POLL_MS,
  defaultBotChoices, linkInstruction, linkLeft, removeTelegramContactMessage, removeTelegramMessage, setTelegramMessage, setTelegramTokenMessage, telegramLinkMessage, telegramMessage, telegramOf, telegramState,
  telegramStatusText, tokenProblem,
} from './channels.js';

const store = { view: null };
let flow = null;

export const channelsSignature = () => JSON.stringify([store.view, flow ? flow.kind : null]);

export function askTelegram() {
  if (flow && flow.kind === 'token') return;
  send(telegramMessage());
}

export function onTelegram(message) {
  store.view = telegramOf(message);
  if (!flow || !store.view) return;
  if (flow.kind === 'token' && flow.awaiting) {
    closeDialog();
    return;
  }
  if (flow.kind === 'link' && flow.code !== null && store.view.contacts.length > flow.known) {
    const added = store.view.contacts.at(-1);
    closeDialog();
    toast(t('{name} is linked', { name: added ? added.name : '' }), 'success');
  }
}

export function channelNotice(message) {
  if (message.tone === 'info' || message.tone === 'success') return false;
  if (!flow || flow.kind !== 'token' || !flow.awaiting) return false;
  const { refs } = flow;
  flow.awaiting = false;
  refs.key.disabled = false;
  refs.submit.disabled = false;
  refs.problem.textContent = hubText(message.text);
  return true;
}

function endFlow() {
  if (flow) clearInterval(flow.timer);
  flow = null;
}

function bindClose() {
  const dialog = $('dialog');
  dialog.addEventListener('close', () => {
    endFlow();
    dialog.replaceChildren();
  }, { once: true });
}

function submitToken() {
  if (!flow || flow.kind !== 'token' || flow.awaiting) return;
  const { refs } = flow;
  const found = tokenProblem(refs.key.value);
  if (found) {
    refs.problem.textContent = found;
    return;
  }
  send(setTelegramTokenMessage(refs.key.value.trim()));
  refs.key.value = '';
  flow.awaiting = true;
  refs.key.disabled = true;
  refs.submit.disabled = true;
  refs.problem.textContent = t('Checking the token…');
}

function openToken() {
  const key = h('input', { class: 'field', type: 'password', autocomplete: 'off', spellcheck: 'false', placeholder: '123456:ABC…', 'aria-label': t('Bot token'), 'data-field': 'telegram-token' });
  const problem = h('p', { class: 'connector-problem', role: 'alert' });
  const submit = h('button', { class: 'button primary', type: 'button', onclick: submitToken }, t('Save token'));
  const cancel = h('button', { class: 'button', type: 'button', onclick: closeDialog }, t('Cancel'));
  key.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    submitToken();
  });
  flow = { kind: 'token', awaiting: false, refs: { key, problem, submit } };
  bindClose();
  openDialog(
    t('Telegram bot token'),
    h(
      'div',
      { class: 'connector-form' },
      h('p', { class: 'dialog-text' }, t('Make a bot with @BotFather in Telegram and paste the token it gives you.')),
      key,
      problem,
      h('p', { class: 'connector-note' }, svg(ICON_LOCK), h('span', null, t('Stored in your system keychain. Never written to a bot folder or to logs.'))),
    ),
    [cancel, submit],
  );
  key.focus();
}

function linkClock(expiresAt) {
  const left = linkLeft(expiresAt, now());
  return left ? t('The code works for {time}', { time: clockText(left) }) : t('The code expired. Close this and make a new one.');
}

export function onTelegramLink(message) {
  if (!flow || flow.kind !== 'link' || flow.code !== null) return;
  const expiresAt = Number(message.expiresAt);
  const clock = h('p', { class: 'bots-hint', role: 'status' }, linkClock(expiresAt));
  flow.code = message.code;
  flow.timer = setInterval(() => {
    clock.textContent = linkClock(expiresAt);
    if (linkLeft(expiresAt, now())) send(telegramMessage());
    else clearInterval(flow.timer);
  }, TELEGRAM_LINK_POLL_MS);
  bindClose();
  openDialog(
    t('Link a contact'),
    h('div', { class: 'connector-form' }, h('p', { class: 'dialog-text' }, linkInstruction(message.code, store.view ? store.view.username : '')), h('pre', { class: 'dialog-command selectable channels-code' }, message.code), clock),
    [h('button', { class: 'button primary', type: 'button', onclick: closeDialog }, t('Close'))],
  );
}

function startLink() {
  if (!store.view || !store.view.enabled) return;
  flow = { kind: 'link', known: store.view.contacts.length, code: null, timer: 0 };
  send(telegramLinkMessage());
}

async function removeContact(contact) {
  const sure = await confirm({ title: t('Remove {name}?', { name: contact.name }), text: t('They can no longer write to your bots from Telegram.'), action: t('Remove'), danger: true });
  if (sure) send(removeTelegramContactMessage(contact.id));
}

async function removeTelegram() {
  const sure = await confirm({ title: t('Remove Telegram?'), text: t('The token, the linked contacts and the settings are forgotten. Your bots keep working.'), action: t('Remove'), danger: true });
  if (sure) send(removeTelegramMessage());
}

function row(title, hint, control) {
  return h('div', { class: 'bots-connector' }, h('span', { class: 'bots-connector-text' }, h('strong', null, title), hint ? h('span', { class: 'bots-hint' }, hint) : null), control);
}

function defaultBotSelect(view, bots) {
  const choices = defaultBotChoices(bots, view.defaultBot);
  const options = [view.defaultBot === null ? h('option', { value: '', selected: true }, t('Choose a bot')) : null, ...choices.map(([id, name]) => h('option', { value: id, selected: id === String(view.defaultBot) }, name))];
  return h('select', { class: 'field channels-select', 'data-field': 'telegram-default', 'aria-label': t('Default bot'), onchange: (event) => event.target.value && send(setTelegramMessage({ defaultBot: Number(event.target.value) })) }, ...options.filter(Boolean));
}

function contactRows(view) {
  const link = h('button', { class: 'button', type: 'button', disabled: !view.enabled, title: view.enabled ? null : t('Turn Telegram on first'), onclick: startLink }, t('Link a contact'));
  const head = row(t('Linked contacts'), view.contacts.length ? t('{count} can write to your bots', { count: view.contacts.length }) : t('Nobody is linked yet'), link);
  const rows = view.contacts.map((contact) =>
    h(
      'div',
      { class: 'bots-connector channels-contact', dataset: { contact: String(contact.id) } },
      h('span', { class: 'bots-connector-text' }, h('strong', null, contact.name || String(contact.id))),
      h('button', { class: 'icon-button', type: 'button', 'aria-label': t('Remove {name}?', { name: contact.name }), title: t('Remove'), onclick: () => removeContact(contact) }, svg(ICON_TRASH)),
    ),
  );
  return [head, ...rows];
}

export function channelsPanel(bots) {
  const view = store.view;
  const state = telegramState(view);
  const head = h('div', { class: 'bots-connectors-head' }, h('strong', null, t('Telegram')), h('span', { class: `bots-hint${state === 'problem' ? ' t-yellow' : ''}` }, view ? telegramStatusText(view) : t('Loading…')));
  const parts = [head];
  if (view && state === 'none') {
    parts.push(
      h('p', { class: 'bots-hint bots-connectors-note' }, t('Talk to your bots from Telegram: send them messages, run them with /run and answer their approvals.')),
      h('div', { class: 'bots-connectors-foot' }, h('button', { class: 'button primary', type: 'button', onclick: openToken }, t('Set token'))),
    );
  } else if (view) {
    if (view.problem) parts.push(h('p', { class: 'connector-problem bots-connectors-note', role: 'alert' }, hubText(view.problem)));
    parts.push(
      row(t('Listening'), t('Answer messages sent to the bot'), toggle(view.enabled, (on) => send(setTelegramMessage({ enabled: on })), t('Listening'))),
      row(t('Default bot'), t('Receives the messages that do not name a bot'), defaultBotSelect(view, bots)),
      row(t('Approvals in Telegram'), t('Send the approval requests of every bot with Approve and Deny buttons'), toggle(view.approvals, (on) => send(setTelegramMessage({ approvals: on })), t('Approvals in Telegram'))),
      ...contactRows(view),
      h('div', { class: 'bots-connectors-foot' }, h('button', { class: 'link-button', type: 'button', onclick: openToken }, t('Change token')), h('button', { class: 'link-button t-red', type: 'button', onclick: removeTelegram }, t('Remove Telegram'))),
    );
  }
  return h('section', { class: 'bots-connectors channels-telegram', 'aria-label': t('Telegram') }, ...parts);
}
