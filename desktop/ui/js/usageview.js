import { h, svg } from './dom.js';
import { cacheHitRate, compactCount, duration, freshTokens, kindColor, kindMark, label, resetMoment, usageColor } from './format.js';
import { language, t } from './i18n.js';
import { ICON_CPU, ICON_MEMORY, providerIcon } from './icons.js';

const RING_CENTER = 18;
const RING_OUTER = 16.5;
const RING_STEP = 4.5;
const USAGE_RINGS = 2;
const SYSTEM_EVENT = 'system-usage';
const SYSTEM_METERS = [
  { key: 'cpu', label: 'CPU', icon: ICON_CPU },
  { key: 'memory', label: 'Memory', icon: ICON_MEMORY },
];
const SYSTEM_RING = `<svg class="ring" width="36" height="36" viewBox="0 0 36 36" aria-hidden="true"><circle class="ring-track" cx="${RING_CENTER}" cy="${RING_CENTER}" r="${RING_OUTER}"/><circle class="ring-fill" cx="${RING_CENTER}" cy="${RING_CENTER}" r="${RING_OUTER}" pathLength="100" stroke-dasharray="0 100"/></svg>`;

let systemSample = null;

const usedPercent = (window) => Math.max(0, Math.min(100, window.used));

function ringCircles(window, index) {
  const radius = RING_OUTER - index * RING_STEP;
  const circle = `cx="${RING_CENTER}" cy="${RING_CENTER}" r="${radius}"`;
  const used = usedPercent(window);
  const dash = used < 100 ? ` pathLength="100" stroke-dasharray="${used} 100"` : '';
  return `<circle class="ring-track" ${circle}/><circle class="ring-fill" ${circle}${dash} style="stroke:${usageColor(window.used)}"/>`;
}

export function usageRing(entry) {
  const icon = providerIcon(entry.kind);
  const rings = entry.windows.slice(0, USAGE_RINGS).map(ringCircles).join('');
  const ring = h(
    'div',
    { class: 'usage-ring', role: 'img', dataset: { kind: entry.kind } },
    svg(`<svg class="ring" width="36" height="36" viewBox="0 0 36 36" aria-hidden="true">${rings}</svg>`),
    h('span', { class: 'usage-ring-icon' }, icon ? svg(icon) : h('span', { class: 'summary-mark', style: `color:${kindColor(entry.kind)}` }, kindMark(entry.kind))),
  );
  return ring;
}

export function ringTip(entry, at) {
  const lines = entry.windows.map((window) => {
    const moment = resetMoment(window, at, Date.now(), language());
    const resets = window.resetsAt ? ` · ${t('resets in {time}', { time: duration(window.resetsAt - at) })}${moment ? ` · ${moment}` : ''}` : '';
    return `${t(window.label)} ${Math.round(window.used)}%${resets}`;
  });
  if (entry.credits !== null && entry.credits !== undefined) lines.push(t('funds {amount}', { amount: `$${entry.credits.toFixed(2)}` }));
  if (entry.problem) lines.push(t(entry.problem));
  return [label(entry.kind), ...lines].join('\n');
}

export function tokenReading(agent) {
  const tokens = agent.tokens;
  if (!tokens) return null;
  const { total } = tokens;
  const fresh = freshTokens(total);
  if (!fresh && !total.cacheRead) return null;
  const share = tokens.planShare ? t('≈{percent}% of the 5h window', { percent: tokens.planShare }) : null;
  const text = [t('{count} tok', { count: compactCount(fresh) }), share].filter(Boolean).join(' · ');
  const lines = [
    t('in {input} · out {output}', { input: compactCount(total.input), output: compactCount(total.output) }),
    t('cache {read} read · {write} written', { read: compactCount(total.cacheRead), write: compactCount(total.cacheWrite) }),
  ];
  for (const entry of tokens.models || []) {
    const rate = cacheHitRate(entry.counts);
    if (rate !== null) lines.push(t('{model}: {percent}% from cache', { model: entry.model, percent: rate }));
  }
  if (share) lines.push(t('Estimate: the use of the window split by the tokens Octo saw'));
  return { text, tip: lines.join('\n'), fresh };
}

export function tokenFlag(agent) {
  const reading = tokenReading(agent);
  return reading ? h('div', { class: 'card-tokens', title: reading.tip }, reading.text) : null;
}

export function systemReadings(sample) {
  return SYSTEM_METERS.map((meter) => {
    const used = Math.max(0, Math.min(100, Number(sample[meter.key]) || 0));
    const text = `${Math.round(used)}%`;
    return { key: meter.key, used, text, color: usageColor(used), tip: `${t(meter.label)} ${text}` };
  });
}

function systemMeter(meter) {
  return h(
    'span',
    { class: 'system-meter', role: 'img', dataset: { meter: meter.key } },
    h('span', { class: 'system-ring' }, svg(SYSTEM_RING), h('span', { class: 'system-ring-icon' }, svg(meter.icon))),
    h('span', { class: 'system-pct' }),
  );
}

function paintMeters(host, sample) {
  for (const reading of systemReadings(sample)) {
    const meter = host.querySelector(`[data-meter="${reading.key}"]`);
    const fill = meter.querySelector('.ring-fill');
    fill.setAttribute('stroke-dasharray', `${reading.used} 100`);
    fill.style.stroke = reading.color;
    meter.querySelector('.system-pct').textContent = reading.text;
    meter.title = reading.tip;
    meter.setAttribute('aria-label', reading.tip);
  }
  host.hidden = false;
}

export function systemMeters() {
  const host = h('span', { class: 'system-meters', hidden: true }, SYSTEM_METERS.map(systemMeter));
  if (systemSample) paintMeters(host, systemSample);
  return host;
}

export function watchSystemUsage(onFirst) {
  return window.__TAURI__.event.listen(SYSTEM_EVENT, (event) => {
    const first = !systemSample;
    systemSample = event.payload;
    for (const host of document.querySelectorAll('.system-meters')) paintMeters(host, systemSample);
    if (first && onFirst) onFirst();
  });
}
