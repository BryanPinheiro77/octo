import { h, svg } from './dom.js';
import { duration } from './format.js';
import { t } from './i18n.js';
import { ICON_BELL_OFF } from './icons.js';

export const MUTE_HOUR_MS = 3_600_000;
export const MUTE_MORNING_HOUR = 8;
export const MUTE_DURATIONS = ['hour', 'tomorrow', 'always'];
export const PHONE_TARGET = { kind: 'channel', value: 'phone' };
export const DESKTOP_CHANNEL = 'desktop';
export const PHONE_CHANNEL = 'phone';

const DONE = 'done';
const ROUTINE_CAUSE = 'routine';

export const agentTarget = (agent) => ({ kind: 'agent', value: agent.id });
export const projectTarget = (project) => ({ kind: 'project', value: project });
export const rulesOf = (overview) => (overview && Array.isArray(overview.mutes) ? overview.mutes : []);

const live = (rule, now) => rule.until === undefined || rule.until === null || rule.until > now;
const same = (a, b) => a.kind === b.kind && a.value === b.value;
const lasts = (rule) => (rule.until === undefined || rule.until === null ? Infinity : rule.until);

export function muteUntil(choice, now) {
  if (choice === 'hour') return now + MUTE_HOUR_MS;
  if (choice !== 'tomorrow') return null;
  const morning = new Date(now);
  morning.setHours(MUTE_MORNING_HOUR, 0, 0, 0);
  if (morning.getTime() <= now) morning.setDate(morning.getDate() + 1);
  return morning.getTime();
}

export function ruleFor(rules, target, now) {
  return rules.find((rule) => same(rule.target, target) && live(rule, now)) || null;
}

export function agentMute(rules, agent, now) {
  const own = ruleFor(rules, agentTarget(agent), now);
  const project = ruleFor(rules, projectTarget(agent.project), now);
  if (own && project) return lasts(own) >= lasts(project) ? { rule: own, scope: 'agent' } : { rule: project, scope: 'project' };
  if (own) return { rule: own, scope: 'agent' };
  return project ? { rule: project, scope: 'project' } : null;
}

export function channelMuted(rules, channel, now) {
  return Boolean(ruleFor(rules, { kind: 'channel', value: channel }, now));
}

export function alertFires(rules, alert, channel, now, outsideFocus = () => false) {
  if (alert.cause === ROUTINE_CAUSE) return true;
  if (alert.state !== DONE && !(alert.cause && alert.cause.checks)) return true;
  if (outsideFocus(alert)) return false;
  return !rules.some((rule) => {
    if (!live(rule, now)) return false;
    if (rule.target.kind === 'agent') return rule.target.value === alert.id;
    if (rule.target.kind === 'project') return rule.target.value === alert.project;
    return rule.target.value === channel;
  });
}

export function quietHere(rules, agent, now) {
  return Boolean(agentMute(rules, agent, now)) || channelMuted(rules, DESKTOP_CHANNEL, now);
}

export function muteLeft(rule, now) {
  return lasts(rule) === Infinity ? t('until you unmute it') : t('{time} left', { time: duration(rule.until - now) });
}

export function muteNote(mute, now) {
  const left = muteLeft(mute.rule, now);
  return mute.scope === 'project' ? t('Alerts muted for the project · {left}', { left }) : t('Alerts muted · {left}', { left });
}

export function muteChoices(target, rules, now) {
  if (ruleFor(rules, target, now)) return [{ text: t('Unmute alerts'), choice: null }];
  return [
    { text: t('Mute alerts for 1 hour'), choice: 'hour' },
    { text: t('Mute alerts until tomorrow 8:00'), choice: 'tomorrow' },
    { text: t('Mute alerts until I unmute'), choice: 'always' },
  ];
}

export function muteMessage(target, choice, now) {
  if (choice === null) return { type: 'unmute', target };
  return { type: 'mute', target, until: muteUntil(choice, now) };
}

export function muteSignature(rules, agent, now) {
  const mute = agentMute(rules, agent, now);
  return mute ? `${mute.scope}:${mute.rule.until ?? 'always'}` : '';
}

export function muteFlag(rules, agent, now) {
  const mute = agentMute(rules, agent, now);
  if (!mute) return null;
  return h('span', { class: 'mute-flag', title: muteNote(mute, now), role: 'img', 'aria-label': t('Alerts muted') }, svg(ICON_BELL_OFF));
}
