import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h, svg } from './dom.js';
import { t } from './i18n.js';
import { ICON_CHECK, ICON_COPY, ICON_LOCK } from './icons.js';
import { toggle } from './settings.js';
import { toast } from './toast.js';
import { send } from './transport.js';
import { webhookMessage } from './bots.js';

function copy(text, button) {
  navigator.clipboard.writeText(text).then(() => {
    button.replaceChildren(svg(ICON_CHECK), h('span', null, t('Copied')));
  }, () => toast(t('Could not copy the link.'), 'warn'));
}

function copyRow(value, label) {
  const input = h('input', { class: 'field connector-link-url', type: 'text', readonly: true, value, 'aria-label': label, onfocus: (event) => event.target.select() });
  const button = h('button', { class: 'button', type: 'button', onclick: (event) => copy(value, event.currentTarget) }, svg(ICON_COPY), h('span', null, t('Copy')));
  return h('div', { class: 'connector-link-row' }, input, button);
}

export function onBotWebhook(message) {
  if (!message || typeof message.token !== 'string' || !message.token) return;
  const dialog = $('dialog');
  dialog.addEventListener('close', () => dialog.replaceChildren(), { once: true });
  openDialog(
    t('Webhook token'),
    h(
      'div',
      { class: 'connector-form' },
      h('p', { class: 'dialog-text' }, t('Paste it as the secret in GitHub, or send it as `Authorization: Bearer <token>`. It is not shown again.')),
      copyRow(message.token, t('Webhook token')),
      h('p', { class: 'connector-note' }, svg(ICON_LOCK), h('span', null, t('Octo keeps it in your system keychain. This window is the only place that shows it.'))),
    ),
    [h('button', { class: 'button primary', type: 'button', onclick: closeDialog }, t('Done'))],
  );
}

async function rotate(bot, changed) {
  const sure = await confirm({ title: t('Rotate the webhook token?'), text: t('The old token stops working. Update the secret in every service that calls this bot.'), action: t('Rotate'), danger: true });
  if (!sure) return;
  send(webhookMessage(bot.id, 'rotate'));
  changed();
}

export function webhookControl(bot, changed) {
  if (!bot) return h('p', { class: 'bots-hint', 'data-field': 'webhook' }, t('Save the bot first, then turn its webhook on here.'));
  const hook = bot.webhook || null;
  const flip = toggle(Boolean(hook), (on) => { send(webhookMessage(bot.id, on ? 'on' : 'off')); changed(); }, t('Webhook'));
  const head = h('div', { class: 'bots-webhook-head' }, h('span', { class: 'bots-hint' }, t('Let GitHub or any service start this bot with an HTTP request')), flip);
  if (!hook) return h('div', { class: 'bots-webhook', 'data-field': 'webhook' }, head);
  const address = hook.url
    ? copyRow(hook.url, t('Webhook address'))
    : h('p', { class: 'bots-hint bots-webhook-offline', role: 'status' }, t('Start remote access to use webhooks'));
  const again = h('button', { class: 'link-button', type: 'button', onclick: () => rotate(bot, changed) }, t('Rotate token'));
  const open = bot.autonomy && bot.autonomy !== 'folderOnly';
  const warning = open ? h('p', { class: 'bots-hint bots-webhook-warning', role: 'note' }, t('Webhook payloads come from outside. This bot can act without asking — consider Own folder only.')) : null;
  return h('div', { class: 'bots-webhook', 'data-field': 'webhook' }, head, address, warning, again);
}
