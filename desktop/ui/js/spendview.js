import { $, h, svg } from './dom.js';
import { kindColor, kindMark, plural, versionAtLeast } from './format.js';
import { language, t } from './i18n.js';
import { ICON_NOTICE, ICON_SPEND, providerIcon } from './icons.js';
import { segmented } from './settings.js';
import { send } from './transport.js';

export const SPEND_TAB = 'spend';
export const SPEND_PERIODS = { today: 1, week: 7, month: 30, all: 400 };
export const SIDEBAR_DAYS = 30;
export const SPEND_REFRESH_MS = 60_000;
export const SPEND_WAIT_MS = 8_000;
export const SPEND_ROWS = { models: 5, agents: 6, projects: 5, devices: 5 };
export const SPEND_NO_PRICE = 'no price';
export const SPEND_SINCE = '0.2.63';
export const UNKNOWN_MODEL = '(unknown)';

const MICRO = 1_000_000;
const FINEST_MICRO = 100;
const CENT_MICRO = 10_000;
const DAY_MS = 86_400_000;
const TOKEN_UNITS = ['', 'k', 'M', 'B'];
const STEP_FACTORS = [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10];
const TICKS = 3;
const PLOT_TOP = 7;
const PLOT_HEIGHT = 137;
const PLOT_BASE = 129;
const TICK_STEP = 43;
const TIP_WIDTH = 210;
const TIP_GAP = 10;
const X_LABELS = 5;
const NAME_LIMIT = 3;

export const spendMessage = (days) => ({ type: 'spend', days });

export function fixed(value, digits, locale = language()) {
  return value.toLocaleString(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits });
}

const grouped = (whole) => String(whole).replace(/\B(?=(\d{3})+(?!\d))/g, ',');

export function money(micro) {
  const units = Math.max(0, Math.round(Number(micro) || 0));
  if (units === 0) return '$0.00';
  if (units < FINEST_MICRO) return '<$0.0001';
  if (units < CENT_MICRO) return `$0.${String(Math.floor((units + FINEST_MICRO / 2) / FINEST_MICRO)).padStart(4, '0')}`;
  const cents = Math.floor((units + CENT_MICRO / 2) / CENT_MICRO);
  return `$${grouped(Math.floor(cents / 100))}.${String(cents % 100).padStart(2, '0')}`;
}

export function sidebarMoney(micro) {
  const dollars = Math.max(0, Number(micro) || 0) / MICRO;
  return dollars >= 10 ? `$${grouped(Math.round(dollars))}` : money(micro);
}

export const modelLabel = (model) => model || UNKNOWN_MODEL;

export const spendCapable = (version, remote) => !remote || versionAtLeast(version, SPEND_SINCE);

export function tokenCount(value, locale = language()) {
  let amount = Math.max(0, Number(value) || 0);
  let unit = 0;
  while (amount >= 999.95 && unit < TOKEN_UNITS.length - 1) {
    amount /= 1000;
    unit += 1;
  }
  return unit === 0 ? String(Math.round(amount)) : `${fixed(amount, 1, locale)}${TOKEN_UNITS[unit]}`;
}

export const volume = (counts) => (counts ? (Number(counts.input) || 0) + (Number(counts.output) || 0) + (Number(counts.cacheRead) || 0) + (Number(counts.cacheWrite) || 0) : 0);

const dayNumber = (text) => {
  const [year, month, date] = String(text).split('-').map(Number);
  return Date.UTC(year, month - 1, date) / DAY_MS;
};
const dayText = (number) => new Date(number * DAY_MS).toISOString().slice(0, 10);

export function periodLength(report) {
  const length = dayNumber(report.to) - dayNumber(report.from) + 1;
  return Number.isInteger(length) && length > 0 ? length : 0;
}

export function dayLabel(day, locale = language(), withYear = false) {
  return new Date(dayNumber(day) * DAY_MS).toLocaleDateString(locale, { month: 'short', day: 'numeric', ...(withYear ? { year: 'numeric' } : {}), timeZone: 'UTC' });
}

const crossesYears = (first, last) => first.slice(0, 4) !== last.slice(0, 4);

function weekday(day, locale = language()) {
  return new Date(dayNumber(day) * DAY_MS).toLocaleDateString(locale, { weekday: 'short', timeZone: 'UTC' });
}

export function spendDays(report) {
  const length = periodLength(report);
  const known = new Map((report.days || []).map((row) => [row.day, row]));
  const models = new Map((report.dayModels || []).map((entry) => [entry.day, entry]));
  const first = dayNumber(report.from);
  return Array.from({ length }, (_, offset) => {
    const day = dayText(first + offset);
    const row = known.get(day);
    return { day, tokens: row ? row.tokens : {}, cost: row ? Number(row.cost) || 0 : 0, unpriced: Boolean(row && row.unpriced), runs: row ? Number(row.runs) || 0 : 0, models: models.get(day) || null };
  });
}

export function activeDays(days) {
  const first = days.findIndex((day) => day.runs || volume(day.tokens));
  return first > 0 ? days.slice(first) : days;
}

function niceStep(raw) {
  if (raw <= 0) return MICRO;
  const power = 10 ** Math.floor(Math.log10(raw));
  const factor = raw / power;
  const nice = STEP_FACTORS.find((candidate) => candidate >= factor) || 10;
  return Math.max(1, Math.round(nice * power));
}

function tickText(micro) {
  return micro % MICRO === 0 ? `$${grouped(micro / MICRO)}` : money(micro);
}

export function spendChart(days) {
  const peak = days.reduce((best, day) => (day.cost > (best ? best.cost : 0) ? day : best), null);
  const step = niceStep((peak ? peak.cost : 0) / TICKS);
  const axisMax = step * TICKS;
  const ticks = Array.from({ length: TICKS + 1 }, (_, index) => ({ value: step * (TICKS - index), text: tickText(step * (TICKS - index)) }));
  const bars = days.map((day) => {
    const height = day.cost > 0 ? Math.max(2, Math.round((day.cost / axisMax) * PLOT_BASE)) : 0;
    return { ...day, height, radius: Math.min(4, Math.floor(height / 2)) };
  });
  const withYear = crossesYears(days[0].day, days[days.length - 1].day);
  const marks = days.length <= X_LABELS ? days.map((_, index) => index) : Array.from({ length: X_LABELS }, (_, index) => Math.round((index * (days.length - 1)) / (X_LABELS - 1)));
  return { bars, ticks, axisMax, peak, withYear, labels: marks.map((index) => ({ index, text: dayLabel(days[index].day, language(), withYear) })) };
}

export function dayTip(day, withYear = false) {
  const empty = !day.runs && !volume(day.tokens);
  const byModel = day.models && !empty ? day.models : null;
  const modelLines = byModel
    ? [
        ...byModel.rows.map((row) => [modelLabel(row.model), row.unpriced && !row.cost ? t(SPEND_NO_PRICE) : money(row.cost)]),
        ...(byModel.others ? [[t('{count} more', { count: byModel.others.keys }), byModel.others.unpriced && !byModel.others.cost ? t(SPEND_NO_PRICE) : money(byModel.others.cost)]] : []),
      ]
    : null;
  const lines = empty
    ? []
    : modelLines || [
        [t('input'), tokenCount(day.tokens.input)],
        [t('output'), tokenCount(day.tokens.output)],
        [t('cache read'), tokenCount(day.tokens.cacheRead)],
        [t('cache write'), tokenCount(day.tokens.cacheWrite)],
      ];
  return {
    head: `${weekday(day.day)} · ${dayLabel(day.day, language(), withYear)}`,
    cost: day.unpriced && !day.cost ? t(SPEND_NO_PRICE) : money(day.cost),
    lines,
    unpriced: day.unpriced && day.cost > 0 && !modelLines,
    foot: empty ? t('no usage') : t('{agents} · {tokens} tokens', { agents: plural(day.runs, t('agent'), t('agents')), tokens: tokenCount(volume(day.tokens)) }),
  };
}

export function foldRows(cut, limit) {
  const rows = (cut && cut.rows ? cut.rows : []).slice(0, limit);
  const rest = (cut && cut.rows ? cut.rows : []).slice(limit);
  const others = cut && cut.others ? cut.others : null;
  const count = rest.length + (others ? Number(others.keys) || 0 : 0);
  if (!count) return { rows, more: null };
  const pieces = [...rest, ...(others ? [others] : [])];
  const more = {
    count,
    cost: pieces.reduce((sum, piece) => sum + (Number(piece.cost) || 0), 0),
    tokens: pieces.reduce((sum, piece) => sum + volume(piece.tokens), 0),
    unpriced: pieces.some((piece) => piece.unpriced),
  };
  return { rows, more };
}

export const unpricedRow = (row) => Boolean(row.unpriced) && !row.cost;

export function barShare(cost, rows, more) {
  const top = Math.max(0, ...rows.map((row) => Number(row.cost) || 0), more ? more.cost : 0);
  const own = Number(cost) || 0;
  return top && own > 0 ? Math.max(2, Math.round((100 * own) / top)) : 0;
}

function namesOf(models) {
  const shown = models.slice(0, NAME_LIMIT).join(', ');
  return models.length > NAME_LIMIT ? `${shown} +${models.length - NAME_LIMIT}` : shown;
}

export function spendView(report, period) {
  const totals = report.totals;
  const length = activeDays(spendDays(report)).length;
  const counts = totals.tokens || {};
  const models = totals.unpricedModels || [];
  const deleted = report.agents.others ? null : report.agents.rows.filter((row) => row.deleted).length;
  const withYear = crossesYears(report.from, report.to);
  const range = period === 'today' ? t('Today, {day}', { day: dayLabel(report.to) }) : `${dayLabel(report.from, language(), withYear)} – ${dayLabel(report.to, language(), withYear)}`;
  const empty = !totals.lines;
  const notes = [];
  if (length > 1 && totals.cost) notes.push(t('{amount} a day', { amount: money(totals.cost / length) }));
  if (models.length) notes.push(models.length === 1 ? t('1 model has no price') : t('{count} models have no price', { count: models.length }));
  const ran = period === 'today' ? t('distinct agents that ran today') : t('distinct agents that ran');
  return {
    empty,
    subtitle: empty ? t('Nothing recorded yet · valued at API prices') : `${range} · ${t('valued at API prices, not what your plan charges')}`,
    cost: money(totals.cost),
    costNote: notes.join(' · '),
    tokens: tokenCount(volume(counts)),
    tokensNote: t('in {input} · out {output} · cache r {read} · w {write}', { input: tokenCount(counts.input), output: tokenCount(counts.output), read: tokenCount(counts.cacheRead), write: tokenCount(counts.cacheWrite) }),
    agents: String(totals.runs),
    agentsNote: deleted ? `${ran}, ${t('{count} since deleted', { count: deleted })}` : ran,
    notice: models.length
      ? {
          title: models.length === 1 ? t('No price for 1 model.') : t('No price for {count} models.', { count: models.length }),
          text: `${namesOf(models)} ${models.length === 1 ? t('counts in tokens but not in cost, so the total above is a floor.') : t('count in tokens but not in cost, so the total above is a floor.')}`,
        }
      : null,
    models: foldRows(report.models, SPEND_ROWS.models),
    agentRows: foldRows(report.agents, SPEND_ROWS.agents),
    projects: foldRows(report.projects, SPEND_ROWS.projects),
    devices: foldRows(report.devices, SPEND_ROWS.devices),
  };
}

const reports = new Map();
let shown = { period: 'month' };
let asked = null;
let painted = '';
let actions = { newSession: () => {}, capable: () => true };

export function initSpend(spendActions) {
  actions = { capable: () => true, ...spendActions };
}

export function spendReport(days) {
  const entry = reports.get(days);
  return entry ? entry.report : null;
}

export function forgetSpend() {
  reports.clear();
  asked = null;
  painted = '';
}

export function refreshSpendLine() {
  if (!actions.capable()) return;
  send(spendMessage(SIDEBAR_DAYS));
}

export function askSpend(days) {
  if (!actions.capable()) return;
  asked = { days, at: Date.now() };
  send(spendMessage(days));
}

export function onSpend(report) {
  const days = periodLength(report);
  reports.set(days, { report, at: Date.now() });
  if (asked && asked.days === days) asked = null;
  painted = '';
}

const shownDays = () => SPEND_PERIODS[shown.period];

export function showSpend() {
  painted = '';
  askSpend(shownDays());
  renderSpend();
  setTimeout(() => renderSpend(), SPEND_WAIT_MS + 50);
}

function pickPeriod(period) {
  shown = { period };
  painted = '';
  askSpend(shownDays());
  renderSpend();
  setTimeout(() => renderSpend(), SPEND_WAIT_MS + 50);
}

export function renderSpendLine() {
  const host = $('open-spend');
  host.hidden = !actions.capable();
  if (host.hidden) return;
  const report = spendReport(SIDEBAR_DAYS);
  const amount = report && report.totals.lines ? `${sidebarMoney(report.totals.cost)} · ${SIDEBAR_DAYS}d` : '–';
  const title = report && report.totals.lines ? `${t('Spend')} · ${money(report.totals.cost)} ${t('at API prices')}` : t('Spend');
  const signature = JSON.stringify([amount, title, language()]);
  if (host.dataset.signature === signature) return;
  host.dataset.signature = signature;
  host.title = title;
  host.setAttribute('aria-label', title);
  host.replaceChildren(svg(ICON_SPEND), h('span', { class: 'session-name' }, t('Spend')), h('span', { class: 'spend-line-amount' }, amount));
}

function stat(label, value, note, modifier) {
  return h('div', { class: 'spend-stat' }, h('span', { class: 'caps' }, label), h('span', { class: 'spend-figure' }, value), h('span', { class: `spend-stat-note${modifier ? ` ${modifier}` : ''}` }, note));
}

function notice(title, text, tone) {
  return h('div', { class: `spend-notice${tone ? ` ${tone}` : ''}`, role: tone === 'error' ? 'alert' : 'status' }, svg(ICON_NOTICE), h('span', { class: 'spend-notice-text' }, h('strong', null, title), ' ', h('span', null, text)));
}

function pill() {
  return h('span', { class: 'spend-pill' }, t(SPEND_NO_PRICE));
}

function costCell(row) {
  if (unpricedRow(row)) return h('span', { class: 'spend-cost' }, pill());
  return h('span', { class: 'spend-cost', title: row.unpriced ? t('Some of this use has no price, so the cost is a floor') : null }, `${row.unpriced ? '≥' : ''}${money(row.cost)}`);
}

function bar(share, muted, narrow) {
  return h('span', { class: `spend-share${narrow ? ' narrow' : ''}` }, share ? h('span', { class: `spend-share-fill${muted ? ' muted' : ''}`, style: `width:${share}%` }) : null);
}

function moreRow(more, rows, withTokens) {
  return h(
    'div',
    { class: 'spend-row' },
    h('span', { class: 'spend-name more' }, t('{count} more', { count: more.count })),
    bar(barShare(more.cost, rows, more), true),
    withTokens ? h('span', { class: 'spend-tokens' }, tokenCount(more.tokens)) : null,
    costCell(more),
  );
}

function cut(title, heads, rows) {
  return h(
    'div',
    { class: 'spend-cut' },
    h('div', { class: 'spend-cut-head' }, h('span', { class: 'caps spend-cut-title' }, title), heads.map((head) => h('span', { class: 'caps spend-colhead' }, head))),
    rows,
  );
}

function modelsCut(fold) {
  const rows = fold.rows.map((row) =>
    h('div', { class: 'spend-row' }, h('span', { class: 'spend-name', title: modelLabel(row.model) }, modelLabel(row.model)), bar(unpricedRow(row) ? 0 : barShare(row.cost, fold.rows, fold.more)), h('span', { class: 'spend-tokens' }, tokenCount(volume(row.tokens))), costCell(row)),
  );
  return cut(t('By model'), [t('Tokens'), t('Cost')], [...rows, fold.more ? moreRow(fold.more, fold.rows, true) : null]);
}

function agentMark(kind) {
  const icon = providerIcon(kind);
  return h('span', { class: 'spend-mark', style: `color:${kindColor(kind)}` }, icon ? svg(icon) : kindMark(kind));
}

function agentsCut(fold) {
  const rows = fold.rows.map((row) =>
    h(
      'div',
      { class: `spend-row${row.deleted ? ' deleted' : ''}` },
      agentMark(row.kind),
      h('span', { class: 'spend-name', title: row.name }, row.name),
      h('span', { class: 'spend-where' }, h('span', { class: 'spend-project', title: row.project || null }, row.project || ''), row.deleted ? h('span', { class: 'spend-tag' }, t('deleted')) : null),
      bar(unpricedRow(row) ? 0 : barShare(row.cost, fold.rows, fold.more), false, true),
      costCell(row),
    ),
  );
  const more = fold.more
    ? h('div', { class: 'spend-row' }, h('span', { class: 'spend-mark' }), h('span', { class: 'spend-name more' }, t('{count} more', { count: fold.more.count })), h('span', { class: 'spend-where' }), bar(barShare(fold.more.cost, fold.rows, fold.more), true, true), costCell(fold.more))
    : null;
  return cut(t('By agent'), [t('Cost')], [...rows, more]);
}

function namedCut(title, fold, nameOf) {
  const rows = fold.rows.map((row) => h('div', { class: 'spend-row' }, h('span', { class: 'spend-name', title: nameOf(row) }, nameOf(row)), bar(unpricedRow(row) ? 0 : barShare(row.cost, fold.rows, fold.more)), costCell(row)));
  return cut(title, [t('Cost')], [...rows, fold.more ? moreRow(fold.more, fold.rows, false) : null]);
}

function fillTip(node, tip) {
  node.replaceChildren(
    h('div', { class: 'spend-tip-head' }, h('span', { class: 'caps' }, tip.head), h('span', { class: 'spend-tip-cost' }, tip.cost)),
    tip.lines.length ? h('div', { class: 'spend-tip-lines' }, tip.lines.map(([name, count]) => h('div', { class: 'spend-tip-line' }, h('span', null, name), h('span', null, count)))) : null,
    tip.unpriced ? h('div', { class: 'spend-tip-line' }, h('span', null, t('some models')), h('span', { class: 'spend-tip-unpriced' }, t(SPEND_NO_PRICE))) : null,
    h('div', { class: 'spend-tip-foot' }, tip.foot),
  );
}

function chartSection(days) {
  const chart = spendChart(days);
  const peak = chart.peak ? `${t('peak')} ${money(chart.peak.cost)} · ${dayLabel(chart.peak.day, language(), chart.withYear)}` : '';
  const columns = chart.bars.map((day, index) =>
    h('span', { class: 'spend-col-bar', dataset: { index: String(index) } }, day.height ? h('span', { class: 'spend-bar', style: `height:${day.height}px;border-radius:${day.radius}px ${day.radius}px 0 0` }) : null),
  );
  const tipBox = h('div', { class: 'spend-tip', role: 'presentation', hidden: true });
  const live = h('span', { class: 'sr-only', 'aria-live': 'polite' });
  const bars = h('div', { class: 'spend-bars', role: 'group', tabindex: '0', 'aria-label': t('Cost per day. Use the arrow keys to read each day.') }, columns);
  const plot = h(
    'div',
    { class: 'spend-plot' },
    chart.ticks.map((_, index) => h('span', { class: `spend-grid${index === TICKS ? ' base' : ''}`, style: `top:${PLOT_TOP + index * TICK_STEP - (index === TICKS ? 1 : 0)}px` })),
    bars,
    tipBox,
    h('div', { class: 'spend-xlabels' }, chart.labels.map((label) => h('span', null, label.text))),
  );
  let active = -1;
  const show = (index) => {
    if (index === active) return;
    active = index;
    columns.forEach((column, at) => column.classList.toggle('active', at === index));
    tipBox.hidden = index < 0;
    if (index < 0) {
      live.textContent = '';
      return;
    }
    const tip = dayTip(chart.bars[index], chart.withYear);
    fillTip(tipBox, tip);
    live.textContent = `${tip.head}: ${tip.cost}, ${tip.foot}`;
    const column = columns[index];
    const room = plot.clientWidth - (column.offsetLeft + column.offsetWidth + TIP_GAP);
    tipBox.style.left = `${room >= TIP_WIDTH ? column.offsetLeft + column.offsetWidth + TIP_GAP : Math.max(0, column.offsetLeft - TIP_WIDTH - TIP_GAP)}px`;
  };
  columns.forEach((column, index) => column.addEventListener('mouseenter', () => show(index)));
  plot.addEventListener('mouseleave', () => show(-1));
  bars.addEventListener('focus', () => show(active >= 0 ? active : chart.bars.length - 1));
  bars.addEventListener('blur', () => show(-1));
  bars.addEventListener('keydown', (event) => {
    const last = chart.bars.length - 1;
    const next = { ArrowLeft: Math.max(0, active - 1), ArrowRight: Math.min(last, active + 1), Home: 0, End: last }[event.key];
    if (event.key === 'Escape') {
      show(-1);
      return;
    }
    if (next === undefined) return;
    event.preventDefault();
    show(next);
  });
  return h(
    'section',
    { class: 'spend-chart' },
    h('div', { class: 'spend-chart-head' }, h('span', { class: 'caps' }, t('Cost per day · at API prices')), h('span', { class: 'spend-peak' }, peak)),
    h('div', { class: 'spend-chart-body' }, h('div', { class: 'spend-axis' }, chart.ticks.map((tick, index) => h('span', { style: `top:${index * TICK_STEP}px` }, tick.text))), plot),
    live,
  );
}

function emptyState() {
  return h(
    'div',
    { class: 'empty spend-empty' },
    h('div', { class: 'spend-empty-title' }, t('No usage yet')),
    h('p', { class: 'spend-empty-text' }, t('Once an agent runs, its tokens are counted here and valued at API prices. Past use is kept even after an agent is deleted.')),
    h('button', { class: 'button primary', type: 'button', onclick: () => actions.newSession() }, h('span', null, t('New session')), h('span', { class: 'kbd' }, 'ctrl N')),
  );
}

function periodButtons() {
  return segmented([['today', t('Today')], ['week', t('7 days')], ['month', t('30 days')], ['all', t('All')]], shown.period, pickPeriod, t('Period'));
}

function head(subtitle) {
  return h('header', { class: 'spend-head' }, h('div', { class: 'spend-headline' }, h('h1', { class: 'spend-title' }, t('Spend')), h('div', { class: 'spend-subtitle' }, subtitle)), periodButtons());
}

function body(report) {
  const view = spendView(report, shown.period);
  if (view.empty) return [head(view.subtitle), emptyState()];
  const days = spendDays(report);
  const plotted = shown.period === 'all' ? activeDays(days) : days;
  return [
    head(view.subtitle),
    h('div', { class: 'spend-stats' }, stat(t('Cost · at API prices'), view.cost, view.costNote), stat(t('Tokens'), view.tokens, view.tokensNote, 'mono'), stat(t('Agents'), view.agents, view.agentsNote)),
    view.notice ? notice(view.notice.title, view.notice.text, 'warn') : null,
    plotted.length > 1 ? chartSection(plotted) : null,
    h('div', { class: 'spend-pair' }, modelsCut(view.models), agentsCut(view.agentRows)),
    h('div', { class: 'spend-pair' }, namedCut(t('By project'), view.projects, (row) => row.project), namedCut(t('By device'), view.devices, (row) => row.device)),
  ];
}

export function renderSpend() {
  const host = $('spend-view');
  const days = shownDays();
  const entry = reports.get(days);
  const failed = !entry && asked && asked.days === days && Date.now() - asked.at > SPEND_WAIT_MS;
  const signature = JSON.stringify([shown.period, entry ? entry.at : 0, Boolean(failed), language()]);
  if (painted === signature) return;
  painted = signature;
  if (entry) {
    host.replaceChildren(...body(entry.report).filter(Boolean));
    return;
  }
  const subtitle = failed ? t('Could not read the spend') : t('Reading the spend…');
  host.replaceChildren(
    ...[
      head(subtitle),
      failed ? notice(t('Could not read the spend.'), t('Octo did not answer. Try again in a moment.'), 'error') : null,
      failed ? h('button', { class: 'button spend-retry', type: 'button', onclick: showSpend }, t('Try again')) : null,
    ].filter(Boolean),
  );
}
