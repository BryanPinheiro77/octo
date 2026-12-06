import { closeDialog, openDialog } from './dialogs.js';
import { $, h } from './dom.js';
import { cacheHitRate, compactCount, kindColor, label } from './format.js';
import { t } from './i18n.js';
import { segmented } from './settings.js';

export const RANGES = ['today', 'week'];
export const ORDERS = ['usage', 'name'];
export const consumptionMessage = () => ({ type: 'consumption' });

const byName = (nameOf) => (a, b) => String(nameOf(a)).localeCompare(String(nameOf(b)), undefined, { sensitivity: 'base', numeric: true });

export function consumptionLines(breakdown, range, order) {
  const key = range === 'today' ? 'today' : 'week';
  const total = breakdown ? Number(breakdown[key]) || 0 : 0;
  const rank = (list, nameOf) => {
    const lines = (list || [])
      .map((item) => ({ ...item, tokens: Number(item[key]) || 0, share: total ? Math.round((100 * (Number(item[key]) || 0)) / total) : 0 }))
      .filter((line) => line.tokens > 0);
    const alphabetical = byName(nameOf);
    return lines.sort(order === 'name' ? alphabetical : (a, b) => b.tokens - a.tokens || alphabetical(a, b));
  };
  return { total, agents: rank(breakdown && breakdown.agents, (line) => line.name), projects: rank(breakdown && breakdown.projects, (line) => line.project) };
}

export function modelLines(models) {
  return (models || []).flatMap((entry) => {
    const rate = cacheHitRate(entry.counts);
    return rate === null ? [] : [t('{model}: {percent}% from cache', { model: entry.model, percent: rate })];
  });
}

function lineRow(line, title, color) {
  return h(
    'div',
    { class: 'consumption-row' },
    h('span', { class: 'consumption-name', style: color ? `color:${color}` : '', title: [title, ...modelLines(line.models)].join(String.fromCharCode(10)) }, title),
    h('span', { class: 'consumption-tokens' }, t('{count} tok', { count: compactCount(line.tokens) })),
    h('span', { class: 'consumption-share t-faint' }, `${line.share}%`),
  );
}

function section(title, rows, empty) {
  return h('div', { class: 'consumption-section' }, h('span', { class: 'caps' }, title), rows.length ? rows : h('span', { class: 'detail-note' }, empty));
}

let shown = { range: 'today', order: 'usage', breakdown: null };

function body() {
  const lines = consumptionLines(shown.breakdown, shown.range, shown.order);
  const pick = (patch) => {
    shown = { ...shown, ...patch };
    paint();
  };
  const head = h(
    'div',
    { class: 'consumption-controls' },
    segmented([['today', t('Today')], ['week', t('7 days')]], shown.range, (range) => pick({ range }), t('Period')),
    segmented([['usage', t('Most used')], ['name', t('Name (A-Z)')]], shown.order, (order) => pick({ order }), t('Sort')),
  );
  const agents = lines.agents.map((line) => lineRow(line, `${line.name} · ${label(line.kind)}`, kindColor(line.kind)));
  const projects = lines.projects.map((line) => lineRow(line, line.project, null));
  return [
    head,
    h('span', { class: 'detail-note' }, t('{count} tok in total · read from the session logs', { count: compactCount(lines.total) })),
    section(t('Agents'), agents, t('No usage recorded in this period.')),
    section(t('Projects'), projects, t('No usage recorded in this period.')),
  ];
}

function paint() {
  const content = $('dialog').querySelector('.consumption');
  if (content) content.replaceChildren(...body());
}

export function showConsumption(message) {
  shown = { ...shown, breakdown: message };
  openDialog(t('Token usage'), h('div', { class: 'consumption' }, body()), [h('button', { class: 'button primary', type: 'button', onclick: closeDialog }, t('Close'))]);
}
