import { $ } from './dom.js';
import { applyStatic, t } from './i18n.js';
import { applyTheme } from './theme.js';
import { invoke } from './transport.js';

const STATES = {
  loading: { tone: 'loading', text: () => t('Loading…') },
  ready: { tone: 'ready', text: () => t('Ready') },
  listening: { tone: 'listening', text: () => t('Listening…') },
  transcribing: { tone: 'transcribing', text: () => t('Transcribing…') },
  stopped: { tone: 'stopped', text: () => t('Off') },
};

let state = 'ready';

function paint() {
  const info = STATES[state] || STATES.ready;
  const pill = $('pill');
  pill.dataset.state = info.tone;
  $('pill-dot').dataset.state = info.tone;
  $('pill-text').textContent = info.text();
}

function onMessage(message) {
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

function start() {
  applyTheme();
  applyStatic();
  paint();
  $('pill').addEventListener('dblclick', toggle);
  window.__TAURI__.event.listen('transcribe', (event) => onMessage(event.payload || {}));
}

start();
