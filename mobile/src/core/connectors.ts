import { AppState } from 'react-native';

import { atLeast } from './chat';
import type { DeviceLink } from './link';
import type { BridgeMsg, CatalogEntry, ConnectionView, PhoneMsg } from './protocol';
import { Store } from './store';

export type ConnectorsStatus = 'loading' | 'ready' | 'error';
export type ConnectorState = 'working' | 'needsLogin' | 'off';
export type TestResult = { state: 'testing' } | { state: 'done'; tools: number } | { state: 'failed'; text: string };
export type Login = { id: string; url: string };

export type ConnectorsState = {
  open: boolean;
  status: ConnectorsStatus;
  catalog: CatalogEntry[];
  connections: ConnectionView[] | null;
  tests: Record<string, TestResult>;
  connecting: string | null;
  login: Login | null;
};

export type ConnectorMark = { kind: 'brand'; xml: string; color: string | null; tone: string } | { kind: 'plug'; xml: string } | { kind: 'letter'; text: string };

type Icons = {
  connectorIcon(id: string): { markup: string; color: string | null; tone: string } | null;
};

type Glyphs = {
  ICON_PLUG: string;
};

type Source = Pick<DeviceLink, 'send' | 'listen' | 'version'>;

const CONNECTORS_SINCE = [0, 2, 63];
const CUSTOM_PREFIX = 'custom-';
const WEB_URL = /^https?:\/\//i;
const SCHEME = /^[a-z][a-z0-9+.-]*:\/\//i;
const HOST_END = /[/?#]/;
const DARK_TONE = 'dark';
const LIGHT_TONE = 'light';
const NO_ANSWER = 'Your computer did not answer';

export const CONNECTORS_WAIT_MS = 20000;
export const CONNECTORS_POLL_MS = 10000;
export const TEST_WAIT_MS = 30000;
export const CONNECT_WAIT_MS = 30000;

const { connectorIcon }: Icons = require('../../../desktop/ui/js/connectoricons.js');
const { ICON_PLUG }: Glyphs = require('../../../desktop/ui/js/icons.js');

export const PLUG_XML = ICON_PLUG;

const INITIAL: ConnectorsState = { open: false, status: 'loading', catalog: [], connections: null, tests: {}, connecting: null, login: null };

export function connectorsCapable(version: string | null): boolean {
  return atLeast(version, CONNECTORS_SINCE);
}

export function enabledMessage(id: string, enabled: boolean): PhoneMsg {
  return { type: 'setConnectorEnabled', id, enabled };
}

export function readConnectors(message: BridgeMsg): { catalog: CatalogEntry[]; connections: ConnectionView[] } | null {
  if (message.type !== 'connectors' || !Array.isArray(message.connections)) return null;
  return { catalog: Array.isArray(message.catalog) ? message.catalog : [], connections: message.connections };
}

export function connectorState(connection: ConnectionView): ConnectorState {
  if (connection.status === 'connected') return 'working';
  return connection.status === 'needs_login' ? 'needsLogin' : 'off';
}

export function workingCount(connections: ConnectionView[] | null): number {
  return (connections || []).filter(connection => connectorState(connection) === 'working').length;
}

export function needsLogin(connections: ConnectionView[] | null): ConnectionView[] {
  return (connections || []).filter(connection => connectorState(connection) === 'needsLogin');
}

export function statusText(connection: ConnectionView): string {
  return { working: 'Connected', needsLogin: 'Needs login', off: 'Off' }[connectorState(connection)];
}

export function entryLine(connections: ConnectionView[] | null): string {
  if (!connections) return 'Apps your bots can use';
  if (!connections.length) return 'No apps connected';
  const waiting = needsLogin(connections).length;
  const working = `${workingCount(connections)} working`;
  return waiting ? `${working} · ${waiting} needs login` : working;
}

export function hostOf(url: string): string {
  return url.replace(SCHEME, '').split(HOST_END)[0];
}

export function isCustom(id: string): boolean {
  return id.startsWith(CUSTOM_PREFIX);
}

export function connectorMark(id: string, name: string): ConnectorMark {
  if (isCustom(id)) return { kind: 'plug', xml: PLUG_XML };
  const icon = connectorIcon(id);
  if (!icon) return { kind: 'letter', text: name.charAt(0).toUpperCase() };
  return { kind: 'brand', xml: icon.markup, color: icon.color, tone: icon.tone };
}

export function markColor(mark: ConnectorMark, light: boolean, text: string, muted: string): string {
  if (mark.kind !== 'brand') return muted;
  if (!mark.color) return muted;
  return (mark.tone === DARK_TONE && !light) || (mark.tone === LIGHT_TONE && light) ? text : mark.color;
}

export function testText(result: TestResult): string {
  if (result.state === 'testing') return 'Testing…';
  if (result.state === 'failed') return result.text;
  return `${result.tools} ${result.tools === 1 ? 'tool' : 'tools'}`;
}

export function openableLink(url: string): boolean {
  return WEB_URL.test(url);
}

function isForeground(state: string | null | undefined): boolean {
  return state !== 'background' && state !== 'inactive';
}

export class ConnectorsFeed {
  readonly store = new Store<ConnectorsState>(INITIAL);
  private waiter: ReturnType<typeof setTimeout> | null = null;
  private connector: ReturnType<typeof setTimeout> | null = null;
  private poller: ReturnType<typeof setInterval> | null = null;
  private readonly checkers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly unlisten: () => void;
  private readonly appState: { remove(): void };
  private foreground = isForeground(AppState.currentState);

  constructor(private readonly link: Source) {
    this.unlisten = link.listen(message => this.hear(message));
    this.appState = AppState.addEventListener('change', state => this.follow(state));
  }

  capable(): boolean {
    return connectorsCapable(this.link.version);
  }

  prefetch(): void {
    if (this.capable()) this.link.send({ type: 'connectors' });
  }

  open(): void {
    if (!this.capable()) return;
    const { connections } = this.store.get();
    this.store.patch({ open: true, status: connections ? 'ready' : 'loading', login: null });
    this.request();
    this.startPolling();
    if (!connections) this.startWaiting();
  }

  close(): void {
    this.store.patch({ open: false, login: null, connecting: null });
    this.clearWaiter();
    this.clearConnector();
    this.stopPolling();
  }

  retry(): void {
    this.store.patch({ status: 'loading' });
    this.request();
    this.startWaiting();
  }

  toggle(id: string, enabled: boolean): void {
    if (this.capable()) this.link.send(enabledMessage(id, enabled));
  }

  test(id: string): void {
    if (!this.capable() || this.store.get().tests[id]?.state === 'testing') return;
    this.setTest(id, { state: 'testing' });
    this.link.send({ type: 'testConnector', id });
    this.clearChecker(id);
    this.checkers.set(
      id,
      setTimeout(() => {
        this.checkers.delete(id);
        if (this.store.get().tests[id]?.state === 'testing') this.setTest(id, { state: 'failed', text: NO_ANSWER });
      }, TEST_WAIT_MS),
    );
  }

  disconnect(id: string): void {
    if (this.capable()) this.link.send({ type: 'disconnectConnector', id });
  }

  connect(id: string): void {
    if (!this.capable()) return;
    this.store.patch({ connecting: id, login: null });
    this.link.send({ type: 'connectConnector', id });
    this.clearConnector();
    this.connector = setTimeout(() => this.store.patch({ connecting: null }), CONNECT_WAIT_MS);
  }

  dispose(): void {
    this.unlisten();
    this.appState.remove();
    this.clearWaiter();
    this.clearConnector();
    this.stopPolling();
    for (const id of [...this.checkers.keys()]) this.clearChecker(id);
  }

  private request(): void {
    if (this.store.get().open && this.capable()) this.link.send({ type: 'connectors' });
  }

  private setTest(id: string, result: TestResult): void {
    this.store.patch({ tests: { ...this.store.get().tests, [id]: result } });
  }

  private hear(message: BridgeMsg): void {
    if (message.type === 'notice' && (message.tone === 'error' || message.tone === 'warn')) {
      this.onProblem(message.text, message.tone);
      return;
    }
    const listed = readConnectors(message);
    if (listed) {
      this.clearWaiter();
      const known = new Set(listed.connections.map(connection => connection.id));
      const tests = Object.fromEntries(Object.entries(this.store.get().tests).filter(([id]) => known.has(id)));
      this.store.patch({ catalog: listed.catalog, connections: listed.connections, tests, status: 'ready' });
      return;
    }
    if (message.type === 'connectorTest') {
      if (this.store.get().tests[message.id]?.state !== 'testing') return;
      this.clearChecker(message.id);
      this.setTest(message.id, { state: 'done', tools: message.tools });
      return;
    }
    if (message.type === 'connectorLogin') {
      const state = this.store.get();
      if (state.connecting !== message.id || !openableLink(message.url)) return;
      this.clearConnector();
      this.store.patch({ connecting: null, login: { id: message.id, url: message.url } });
    }
  }

  private onProblem(text: string, tone: 'error' | 'warn'): void {
    const state = this.store.get();
    const testing = Object.keys(state.tests).find(id => state.tests[id].state === 'testing');
    if (testing) {
      this.clearChecker(testing);
      this.setTest(testing, { state: 'failed', text });
      return;
    }
    if (tone === 'error' && state.open && state.status === 'loading') this.fail();
  }

  private fail(): void {
    this.clearWaiter();
    const state = this.store.get();
    if (state.open && state.status === 'loading') this.store.patch({ status: 'error' });
  }

  private startWaiting(): void {
    this.clearWaiter();
    this.waiter = setTimeout(() => this.fail(), CONNECTORS_WAIT_MS);
  }

  private follow(state: string): void {
    this.foreground = isForeground(state);
    if (!this.foreground) {
      this.stopPolling();
      return;
    }
    if (!this.store.get().open) return;
    this.request();
    this.startPolling();
  }

  private startPolling(): void {
    if (!this.poller && this.foreground) this.poller = setInterval(() => this.request(), CONNECTORS_POLL_MS);
  }

  private stopPolling(): void {
    if (this.poller) clearInterval(this.poller);
    this.poller = null;
  }

  private clearWaiter(): void {
    if (this.waiter) clearTimeout(this.waiter);
    this.waiter = null;
  }

  private clearConnector(): void {
    if (this.connector) clearTimeout(this.connector);
    this.connector = null;
  }

  private clearChecker(id: string): void {
    const timer = this.checkers.get(id);
    if (timer) clearTimeout(timer);
    this.checkers.delete(id);
  }
}
