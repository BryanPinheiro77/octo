import { duration, kindColor, label, plural } from './format.js';
import { t } from './i18n.js';

export const KEEP_DAYS = 7;
export const UNDO_MS = 15000;

export const trashCount = (overview) => (overview && Number(overview.trash)) || 0;

export const trashMessage = () => ({ type: 'trash' });
export const restoreMessage = (id) => ({ type: 'restoreTrash', id });
export const purgeMessage = (id) => ({ type: 'purgeTrash', id });
export const emptyMessage = () => ({ type: 'emptyTrash' });

export const isSession = (item) => item.kind === 'session';

export function expiresIn(item, at) {
  const left = Number(item.expiresAt) - at;
  return left > 0 ? t('{time} left', { time: duration(left) }) : t('Deleting soon');
}

export function itemLines(item, at) {
  const place = isSession(item) ? plural(item.agents, t('agent'), t('agents')) : t('in {session}', { session: item.session });
  const tree = item.worktrees ? (item.branch ? item.branch : plural(item.worktrees, t('worktree'), t('worktrees'))) : null;
  const changed = item.changed ? plural(item.changed, t('file changed'), t('files changed')) : null;
  return {
    title: item.name,
    color: isSession(item) ? null : kindColor(item.agent),
    meta: [isSession(item) ? t('Session') : label(item.agent), item.project, place].filter(Boolean).join(' · '),
    keeps: [tree ? t('Worktree · {branch}', { branch: tree }) : null, changed].filter(Boolean).join(' · '),
    expires: expiresIn(item, at),
  };
}

export function trashedNotice(message) {
  const text = message.agents > 1
    ? t('Moved to trash · session {name}, {agents}', { name: message.name, agents: plural(message.agents, t('agent'), t('agents')) })
    : t('Moved to trash · {name}', { name: message.name });
  return { text, action: { label: t('Undo'), message: restoreMessage(message.item) } };
}

export const trashSignature = (items, at) => JSON.stringify([items, items.map((item) => expiresIn(item, at))]);
