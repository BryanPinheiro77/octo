import { elementAt, h, storage } from './dom.js';
import { t } from './i18n.js';
import { palette } from './palette.js';
import { lineTop } from './search.js';
import { LINK_RECORD_OSC, decodeFrame, findLinks, keyRoute, parseLinkRecord, pastedImage, pathsAsInput, terminalTheme } from './termwire.js';

const DEFAULT = -1;
const TRUECOLOR = 256;
const BOLD = 1;
const DIM = 2;
const ITALIC = 4;
const UNDERLINE = 8;
const INVERSE = 16;
const INK = 'var(--term-bg)';
const TEXT = 'var(--term-fg)';
const FONT = '"JetBrains Mono", ui-monospace, monospace';
const FONT_SIZE = 13;
const ZOOM_KEY = 'octo.terminalFontSize';
const ZOOM_MIN = 9;
const ZOOM_MAX = 24;
const ZOOM_STEP = 1;
const LINE_HEIGHT = 1.05;
const SCROLLBACK = 5000;
const MIN_ROWS = 8;
const MIN_COLS = 20;
const FALLBACK_SIZE = { rows: 24, cols: 80 };
const RESIZE_MS = 60;
const REOPEN_MS = 2000;
const CONNECT_RETRY_MS = 3000;
const MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
const encoder = new TextEncoder();

function zoomChoice() {
  const stored = Number(storage.get(ZOOM_KEY));
  return Number.isInteger(stored) && stored >= ZOOM_MIN && stored <= ZOOM_MAX ? stored : FONT_SIZE;
}

function color(value) {
  if (value >= TRUECOLOR) {
    const rgb = value - TRUECOLOR;
    return `rgb(${(rgb >> 16) & 255},${(rgb >> 8) & 255},${rgb & 255})`;
  }
  return palette(value);
}

export function run([text, fg, bg, flags]) {
  if (fg === DEFAULT && bg === DEFAULT && !flags) return document.createTextNode(text);
  const node = document.createElement('span');
  node.textContent = text;
  let front = fg === DEFAULT ? null : color(fg);
  let back = bg === DEFAULT ? null : color(bg);
  if (flags & INVERSE) [front, back] = [back || INK, front || TEXT];
  if (front) node.style.color = front;
  if (back) node.style.backgroundColor = back;
  if (flags & BOLD) node.style.fontWeight = '700';
  if (flags & DIM) node.style.opacity = '0.55';
  if (flags & ITALIC) node.style.fontStyle = 'italic';
  if (flags & UNDERLINE) node.style.textDecoration = 'underline';
  return node;
}

export class Terminal {
  constructor(host, handlers, options = {}) {
    this.host = host;
    this.handlers = handlers;
    this.session = null;
    this.screen = h('div', { class: 'term-screen' });
    this.live = h('button', { class: 'term-live', type: 'button', hidden: true, onclick: () => this.xterm.scrollToBottom() }, t('Back to live ↓'));
    this.status = h('div', { class: 'term-status' }, t('Connecting…'));
    host.replaceChildren(this.screen, this.status, this.live);
    host.dataset.status = 'closed';
    this.agent = null;
    this.size = null;
    this.ended = true;
    this.received = false;
    this.retry = false;
    this.openedAt = 0;
    this.line = null;
    this.generation = 0;
    this.records = [];
    this.resizeTimer = 0;
    this.watchdog = 0;
    this.zoomable = Boolean(options.zoomable);
    const fontSize = this.zoomable ? zoomChoice() : options.fontSize || FONT_SIZE;
    this.xterm = new window.Terminal({
      fontFamily: FONT,
      fontSize,
      lineHeight: LINE_HEIGHT,
      cursorBlink: true,
      scrollback: SCROLLBACK,
      allowProposedApi: true,
      macOptionIsMeta: true,
      linkHandler: { activate: (event, uri) => this.follow(event, uri) },
    });
    this.fit = new window.FitAddon.FitAddon();
    this.xterm.loadAddon(this.fit);
    this.xterm.loadAddon(new window.Unicode11Addon.Unicode11Addon());
    this.xterm.unicode.activeVersion = '11';
    this.xterm.loadAddon(new window.WebLinksAddon.WebLinksAddon((event, uri) => this.follow(event, uri)));
    this.ready = document.fonts
      .load(`${fontSize}px ${FONT}`)
      .catch(() => [])
      .then(() => this.mount());
  }

  mount() {
    this.xterm.open(this.screen);
    this.host.dataset.renderer = 'dom';
    try {
      const webgl = new window.WebglAddon.WebglAddon();
      webgl.onContextLoss(() => {
        webgl.dispose();
        this.host.dataset.renderer = 'dom';
        this.xterm.refresh(0, this.xterm.rows - 1);
      });
      this.xterm.loadAddon(webgl);
      this.host.dataset.renderer = 'webgl';
    } catch {
      this.host.dataset.renderer = 'dom';
    }
    this.xterm.parser.registerOscHandler(LINK_RECORD_OSC, (payload) => {
      const record = parseLinkRecord(payload);
      if (record) this.records.push(record);
      return true;
    });
    this.xterm.registerLinkProvider({ provideLinks: (y, callback) => callback(this.titledLinks(y)) });
    this.xterm.attachCustomKeyEventHandler((event) => this.onKey(event));
    this.xterm.onData((data) => this.send(encoder.encode(data)));
    this.xterm.onBinary((data) => this.send(Uint8Array.from(data, (char) => char.charCodeAt(0) & 255)));
    this.xterm.onScroll(() => this.showLive());
    this.xterm.onWriteParsed(() => this.showLive());
    this.xterm.textarea.addEventListener('focus', () => this.host.classList.add('focused'));
    this.xterm.textarea.addEventListener('blur', () => this.host.classList.remove('focused'));
    this.screen.addEventListener('paste', (event) => this.onPaste(event), true);
    if (this.handlers.wheel) this.screen.addEventListener('wheel', (event) => this.onWheel(event), { capture: true, passive: false });
    this.handlers.drops((drop) => this.onDrop(drop));
    new ResizeObserver(() => {
      clearTimeout(this.resizeTimer);
      this.resizeTimer = setTimeout(() => this.refit(), RESIZE_MS);
    }).observe(this.host);
    new MutationObserver(() => this.retheme()).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) this.redraw();
    });
    this.retheme();
  }

  retheme() {
    const style = getComputedStyle(document.documentElement);
    this.xterm.options.theme = terminalTheme((name) => style.getPropertyValue(name).trim());
  }

  onKey(event) {
    if (event.type !== 'keydown') return true;
    if (this.handlers.shortcut(event)) {
      event.preventDefault();
      return false;
    }
    const route = keyRoute(event, this.xterm.hasSelection(), MAC);
    if (route === 'copy') {
      this.handlers.copy(this.xterm.getSelection());
      this.xterm.clearSelection();
      event.preventDefault();
      return false;
    }
    if (this.zoomable && route.startsWith('zoom-')) {
      this.zoom(route);
      event.preventDefault();
      return false;
    }
    return route !== 'paste';
  }

  zoom(route) {
    const current = this.xterm.options.fontSize;
    const next = route === 'zoom-reset' ? FONT_SIZE : Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, current + (route === 'zoom-in' ? ZOOM_STEP : -ZOOM_STEP)));
    if (next === current) return;
    this.xterm.options.fontSize = next;
    storage.set(ZOOM_KEY, String(next));
    this.refit();
  }

  takesInput() {
    return this.session !== null && !this.ended;
  }

  typePaths(paths) {
    const text = pathsAsInput(paths);
    if (!text || !this.takesInput()) return;
    this.xterm.paste(text);
    this.xterm.focus();
  }

  onDrop(drop) {
    const over = drop.type !== 'leave' && this.host.dataset.status === 'live' && this.host.contains(elementAt(drop.position));
    this.host.classList.toggle('dropping', over && drop.type !== 'drop');
    if (over && drop.type === 'drop') this.typePaths(drop.paths);
  }

  onWheel(event) {
    event.preventDefault();
    event.stopPropagation();
    if (this.session !== null) this.handlers.wheel(this.session, event.deltaY);
  }

  onPaste(event) {
    const image = pastedImage(event.clipboardData);
    const text = image || !this.handlers.paste ? '' : event.clipboardData.getData('text/plain');
    if (!image && !text) return;
    event.preventDefault();
    event.stopPropagation();
    if (!image) {
      if (this.takesInput()) this.handlers.paste(this.session, text);
      return;
    }
    const generation = this.generation;
    image
      .arrayBuffer()
      .then((buffer) => this.handlers.image(new Uint8Array(buffer)))
      .then((path) => {
        if (path && generation === this.generation) this.typePaths([path]);
      });
  }

  follow(event, url) {
    if (event.ctrlKey || event.metaKey) this.handlers.link(url);
  }

  titledLinks(y) {
    const line = this.records.length ? this.xterm.buffer.active.getLine(y - 1) : null;
    if (!line) return undefined;
    const links = findLinks(line.translateToString(true), this.records).map(({ start, end, url }) => ({
      range: { start: { x: start + 1, y }, end: { x: end, y } },
      text: url,
      activate: (event) => this.follow(event, url),
    }));
    return links.length ? links : undefined;
  }

  showLive() {
    const buffer = this.xterm.buffer.active;
    this.live.hidden = buffer.viewportY >= buffer.baseY;
  }

  measure() {
    const dims = this.fit.proposeDimensions();
    if (!dims || !Number.isFinite(dims.rows) || !Number.isFinite(dims.cols)) return FALLBACK_SIZE;
    return { rows: Math.max(MIN_ROWS, dims.rows), cols: Math.max(MIN_COLS, dims.cols) };
  }

  async open(agent, retry = true, line = null) {
    await this.ready;
    clearTimeout(this.watchdog);
    this.generation += 1;
    const generation = this.generation;
    const previous = this.session;
    this.agent = agent;
    this.session = null;
    if (previous !== null) this.handlers.close(previous);
    this.ended = false;
    this.received = false;
    this.retry = retry;
    this.openedAt = Date.now();
    this.line = line;
    this.records = [];
    this.host.dataset.status = 'connecting';
    this.live.hidden = true;
    this.xterm.reset();
    this.size = this.measure();
    this.xterm.resize(this.size.cols, this.size.rows);
    const session = await this.handlers.open(agent, this.size, (payload) => {
      if (generation === this.generation) this.receive(payload);
    });
    if (generation !== this.generation) {
      this.handlers.close(session);
      return;
    }
    this.session = session;
    if (retry) this.watchdog = setTimeout(() => this.unstick(generation), CONNECT_RETRY_MS);
  }

  unstick(generation) {
    if (generation !== this.generation || this.received) return;
    this.open(this.agent, false, this.line).catch(() => {});
  }

  receive(payload) {
    const frame = decodeFrame(payload);
    if (!frame) return;
    if (frame.kind === 'output') {
      this.received = true;
      this.xterm.write(frame.data, () => this.shown());
    } else if (frame.kind === 'snapshot') {
      this.received = true;
      this.records = [];
      this.xterm.reset();
      if (frame.rows !== this.xterm.rows || frame.cols !== this.xterm.cols) this.xterm.resize(frame.cols, frame.rows);
      this.xterm.write(frame.data, () => {
        this.shown();
        this.reveal();
      });
    } else {
      this.ended = true;
      if (this.received) return;
      this.host.dataset.status = 'ended';
      if (this.retry) {
        clearTimeout(this.watchdog);
        this.unstick(this.generation);
      }
    }
  }

  scrollToLine(line) {
    this.xterm.scrollToLine(lineTop(line, this.xterm.rows));
  }

  reveal() {
    if (this.line === null) return;
    const line = this.line;
    this.line = null;
    this.scrollToLine(line);
  }

  shown() {
    if (this.host.dataset.status !== 'connecting') return;
    this.host.dataset.status = 'live';
    requestAnimationFrame(() => this.redraw());
  }

  redraw() {
    if (this.agent !== null) this.xterm.refresh(0, this.xterm.rows - 1);
  }

  stale(agent) {
    return this.agent === agent && this.ended && Date.now() - this.openedAt > REOPEN_MS;
  }

  send(bytes) {
    if (this.session !== null && !this.ended) this.handlers.input(this.session, bytes);
  }

  refit() {
    if (this.agent === null || !this.screen.clientWidth) return;
    const next = this.measure();
    if (this.size && next.rows === this.size.rows && next.cols === this.size.cols) return;
    this.size = next;
    this.xterm.resize(next.cols, next.rows);
    if (this.session !== null && !this.ended) this.handlers.resize(this.session, next);
  }

  focus() {
    this.ready.then(() => this.xterm.focus());
  }

  close() {
    clearTimeout(this.watchdog);
    this.generation += 1;
    if (this.session !== null) this.handlers.close(this.session);
    this.session = null;
    this.agent = null;
    this.ended = true;
    this.live.hidden = true;
    this.host.dataset.status = 'closed';
  }
}
