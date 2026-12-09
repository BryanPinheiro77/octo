import { AppState } from 'react-native';

import type { Heard } from '../src/core/link';
import type { CatalogEntry, ConnectionView, ConnectorStatus, BridgeMsg, PhoneMsg } from '../src/core/protocol';
import {
  CONNECT_WAIT_MS,
  CONNECTORS_POLL_MS,
  CONNECTORS_WAIT_MS,
  ConnectorsFeed,
  connectorMark,
  connectorState,
  connectorsCapable,
  enabledMessage,
  entryLine,
  hostOf,
  markColor,
  needsLogin,
  openableLink,
  readConnectors,
  statusText,
  TEST_WAIT_MS,
  testText,
  workingCount,
} from '../src/core/connectors';

declare const __dirname: string;

function connection(extra: Partial<ConnectionView> = {}): ConnectionView {
  return { id: 'github', name: 'GitHub', url: 'https://api.githubcopilot.com/mcp/', transport: 'streamable_http', auth: 'oauth', status: 'connected', scopes: [], expiresAt: null, createdAt: 1, updatedAt: 2, ...extra };
}

function entry(extra: Partial<CatalogEntry> = {}): CatalogEntry {
  return { id: 'github', name: 'GitHub', category: 'developer', url: 'https://api.githubcopilot.com/mcp/', transport: 'streamable_http', auth: 'oauth', docs: 'https://docs.github.com', ...extra };
}

function listed(connections: ConnectionView[]): BridgeMsg {
  return { type: 'connectors', catalog: [entry()], connections };
}

function fake(version: string | null) {
  const sent: PhoneMsg[] = [];
  let heard: Heard | null = null;
  const source = {
    version,
    send: (item: PhoneMsg) => {
      sent.push(item);
    },
    listen: (listener: Heard) => {
      heard = listener;
      return () => {
        heard = null;
      };
    },
  };
  return { sent, source, hear: (item: BridgeMsg) => heard && heard(item, null), listening: () => heard !== null };
}

const SECRET = /api_?key|secret|password|\.header|\.scopes|\.expiresAt|accessToken|refreshToken/i;

describe('the version gate of the connectors', () => {
  it('opens from 0.2.63 and hides the entry for an older or unknown desktop', () => {
    expect(connectorsCapable('0.2.63')).toBe(true);
    expect(connectorsCapable('0.3.0')).toBe(true);
    expect(connectorsCapable('0.2.62')).toBe(false);
    expect(connectorsCapable(null)).toBe(false);
  });

  it('sends nothing below 0.2.63', () => {
    const { source, sent } = fake('0.2.62');
    const feed = new ConnectorsFeed(source);
    feed.prefetch();
    feed.open();
    feed.toggle('github', false);
    feed.test('github');
    feed.disconnect('github');
    feed.connect('github');
    expect(sent).toEqual([]);
    expect(feed.store.get().open).toBe(false);
    feed.dispose();
  });
});

describe('the status of the connectors', () => {
  it('maps the status of the core to working, needs login and off', () => {
    const statuses: [ConnectorStatus, string, string][] = [
      ['connected', 'working', 'Connected'],
      ['needs_login', 'needsLogin', 'Needs login'],
      ['disabled', 'off', 'Off'],
    ];
    for (const [status, state, text] of statuses) {
      expect(connectorState(connection({ status }))).toBe(state);
      expect(statusText(connection({ status }))).toBe(text);
    }
  });

  it('counts only the connectors that are connected and on', () => {
    const all = [connection(), connection({ id: 'linear', status: 'needs_login' }), connection({ id: 'notion', status: 'disabled' }), connection({ id: 'sentry' })];
    expect(workingCount(all)).toBe(2);
    expect(workingCount(null)).toBe(0);
    expect(needsLogin(all).map(item => item.id)).toEqual(['linear']);
  });

  it('writes the line of the entry from the connections', () => {
    expect(entryLine(null)).toBe('Apps your bots can use');
    expect(entryLine([])).toBe('No apps connected');
    expect(entryLine([connection()])).toBe('1 working');
    expect(entryLine([connection(), connection({ id: 'linear', status: 'needs_login' })])).toBe('1 working · 1 needs login');
  });

  it('shows the host of the url and the text of a test', () => {
    expect(hostOf('https://api.githubcopilot.com/mcp/')).toBe('api.githubcopilot.com');
    expect(hostOf('http://localhost:8080/x?y=1')).toBe('localhost:8080');
    expect(testText({ state: 'testing' })).toBe('Testing…');
    expect(testText({ state: 'done', tools: 12 })).toBe('12 tools');
    expect(testText({ state: 'done', tools: 1 })).toBe('1 tool');
    expect(testText({ state: 'failed', text: 'timed out' })).toBe('timed out');
  });
});

describe('the icons of the connectors', () => {
  it('finds the real icon of a catalog app', () => {
    const mark = connectorMark('github', 'GitHub');
    expect(mark.kind).toBe('brand');
    if (mark.kind === 'brand') {
      expect(mark.xml).toContain('<svg');
      expect(mark.xml).toContain('currentColor');
      expect(mark.color).toBe('#181717');
    }
  });

  it('falls back to the plug for a custom url and to the first letter for an unknown app', () => {
    const custom = connectorMark('custom-abc123', 'My server');
    expect(custom.kind).toBe('plug');
    if (custom.kind === 'plug') expect(custom.xml).toContain('<svg');
    expect(connectorMark('unknown-app', 'zeta')).toEqual({ kind: 'letter', text: 'Z' });
  });

  it('draws a dark brand in the text color on dark and a light brand in the text color on light', () => {
    const dark = connectorMark('github', 'GitHub');
    expect(markColor(dark, false, '#fff', '#999')).toBe('#fff');
    expect(markColor(dark, true, '#000', '#555')).toBe('#181717');
    const bright = { kind: 'brand', xml: '<svg/>', color: '#FFFFFF', tone: 'light' } as const;
    expect(markColor(bright, true, '#000', '#555')).toBe('#000');
    expect(markColor(bright, false, '#fff', '#999')).toBe('#FFFFFF');
    const mid = connectorMark('linear', 'Linear');
    expect(markColor(mid, false, '#fff', '#999')).toBe('#5E6AD2');
    expect(markColor({ kind: 'letter', text: 'Z' }, false, '#fff', '#999')).toBe('#999');
    expect(markColor({ kind: 'brand', xml: '<svg/>', color: null, tone: 'mid' }, false, '#fff', '#999')).toBe('#999');
  });
});

describe('the replies of the connectors', () => {
  it('reads only a well formed list', () => {
    expect(readConnectors(listed([connection()]))).toEqual({ catalog: [entry()], connections: [connection()] });
    expect(readConnectors({ type: 'connectors', catalog: [] } as unknown as BridgeMsg)).toBeNull();
    expect(readConnectors({ type: 'notice', text: 'x', tone: 'info' })).toBeNull();
  });

  it('opens only secure web links', () => {
    expect(openableLink('https://a.example.com/x')).toBe(true);
    expect(openableLink('HTTPS://a.example.com/x')).toBe(true);
    expect(openableLink('http://a.example.com/x')).toBe(false);
    expect(openableLink('javascript:alert(1)')).toBe(false);
    expect(openableLink('intent://x#Intent;end')).toBe(false);
  });
});

describe('the feed of the connectors', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  it('asks for the list once to fill the entry and again when opened', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.prefetch();
    expect(sent).toEqual([{ type: 'connectors' }]);
    hear(listed([connection()]));
    expect(feed.store.get()).toMatchObject({ status: 'ready', open: false });
    expect(workingCount(feed.store.get().connections)).toBe(1);
    sent.length = 0;
    feed.open();
    expect(sent).toEqual([{ type: 'connectors' }]);
    expect(feed.store.get()).toMatchObject({ open: true, status: 'ready' });
    feed.dispose();
  });

  it('shows the loading state, fails after the wait and recovers on retry', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    expect(feed.store.get().status).toBe('loading');
    jest.advanceTimersByTime(CONNECTORS_WAIT_MS);
    expect(feed.store.get().status).toBe('error');
    sent.length = 0;
    feed.retry();
    expect(sent).toEqual([{ type: 'connectors' }]);
    hear(listed([]));
    expect(feed.store.get()).toMatchObject({ status: 'ready', connections: [] });
    feed.dispose();
  });

  it('fails at once when the computer answers with an error while loading', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    hear({ type: 'notice', text: 'boom', tone: 'error' });
    expect(feed.store.get().status).toBe('error');
    feed.dispose();
  });

  it('sends the switch of one connector with its id and the new state', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    hear(listed([connection()]));
    sent.length = 0;
    feed.toggle('github', false);
    feed.toggle('github', true);
    expect(sent).toEqual([enabledMessage('github', false), enabledMessage('github', true)]);
    expect(sent[0]).toEqual({ type: 'setConnectorEnabled', id: 'github', enabled: false });
    hear(listed([connection({ status: 'disabled' })]));
    expect(workingCount(feed.store.get().connections)).toBe(0);
    feed.dispose();
  });

  it('sends the disconnect with the id', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.disconnect('github');
    expect(sent).toEqual([{ type: 'disconnectConnector', id: 'github' }]);
    feed.dispose();
  });

  it('tests a connector once at a time and shows the number of tools', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    hear(listed([connection()]));
    sent.length = 0;
    feed.test('github');
    feed.test('github');
    expect(sent).toEqual([{ type: 'testConnector', id: 'github' }]);
    expect(feed.store.get().tests.github).toEqual({ state: 'testing' });
    hear({ type: 'connectorTest', id: 'github', tools: 12 });
    expect(feed.store.get().tests.github).toEqual({ state: 'done', tools: 12 });
    jest.advanceTimersByTime(TEST_WAIT_MS);
    expect(feed.store.get().tests.github).toEqual({ state: 'done', tools: 12 });
    feed.dispose();
  });

  it('shows the error of the computer when a test fails and when it never answers', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    hear(listed([connection(), connection({ id: 'linear' })]));
    feed.test('github');
    hear({ type: 'notice', text: 'the server refused the login', tone: 'warn' });
    expect(feed.store.get().tests.github).toEqual({ state: 'failed', text: 'the server refused the login' });
    feed.test('linear');
    jest.advanceTimersByTime(TEST_WAIT_MS);
    expect(feed.store.get().tests.linear).toMatchObject({ state: 'failed' });
    feed.dispose();
  });

  it('ignores a test reply nobody asked for and drops the tests of disconnected apps', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    hear(listed([connection()]));
    hear({ type: 'connectorTest', id: 'github', tools: 5 });
    hear({ type: 'connectorTest', id: 'other', tools: 5 });
    expect(feed.store.get().tests).toEqual({});
    feed.test('github');
    hear(listed([]));
    expect(feed.store.get().tests).toEqual({});
    feed.dispose();
  });

  it('asks for the login link and opens only the one that answers the request', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    hear(listed([connection({ status: 'needs_login' })]));
    hear({ type: 'connectorLogin', id: 'github', url: 'https://a.example.com/x' });
    expect(feed.store.get().login).toBeNull();
    sent.length = 0;
    feed.connect('github');
    expect(sent).toEqual([{ type: 'connectConnector', id: 'github' }]);
    expect(feed.store.get().connecting).toBe('github');
    hear({ type: 'connectorLogin', id: 'linear', url: 'https://a.example.com/y' });
    expect(feed.store.get().login).toBeNull();
    hear({ type: 'connectorLogin', id: 'github', url: 'javascript:alert(1)' });
    expect(feed.store.get().login).toBeNull();
    hear({ type: 'connectorLogin', id: 'github', url: 'https://a.example.com/x' });
    expect(feed.store.get()).toMatchObject({ connecting: null, login: { id: 'github', url: 'https://a.example.com/x' } });
    feed.close();
    expect(feed.store.get().login).toBeNull();
    feed.dispose();
  });

  it('stops waiting for a login link after a while', () => {
    const { source } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.connect('github');
    jest.advanceTimersByTime(CONNECT_WAIT_MS);
    expect(feed.store.get().connecting).toBeNull();
    feed.dispose();
  });

  it('polls while open and stops when closed', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    sent.length = 0;
    jest.advanceTimersByTime(CONNECTORS_POLL_MS * 2);
    expect(sent).toEqual([{ type: 'connectors' }, { type: 'connectors' }]);
    feed.close();
    sent.length = 0;
    jest.advanceTimersByTime(CONNECTORS_POLL_MS * 3);
    expect(sent).toEqual([]);
    feed.dispose();
  });

  it('stops polling while the app is in the background and asks again when it returns', () => {
    let changeApp: (state: string) => void = () => {};
    const removed = jest.fn();
    jest.spyOn(AppState, 'addEventListener').mockImplementation(((_: string, handler: (state: string) => void) => {
      changeApp = handler;
      return { remove: removed };
    }) as never);
    const { source, sent } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.open();
    changeApp('background');
    sent.length = 0;
    jest.advanceTimersByTime(CONNECTORS_POLL_MS * 3);
    expect(sent).toEqual([]);
    changeApp('active');
    expect(sent).toEqual([{ type: 'connectors' }]);
    sent.length = 0;
    jest.advanceTimersByTime(CONNECTORS_POLL_MS);
    expect(sent).toEqual([{ type: 'connectors' }]);
    feed.close();
    changeApp('background');
    changeApp('active');
    sent.length = 0;
    jest.advanceTimersByTime(CONNECTORS_POLL_MS * 3);
    expect(sent).toEqual([]);
    feed.dispose();
    expect(removed).toHaveBeenCalled();
    jest.restoreAllMocks();
  });

  it('stops listening when disposed so later replies change nothing', () => {
    const { source, hear, listening } = fake('0.2.63');
    const feed = new ConnectorsFeed(source);
    feed.dispose();
    expect(listening()).toBe(false);
    hear(listed([connection()]));
    expect(feed.store.get().connections).toBeNull();
  });
});

describe('the connectors on the phone', () => {
  const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
  const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');
  const read = (...segments: string[]) => readFileSync(join(__dirname, '..', 'src', ...segments), 'utf8');

  it('has its entry on the overview gated by the version and its screen reached from the device', () => {
    const device = read('screens', 'device', 'DeviceScreen.tsx');
    expect(device).toContain('connectorsCapable(link.version)');
    expect(device).toContain('<ConnectorsEntry feed={connectors}');
    expect(device).toContain('<Connectors feed={connectors}');
  });

  it('never reads a secret field of a connection in the screen', () => {
    expect(read('screens', 'device', 'Connectors.tsx')).not.toMatch(SECRET);
    expect(read('core', 'connectors.ts')).not.toMatch(SECRET);
    const shown = [statusText(connection()), hostOf(connection().url), connection().name].join(' ');
    expect(shown).not.toMatch(SECRET);
  });
});
