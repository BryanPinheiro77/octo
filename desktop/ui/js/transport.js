import { t } from './i18n.js';

const core = () => window.__TAURI__.core;

export function channel(onMessage) {
  const created = new (core().Channel)();
  created.onmessage = onMessage;
  return created;
}

export async function connect(onMessage, device = null) {
  rejectCalls(t('The connection changed. Review notes were kept; check the agent before retrying.'));
  await core().invoke('attach', { channel: channel(onMessage), device });
}

export function send(message) {
  return core()
    .invoke('send', { message })
    .catch((err) => {
      window.dispatchEvent(new CustomEvent('orkai:error', { detail: String(err) }));
    });
}

export function invoke(command, args) {
  return core().invoke(command, args);
}

export function onFileDrop(handler) {
  return window.__TAURI__.webview.getCurrentWebview().onDragDropEvent((event) => handler(event.payload));
}

export function currentWindow() {
  return window.__TAURI__.window.getCurrentWindow();
}

let nextCall = 0;
const calls = new Map();
const CALL_TIMEOUT_MS = 120_000;

function finishCall(id, problem = null) {
  const pending = calls.get(id);
  if (!pending) return;
  calls.delete(id);
  clearTimeout(pending.timer);
  if (problem) pending.reject(problem);
  else pending.resolve(pending.replies);
}

function rejectCalls(problem) {
  for (const id of calls.keys()) finishCall(id, problem);
}

// One deadline per request, cleared on completion or link loss; no polling.
export function call(message) {
  const id = ++nextCall;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => finishCall(id, t('The review response timed out. Notes were kept; check the agent before retrying.')), CALL_TIMEOUT_MS);
    calls.set(id, { replies: [], resolve, reject, timer });
    try {
      Promise.resolve(core().invoke('send', { message: { type: 'call', id, message } }))
        .catch((err) => finishCall(id, err));
    } catch (err) {
      finishCall(id, err);
    }
  });
}

export function receiveCall(message) {
  if (message.type === 'link' && typeof message.phase === 'string' && message.phase !== 'live') {
    rejectCalls(t('The connection changed. Review notes were kept; check the agent before retrying.'));
    return false;
  }
  if (message.type !== 'reply' && message.type !== 'done') return false;
  const pending = calls.get(message.id);
  if (!pending) return false;
  if (message.type === 'reply') pending.replies.push(message.message);
  else finishCall(message.id);
  return true;
}
