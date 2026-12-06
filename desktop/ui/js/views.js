import { DEFAULT_SORT, SORTS } from './format.js';
import { filterContext, formatFilter, isFiltered, matchesFilter, parseFilter } from './filter.js';

export const MAX_VIEWS = 50;
export const MAX_VIEW_NAME = 60;

export const viewsOf = (overview) => (overview && Array.isArray(overview.views) ? overview.views : []);

export const canSaveView = (filter, sort) => isFiltered(filter) || sort !== DEFAULT_SORT;

const normalized = (text) => formatFilter(parseFilter(text));

export function sameSetup(view, filter, sort) {
  return normalized(view.filter) === formatFilter(filter) && (SORTS.includes(view.sort) ? view.sort : DEFAULT_SORT) === sort;
}

export function viewStatus(views, appliedId, filter, sort) {
  if (!canSaveView(filter, sort)) return { view: null, modified: false };
  const applied = views.find((view) => view.id === appliedId);
  if (applied) return { view: applied, modified: !sameSetup(applied, filter, sort) };
  const same = views.find((view) => sameSetup(view, filter, sort));
  return { view: same || null, modified: false };
}

export function viewCounts(views, list, usage = [], everyone = list) {
  const context = filterContext(list, usage, everyone);
  const counts = new Map();
  for (const view of views) {
    const filter = parseFilter(view.filter);
    counts.set(view.id, list.reduce((total, agent) => total + (matchesFilter(agent, filter, context) ? 1 : 0), 0));
  }
  return counts;
}

export const SAVE_WAIT_MS = 10_000;

export function savedViewOf(views, pending, now) {
  if (!pending || now - pending.at > SAVE_WAIT_MS) return null;
  return views.find((view) => view.name.toLowerCase() === pending.name.toLowerCase() && !pending.before.includes(view.id)) || null;
}

export const saveMessage = (name, filter, sort) => ({ type: 'saveView', name, filter: formatFilter(filter), sort });
export const updateMessage = (id, filter, sort) => ({ type: 'updateView', id, filter: formatFilter(filter), sort });
export const renameMessage = (id, name) => ({ type: 'renameView', id, name });
export const moveMessage = (id, by) => ({ type: 'moveView', id, by });
export const deleteMessage = (id) => ({ type: 'deleteView', id });

export function canMoveView(views, id, by) {
  const at = views.findIndex((view) => view.id === id);
  return at >= 0 && at + by >= 0 && at + by < views.length;
}
