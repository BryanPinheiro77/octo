import type { Heard } from '../src/core/link';
import type { BridgeMsg, PhoneMsg, SpendAgent, SpendCut, SpendModel, SpendMsg, SpendReport, SpendUse } from '../src/core/protocol';
import {
  activeDays,
  agentNote,
  bars,
  countOf,
  dayLabel,
  dayModelsLine,
  deletedAgents,
  entryText,
  isEmpty,
  modelName,
  money,
  peak,
  perDay,
  PERIODS,
  readSpend,
  seeAll,
  shown,
  SPEND_WAIT_MS,
  SpendFeed,
  spendCapable,
  spendMessage,
  tokenText,
  tokenTotal,
  unpricedLine,
} from '../src/core/spend';

declare const __dirname: string;

const MICRO = 1_000_000;

function use(cost: number, extra: Partial<SpendUse> = {}): SpendUse {
  return { tokens: { input: 100, output: 50, cacheRead: 10, cacheWrite: 5 }, cost: cost * MICRO, unpriced: false, runs: 1, ...extra };
}

function days(costs: number[]): SpendReport['days'] {
  return costs.map((cost, index) => ({ day: `2026-11-${String(index + 1).padStart(2, '0')}`, ...use(cost) }));
}

function report(length: number, extra: Partial<SpendReport> = {}): SpendReport {
  const costs = Array.from({ length }, (_, index) => (index % 3) + 1);
  return {
    from: '2026-11-01',
    to: '2026-11-30',
    totals: { ...use(185.9), runs: 37, lines: 12, skipped: 0, unpricedModels: [] },
    days: days(costs),
    models: { rows: [], others: null },
    agents: { rows: [], others: null },
    ...extra,
  };
}

function reply(value: SpendReport): SpendMsg {
  return { type: 'spend', ...value };
}

function fake(version: string | null) {
  const sent: PhoneMsg[] = [];
  let heard: Heard | null = null;
  const source = {
    version,
    send: (message: PhoneMsg) => {
      sent.push(message);
    },
    listen: (listener: Heard) => {
      heard = listener;
      return () => {
        heard = null;
      };
    },
  };
  return { sent, source, hear: (message: BridgeMsg) => heard && heard(message, null), listening: () => heard !== null };
}

describe('the money of the spend', () => {
  it('shows micro-dollars with two decimals and more under one cent', () => {
    expect(money(185_900_000)).toBe('$185.90');
    expect(money(0)).toBe('$0.00');
    expect(money(1_234_567_000)).toBe('$1,234.57');
    expect(money(4_300)).toBe('$0.0043');
    expect(money(10_000)).toBe('$0.01');
    expect(money(20)).toBe('<$0.0001');
  });

  it('prints the shared table of cases the CLI and the desktop print too', () => {
    const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
    const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');
    const vectors: [number, string][] = JSON.parse(readFileSync(join(__dirname, '..', '..', 'tests', 'money-vectors.json'), 'utf8'));
    expect(vectors.length).toBeGreaterThan(10);
    vectors.forEach(([micro, shown]) => expect(money(micro)).toBe(shown));
  });

  it('rounds the entry of the overview to whole dollars', () => {
    expect(entryText(185_900_000)).toBe('Spend · $186 ›');
    expect(entryText(12_345_000_000)).toBe('Spend · $12,345 ›');
    expect(entryText(450_000)).toBe('Spend · $0.45 ›');
    expect(entryText(null)).toBe('Spend ›');
  });
});

describe('the tokens of the spend', () => {
  it('abbreviates them and moves to the next unit at a thousand', () => {
    expect(tokenText(0)).toBe('0');
    expect(tokenText(950)).toBe('950');
    expect(tokenText(1_500)).toBe('1.5K');
    expect(tokenText(412_800_000)).toBe('412.8M');
    expect(tokenText(999_999)).toBe('1M');
    expect(tokenText(3_200_000_000)).toBe('3.2B');
  });

  it('count input, output and both caches', () => {
    expect(tokenTotal({ input: 1, output: 2, cacheRead: 3, cacheWrite: 4 })).toBe(10);
  });
});

describe('the periods of the spend', () => {
  it('ask the desktop for one, seven, thirty and four hundred days', () => {
    expect(PERIODS.map(period => period.text)).toEqual(['Today', '7 days', '30 days', 'All']);
    expect(spendMessage('today')).toEqual({ type: 'spend', days: 1 });
    expect(spendMessage('week')).toEqual({ type: 'spend', days: 7 });
    expect(spendMessage('month')).toEqual({ type: 'spend', days: 30 });
    expect(spendMessage('all')).toEqual({ type: 'spend', days: 400 });
  });
});

describe('the totals of a report', () => {
  it('give the average a day, the peak and the dates of the chart', () => {
    const value = report(30);
    expect(perDay(value)).toBe('$6.20 a day');
    expect(peak(value)).toBe(3 * MICRO);
    expect(dayLabel('2026-11-09')).toBe('Nov 9');
    expect(perDay(report(1))).toBeNull();
  });

  it('divide the average by the days since the first one with use, like the desktop', () => {
    const quiet = { tokens: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, cost: 0, unpriced: false, runs: 0 };
    const value = report(4, {
      totals: { ...use(40), runs: 1, lines: 4, skipped: 0, unpricedModels: [] },
      days: [{ day: '2026-11-01', ...quiet }, { day: '2026-11-02', ...quiet }, { day: '2026-11-03', ...use(20) }, { day: '2026-11-04', ...use(20) }],
    });
    expect(activeDays(value)).toBe(2);
    expect(perDay(value)).toBe('$20.00 a day');
    expect(activeDays(report(3, { days: days([0, 0, 0]).map(day => ({ ...day, ...quiet })) }))).toBe(3);
  });

  it('list the models of a day with the label for an empty name, then the others', () => {
    const value = report(2, {
      dayModels: [
        {
          day: '2026-11-02',
          rows: [{ model: 'claude-opus-4', cost: 8_200_000, unpriced: false }, { model: '', cost: 0, unpriced: true }],
          others: { keys: 3, cost: 1_300_000, unpriced: false },
        },
      ],
    });
    expect(dayModelsLine(value, '2026-11-02')).toBe('claude-opus-4 $8.20 · (unknown) no price · 3 others $1.30');
    expect(dayModelsLine(value, '2026-11-01')).toBeNull();
    expect(dayModelsLine(report(1), '2026-11-01')).toBeNull();
    expect(modelName('')).toBe('(unknown)');
  });

  it('put the project after the kind in the row of an agent', () => {
    const row: SpendAgent = { id: 1, name: 'a', kind: 'claude', project: 'acme/web', deleted: false, ...use(1) };
    expect(agentNote(row, 'claude')).toBe('claude · acme/web');
    expect(agentNote({ ...row, project: undefined }, 'claude')).toBe('claude');
  });

  it('draw one bar for each day against the peak, with at least two points for a day that spent', () => {
    const value = report(3, { days: [{ day: '2026-11-01', ...use(10) }, { day: '2026-11-02', ...use(0.01) }, { day: '2026-11-03', ...use(0) }] });
    expect(bars(value, 76)).toEqual([
      { day: '2026-11-01', height: 76 },
      { day: '2026-11-02', height: 2 },
      { day: '2026-11-03', height: 0 },
    ]);
    expect(bars(report(0, { days: [] }), 76)).toEqual([]);
  });

  it('say how many models have no price, and that the total is a floor', () => {
    expect(unpricedLine(report(1))).toBeNull();
    expect(unpricedLine(report(1, { totals: { ...report(1).totals, unpricedModels: ['qwen3-coder'] } }))).toBe('1 model has no price');
    expect(unpricedLine(report(1, { totals: { ...report(1).totals, unpricedModels: ['a', 'b'] } }))).toBe('2 models have no price');
  });

  it('are empty when no line was read', () => {
    expect(isEmpty(report(1, { totals: { ...report(1).totals, lines: 0 } }))).toBe(true);
    expect(isEmpty(report(1))).toBe(false);
  });
});

describe('the lists of a report', () => {
  const model = (name: string, extra: Partial<SpendUse> = {}): SpendModel => ({ model: name, ...use(1, extra) });
  const agent = (id: number, deleted: boolean): SpendAgent => ({ id, name: `a${id}`, kind: 'claude', deleted, ...use(1) });

  it('show the top four and all of them on demand, counting the ones cut by the desktop', () => {
    const cut: SpendCut<SpendModel> = { rows: ['a', 'b', 'c', 'd', 'e', 'f'].map(name => model(name)), others: { keys: 3, ...use(1) } };
    expect(shown(cut, false).map(row => row.model)).toEqual(['a', 'b', 'c', 'd']);
    expect(shown(cut, true)).toHaveLength(6);
    expect(countOf(cut)).toBe(9);
    expect(seeAll(cut, false)).toBe('see all 9 ›');
    expect(seeAll(cut, true)).toBe('show less');
    expect(seeAll({ rows: [model('a')], others: null }, false)).toBeNull();
  });

  it('keep a model without a price apart from one that costs nothing', () => {
    const rows = [model('qwen3-coder', { cost: 0, unpriced: true }), model('free', { cost: 0 })];
    expect(rows.map(row => row.unpriced)).toEqual([true, false]);
  });

  it('count the deleted agents', () => {
    const value = report(1, { agents: { rows: [agent(1, false), agent(2, true), agent(3, true)], others: null } });
    expect(deletedAgents(value)).toBe(2);
  });
});

describe('the desktops that know the spend', () => {
  it('start at 0.2.63 and never an old or unknown one', () => {
    expect(spendCapable('0.2.63')).toBe(true);
    expect(spendCapable('0.3.0')).toBe(true);
    expect(spendCapable('0.2.62')).toBe(false);
    expect(spendCapable(null)).toBe(false);
  });

  it('read only a report with its totals, days and lists', () => {
    expect(readSpend(reply(report(1)))).not.toBeNull();
    expect(readSpend({ type: 'notice', text: 'x', tone: 'info' })).toBeNull();
    expect(readSpend({ type: 'spend' } as unknown as BridgeMsg)).toBeNull();
  });
});

describe('the feed of the spend', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  it('never asks an old desktop, which would not answer', () => {
    const { source, sent } = fake('0.2.62');
    const feed = new SpendFeed(source);
    feed.prefetch();
    feed.open();
    feed.pick('week');
    expect(sent).toEqual([]);
    expect(feed.capable()).toBe(false);
  });

  it('asks for the thirty days of the entry and keeps their total', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new SpendFeed(source);
    feed.prefetch();
    expect(sent).toEqual([{ type: 'spend', days: 30 }]);
    hear(reply(report(30)));
    expect(feed.store.get().month).toBe(185_900_000);
    expect(feed.store.get().status).toBe('ready');
  });

  it('asks for the period picked and shows loading until the matching report comes', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new SpendFeed(source);
    feed.open();
    feed.pick('week');
    expect(sent).toEqual([{ type: 'spend', days: 30 }, { type: 'spend', days: 7 }]);
    expect(feed.store.get()).toMatchObject({ period: 'week', status: 'loading', report: null });
    hear(reply(report(30)));
    expect(feed.store.get()).toMatchObject({ status: 'loading', report: null, month: 185_900_000 });
    hear(reply(report(7)));
    expect(feed.store.get().status).toBe('ready');
    expect(feed.store.get().report?.days).toHaveLength(7);
  });

  it('fails when the desktop never answers or answers with an error', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new SpendFeed(source);
    feed.open();
    jest.advanceTimersByTime(SPEND_WAIT_MS);
    expect(feed.store.get().status).toBe('error');
    feed.retry();
    expect(feed.store.get().status).toBe('loading');
    hear({ type: 'notice', text: 'bad period', tone: 'error' });
    expect(feed.store.get().status).toBe('error');
  });

  it('ignores an error while the screen is closed and stops listening when disposed', () => {
    const { source, hear, listening } = fake('0.2.63');
    const feed = new SpendFeed(source);
    feed.prefetch();
    hear({ type: 'notice', text: 'other', tone: 'error' });
    expect(feed.store.get().status).toBe('loading');
    feed.dispose();
    expect(listening()).toBe(false);
  });
});

describe('the spend on the phone', () => {
  it('has its entry on the plan usage and its screen reached from the device', () => {
    const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
    const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');
    const rings = readFileSync(join(__dirname, '..', 'src', 'screens', 'device', 'Rings.tsx'), 'utf8');
    const device = readFileSync(join(__dirname, '..', 'src', 'screens', 'device', 'DeviceScreen.tsx'), 'utf8');
    expect(rings).toContain('spending.text');
    expect(device).toContain('spend.capable()');
    expect(device).toContain('<Spend feed={spend}');
  });
});
