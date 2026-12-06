import { duration } from './format.js';
import { filterContext, formatFilter, isFiltered, matchesFilter, parseFilter } from './filter.js';
import { t } from './i18n.js';
import { muteUntil } from './mute.js';
import { viewsOf } from './views.js';

const live = (focus, now) => Boolean(focus) && (focus.until === undefined || focus.until === null || focus.until > now);

export function focusText(focus, views) {
  if (focus.on.kind !== 'view') return focus.on.value;
  const view = views.find((one) => one.id === focus.on.value);
  return view ? view.filter : null;
}

export function focusScope(overview, agents, usage, now) {
  const focus = overview && overview.focus;
  if (!live(focus, now)) return null;
  const text = focusText(focus, viewsOf(overview));
  if (text === null) return null;
  return { focus, text, filter: parseFilter(text), context: filterContext(agents, usage, agents) };
}

export const inFocus = (scope, agent) => matchesFilter(agent, scope.filter, scope.context);

export const outsideFocus = (scope, agent) => Boolean(scope) && !inFocus(scope, agent);

export function focusTarget(filter, { view, modified }) {
  if (!isFiltered(filter)) return null;
  return view && !modified ? { kind: 'view', value: view.id } : { kind: 'filter', value: formatFilter(filter) };
}

export const focusMessage = (target, choice, now) => ({ type: 'setFocus', on: target, until: muteUntil(choice, now) });
export const clearFocusMessage = () => ({ type: 'clearFocus' });

export function focusChoices() {
  return [
    { text: t('Focus for 1 hour'), choice: 'hour' },
    { text: t('Focus until tomorrow 8:00'), choice: 'tomorrow' },
    { text: t('Focus until I turn it off'), choice: 'always' },
  ];
}

export function focusLeft(focus, now) {
  return focus.until === undefined || focus.until === null ? t('until you turn it off') : t('{time} left', { time: duration(focus.until - now) });
}

export function focusNote(scope, agents, now) {
  const inside = agents.filter((agent) => inFocus(scope, agent)).length;
  return [
    t('Focus on · only these agents alert you, questions always do'),
    t('{inside} of {total} agents in the focus', { inside, total: agents.length }),
    scope.text,
    focusLeft(scope.focus, now),
  ].filter(Boolean).join('\n');
}
