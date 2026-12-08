import { $ } from './dom.js';
import { applyStatic, t } from './i18n.js';
import { applyTheme } from './theme.js';
import { invoke } from './transport.js';
import { barHeights, pushLevel } from './transcribe.js';

const STATES = {
  loading: { tone: 'loading', wide: false, text: () => t('Loading…') },
  ready: { tone: 'ready', wide: false, text: () => t('Ready') },
  listening: { tone: 'listening', wide: true, text: () => t('Listening…') },
  transcribing: { tone: 'transcribing', wide: true, text: () => t('Transcribing…') },
  stopped: { tone: 'stopped', wide: false, text: () => t('Off') },
};
const START_AFTER_PX = 4;
const COMPACT = 28;
const MORPH_MS = 220;

let state = 'ready';
let levels = [];
let shrinking = null;
let sizing = Promise.resolve();

function setSide(side) {
  if (typeof side === 'string') document.documentElement.dataset.side = side;
}

function paintBars() {
  const heights = barHeights(levels);
  [...$('pill-bars').children].forEach((bar, index) => {
    bar.style.transform = `scaleY(${heights[index]})`;
  });
}

function naturalWidth(pill) {
  const width = pill.style.width;
  pill.style.width = 'max-content';
  const natural = Math.ceil(pill.scrollWidth) + 2;
  pill.style.width = width;
  return natural;
}

function fit(width) {
  sizing = sizing.then(() => invoke('transcribe_pill_fit', { width }).then(setSide).catch(() => {}));
  return sizing;
}

function morph(wide) {
  const pill = $('pill');
  clearTimeout(shrinking);
  if (wide) {
    const width = naturalWidth(pill);
    fit(width).then(() => requestAnimationFrame(() => {
      pill.style.width = `${width}px`;
    }));
    return;
  }
  pill.style.width = `${COMPACT}px`;
  shrinking = setTimeout(() => fit(COMPACT), MORPH_MS);
}

function paint() {
  const info = STATES[state] || STATES.ready;
  const pill = $('pill');
  const wasWide = pill.dataset.wide === 'true';
  const wasTone = pill.dataset.state;
  pill.dataset.state = info.tone;
  pill.dataset.wide = String(info.wide);
  pill.title = info.text();
  $('pill-text').textContent = info.text();
  if (info.tone !== 'listening') levels = [];
  paintBars();
  if (info.wide !== wasWide || (info.wide && info.tone !== wasTone)) morph(info.wide);
}

function onMessage(message) {
  if (typeof message.level === 'number') {
    if (state !== 'listening') return;
    levels = pushLevel(levels, message.level);
    paintBars();
    return;
  }
  if (message.error) {
    state = 'ready';
  } else if (typeof message.status === 'string') {
    state = message.status;
  } else if (message.text !== undefined) {
    state = 'ready';
  }
  paint();
}

function toggle() {
  const action = state === 'listening' ? 'stop' : 'start';
  invoke('transcribe_command', { action }).catch(() => {});
}

function initDrag(pill) {
  let press;
  pill.addEventListener('pointerdown', (event) => {
    if (press || event.button !== 0) return;
    pill.setPointerCapture(event.pointerId);
    press = { id: event.pointerId, x: event.clientX, y: event.clientY };
  });
  pill.addEventListener('pointermove', (event) => {
    if (!press || event.pointerId !== press.id || press.started) return;
    if (Math.hypot(event.clientX - press.x, event.clientY - press.y) < START_AFTER_PX) return;
    pill.setAttribute('data-dragging', '');
    press.started = invoke('transcribe_pill_drag', { action: 'start' }).catch(() => {});
  });
  const finish = (event) => {
    if (!press || event.pointerId !== press.id) return;
    const { started } = press;
    press = null;
    if (!started) return;
    pill.removeAttribute('data-dragging');
    const action = event.type === 'pointerup' ? 'drop' : 'cancel';
    started.then(() => invoke('transcribe_pill_drag', { action })).catch(() => {});
  };
  pill.addEventListener('pointerup', finish);
  pill.addEventListener('pointercancel', finish);
  pill.addEventListener('lostpointercapture', finish);
}

function start() {
  applyTheme();
  applyStatic();
  const pill = $('pill');
  pill.style.width = `${COMPACT}px`;
  pill.dataset.wide = 'false';
  paint();
  fit(COMPACT);
  pill.addEventListener('dblclick', toggle);
  document.addEventListener('contextmenu', (event) => event.preventDefault());
  initDrag(pill);
  window.__TAURI__.event.listen('transcribe', (event) => onMessage(event.payload || {}));
  window.__TAURI__.event.listen('dictate-side', (event) => setSide(event.payload));
}

start();
