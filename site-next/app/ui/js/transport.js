const core = () => window.__TAURI__.core;

export function channel(onMessage) {
  const created = new (core().Channel)();
  created.onmessage = onMessage;
  return created;
}

export async function connect(onMessage, device = null) {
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

// Correlate replies through the existing PhoneMsg::Call envelope, without polling.
export function call(message) {
  const id = ++nextCall;
  return new Promise((resolve, reject) => {
    calls.set(id, { replies: [], resolve, reject });
    core().invoke('send', { message: { type: 'call', id, message } }).catch((err) => {
      calls.delete(id);
      reject(err);
    });
  });
}

export function receiveCall(message) {
  if (message.type !== 'reply' && message.type !== 'done') return false;
  const pending = calls.get(message.id);
  if (!pending) return false;
  if (message.type === 'reply') pending.replies.push(message.message);
  else {
    calls.delete(message.id);
    pending.resolve(pending.replies);
  }
  return true;
}
