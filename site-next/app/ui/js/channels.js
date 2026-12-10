import { t } from './i18n.js';

export const TELEGRAM_LINK_POLL_MS = 3_000;

export const telegramMessage = () => ({ type: 'telegram' });

export const setTelegramTokenMessage = (token) => ({ type: 'setTelegramToken', token });

export const telegramLinkMessage = () => ({ type: 'telegramLink' });

export function setTelegramMessage({ enabled, defaultBot, approvals }) {
  const message = { type: 'setTelegram' };
  if (enabled !== undefined) message.enabled = enabled;
  if (defaultBot !== undefined) message.defaultBot = defaultBot;
  if (approvals !== undefined) message.approvals = approvals;
  return message;
}

export const removeTelegramContactMessage = (id) => ({ type: 'removeTelegramContact', id });

export const removeTelegramMessage = () => ({ type: 'removeTelegram' });

export function telegramOf(message) {
  if (!message || typeof message.configured !== 'boolean') return null;
  return {
    configured: message.configured,
    enabled: Boolean(message.enabled),
    username: message.username || '',
    defaultBot: message.defaultBot ?? null,
    approvals: Boolean(message.approvals),
    contacts: Array.isArray(message.contacts) ? message.contacts.filter(Boolean) : [],
    problem: message.problem || '',
  };
}

export function telegramState(view) {
  if (!view || !view.configured) return 'none';
  if (view.problem) return 'problem';
  return view.enabled ? 'on' : 'off';
}

export function telegramStatusText(view) {
  const handle = view && view.username ? `@${view.username}` : '';
  const state = telegramState(view);
  if (state === 'none') return t('Not set up');
  if (state === 'problem') return handle ? t('{bot} · problem', { bot: handle }) : t('Problem');
  const word = state === 'on' ? t('On') : t('Off');
  return handle ? `${handle} · ${word}` : word;
}

export const linkInstruction = (code, username) => t('Send /link {code} to @{bot} in Telegram', { code, bot: username });

export function linkLeft(expiresAt, now) {
  return Math.max(0, expiresAt - now);
}

export function defaultBotChoices(bots, current) {
  const known = bots.some((bot) => bot.id === current);
  const options = bots.map((bot) => [String(bot.id), bot.name]);
  return known || current === null ? options : [[String(current), t('Removed bot')], ...options];
}

export const tokenProblem = (token) => (String(token).trim() ? '' : t('Paste the token from @BotFather.'));
