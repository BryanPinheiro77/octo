import { atLeast } from './chat';
import type { DeviceLink } from './link';
import type { BridgeMsg, PhoneMsg, SpendAgent, SpendCounts, SpendCut, SpendReport } from './protocol';
import { Store } from './store';

export type SpendPeriod = 'today' | 'week' | 'month' | 'all';
export type SpendStatus = 'loading' | 'ready' | 'error';

export type SpendState = {
  period: SpendPeriod;
  status: SpendStatus;
  report: SpendReport | null;
  month: number | null;
};

export type PeriodDef = {
  key: SpendPeriod;
  text: string;
  days: number;
};

export type Bar = {
  day: string;
  height: number;
};

type Source = Pick<DeviceLink, 'send' | 'listen' | 'version'>;

const SPEND_SINCE = [0, 2, 63];
const MICRO = 1_000_000;
const CENT_MICRO = 10_000;
const FINEST_MICRO = 100;
export const UNKNOWN_MODEL = '(unknown)';
const THOUSAND = 1000;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const UNITS = ['', 'K', 'M', 'B'];

export const SPEND_WAIT_MS = 20000;
export const TOP_ROWS = 4;
export const MIN_BAR = 2;
export const PERIODS: PeriodDef[] = [
  { key: 'today', text: 'Today', days: 1 },
  { key: 'week', text: '7 days', days: 7 },
  { key: 'month', text: '30 days', days: 30 },
  { key: 'all', text: 'All', days: 400 },
];

const INITIAL: SpendState = { period: 'month', status: 'loading', report: null, month: null };

export function spendCapable(version: string | null): boolean {
  return atLeast(version, SPEND_SINCE);
}

export function periodOf(key: SpendPeriod): PeriodDef {
  return PERIODS.find(period => period.key === key) || PERIODS[0];
}

export function spendMessage(key: SpendPeriod): PhoneMsg {
  return { type: 'spend', days: periodOf(key).days };
}

export function readSpend(message: BridgeMsg): SpendReport | null {
  if (message.type !== 'spend') return null;
  const ok = message.totals && Array.isArray(message.days) && message.models && message.agents && Array.isArray(message.models.rows) && Array.isArray(message.agents.rows);
  return ok ? message : null;
}

function grouped(whole: string): string {
  return whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
}

export function money(micro: number): string {
  const units = Math.max(0, Math.round(Number(micro) || 0));
  if (units === 0) return '$0.00';
  if (units < FINEST_MICRO) return '<$0.0001';
  if (units < CENT_MICRO) return `$0.${String(Math.floor((units + FINEST_MICRO / 2) / FINEST_MICRO)).padStart(4, '0')}`;
  const cents = Math.floor((units + CENT_MICRO / 2) / CENT_MICRO);
  return `$${grouped(String(Math.floor(cents / 100)))}.${String(cents % 100).padStart(2, '0')}`;
}

export function entryText(month: number | null): string {
  if (month === null) return 'Spend ›';
  const dollars = month / MICRO;
  return dollars >= 1 ? `Spend · $${grouped(String(Math.round(dollars)))} ›` : `Spend · ${money(month)} ›`;
}

export function tokenText(count: number): string {
  let value = count;
  let unit = 0;
  while (unit < UNITS.length - 1 && Math.round(value * 10) / 10 >= THOUSAND) {
    value /= THOUSAND;
    unit += 1;
  }
  return unit === 0 ? String(Math.round(count)) : `${Math.round(value * 10) / 10}${UNITS[unit]}`;
}

export function tokenTotal(tokens: SpendCounts): number {
  return tokens.input + tokens.output + tokens.cacheRead + tokens.cacheWrite;
}

export function dayLabel(day: string): string {
  const [, month, date] = day.split('-');
  return `${MONTHS[Number(month) - 1] || month} ${Number(date)}`;
}

export function activeDays(report: SpendReport): number {
  const first = report.days.findIndex(day => day.runs > 0 || tokenTotal(day.tokens) > 0);
  return first > 0 ? report.days.length - first : report.days.length;
}

export function perDay(report: SpendReport): string | null {
  const length = activeDays(report);
  return length > 1 && report.totals.cost ? `${money(report.totals.cost / length)} a day` : null;
}

export function modelName(model: string): string {
  return model || UNKNOWN_MODEL;
}

export function agentNote(row: SpendAgent, kindLabel: string): string {
  return row.project ? `${kindLabel} · ${row.project}` : kindLabel;
}

export function dayModelsLine(report: SpendReport, day: string): string | null {
  const entry = (report.dayModels || []).find(item => item.day === day);
  if (!entry) return null;
  const parts = entry.rows.map(row => `${modelName(row.model)} ${row.unpriced && !row.cost ? 'no price' : money(row.cost)}`);
  if (entry.others) parts.push(`${entry.others.keys} others ${entry.others.unpriced && !entry.others.cost ? 'no price' : money(entry.others.cost)}`);
  return parts.join(' · ');
}

export function peak(report: SpendReport): number {
  return report.days.reduce((top, day) => Math.max(top, day.cost), 0);
}

export function bars(report: SpendReport, height: number): Bar[] {
  const top = peak(report);
  return report.days.map(day => ({ day: day.day, height: day.cost > 0 && top > 0 ? Math.max(MIN_BAR, Math.round((day.cost / top) * height)) : 0 }));
}

export function unpricedLine(report: SpendReport): string | null {
  const count = report.totals.unpricedModels.length;
  if (!count) return null;
  return `${count} ${count === 1 ? 'model has' : 'models have'} no price`;
}

export function deletedAgents(report: SpendReport): number {
  return report.agents.rows.filter(row => row.deleted).length;
}

export function isEmpty(report: SpendReport): boolean {
  return report.totals.lines === 0;
}

export function countOf<T>(cut: SpendCut<T>): number {
  return cut.rows.length + (cut.others ? cut.others.keys : 0);
}

export function shown<T>(cut: SpendCut<T>, expanded: boolean): T[] {
  return expanded ? cut.rows : cut.rows.slice(0, TOP_ROWS);
}

export function seeAll<T>(cut: SpendCut<T>, expanded: boolean): string | null {
  if (countOf(cut) <= TOP_ROWS) return null;
  return expanded ? 'show less' : `see all ${countOf(cut)} ›`;
}

export class SpendFeed {
  readonly store = new Store<SpendState>(INITIAL);
  private opened = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly unlisten: () => void;

  constructor(private readonly link: Source) {
    this.unlisten = link.listen(message => this.hear(message));
  }

  capable(): boolean {
    return spendCapable(this.link.version);
  }

  prefetch(): void {
    if (this.capable()) this.link.send(spendMessage('month'));
  }

  open(): void {
    this.opened = true;
    const state = this.store.get();
    if (!state.report) this.store.patch({ status: 'loading' });
    this.request();
  }

  close(): void {
    this.opened = false;
    this.clearTimer();
  }

  pick(period: SpendPeriod): void {
    this.store.patch({ period, status: 'loading', report: null });
    this.request();
  }

  retry(): void {
    this.pick(this.store.get().period);
  }

  dispose(): void {
    this.unlisten();
    this.clearTimer();
  }

  private request(): void {
    if (!this.capable()) return;
    this.link.send(spendMessage(this.store.get().period));
    this.clearTimer();
    this.timer = setTimeout(() => this.fail(), SPEND_WAIT_MS);
  }

  private hear(message: BridgeMsg): void {
    if (message.type === 'notice' && message.tone === 'error') {
      this.fail();
      return;
    }
    const report = readSpend(message);
    if (!report) return;
    const state = this.store.get();
    const month = report.days.length === periodOf('month').days ? report.totals.cost : state.month;
    if (report.days.length !== periodOf(state.period).days) {
      this.store.patch({ month });
      return;
    }
    this.clearTimer();
    this.store.patch({ report, status: 'ready', month });
  }

  private fail(): void {
    this.clearTimer();
    if (this.opened && this.store.get().status === 'loading') this.store.patch({ status: 'error' });
  }

  private clearTimer(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }
}
