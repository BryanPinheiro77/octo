import { useState } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { label } from '../../core/agents';
import type { SpendAgent, SpendCut, SpendModel, SpendOthers, SpendReport } from '../../core/protocol';
import { useStore } from '../../core/store';
import type { SpendFeed, SpendPeriod } from '../../core/spend';
import { agentNote, bars, countOf, dayLabel, dayModelsLine, deletedAgents, isEmpty, modelName, money, peak, perDay, PERIODS, seeAll, shown, tokenText, tokenTotal, unpricedLine } from '../../core/spend';
import { mix } from '../../theme/color';
import { useStyles } from '../../theme/styles';
import { useTheme } from '../../theme/ThemeContext';
import type { Theme } from '../../theme/tokens';
import { CAPS, mono, sans, TIGHT, tracking } from '../../theme/type';
import { kindColor, Round } from '../../ui/atoms';
import { Note } from '../../ui/Option';
import { Press } from '../../ui/Press';
import { ProviderMark } from '../../ui/ProviderMark';
import { Segmented } from '../../ui/Segmented';

type Props = {
  feed: SpendFeed;
  host: string;
  onBack: () => void;
};

const CHART = 76;
const BAR = 7;
const MARK = 16;
const DELETED_OPACITY = 0.5;

const styles = (t: Theme) =>
  StyleSheet.create({
    top: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 18, paddingTop: 4, paddingBottom: 4 },
    who: { flex: 1, minWidth: 0, gap: 2 },
    title: { ...sans(24, 800, 26), ...tracking(24, TIGHT), color: t.text },
    sub: { ...mono(11, 400, 14), color: t.textFaint },
    tabs: { paddingHorizontal: 18, paddingTop: 12 },
    caps: { ...mono(11, 400, 14), ...tracking(11, CAPS), color: t.textFaint },
    hero: { gap: 14, paddingHorizontal: 18, paddingTop: 20, paddingBottom: 4 },
    cost: { gap: 4 },
    big: { ...sans(52, 800, 54), ...tracking(52, TIGHT), color: t.text },
    muted: { ...sans(14, 400, 18), color: t.textMuted },
    pair: { flexDirection: 'row', gap: 10 },
    stat: { flex: 1, gap: 4, paddingVertical: 12, paddingHorizontal: 14, borderRadius: 14, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.border },
    statValue: { ...sans(28, 800, 30), ...tracking(28, TIGHT), color: t.text },
    statNote: { ...mono(11, 400, 14), color: t.textMuted },
    chart: { gap: 10, marginHorizontal: 18, marginTop: 14, padding: 14, borderRadius: 14, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.border },
    chartHead: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'baseline' },
    plot: { flexDirection: 'row', alignItems: 'flex-end', height: CHART, borderBottomWidth: 1, borderBottomColor: t.borderStrong },
    slot: { flex: 1, height: CHART, alignItems: 'center', justifyContent: 'flex-end' },
    bar: { width: '100%', maxWidth: BAR, backgroundColor: t.accent, borderTopLeftRadius: 2, borderTopRightRadius: 2 },
    axis: { flexDirection: 'row', justifyContent: 'space-between' },
    axisText: { ...mono(11, 400, 14), color: t.textFaint },
    list: { marginHorizontal: 18, marginTop: 22 },
    listHead: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', height: 24 },
    row: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: 44, borderTopWidth: 1, borderTopColor: t.border },
    mark: { width: 22, alignItems: 'center', flexShrink: 0 },
    deleted: { opacity: DELETED_OPACITY },
    rowText: { flex: 1, minWidth: 0, gap: 2 },
    rowName: { ...mono(14, 400, 18), color: t.text },
    rowNameOld: { color: t.textMuted },
    rowNote: { ...mono(11, 400, 14), color: t.textMuted },
    noteLine: { flexDirection: 'row', alignItems: 'center', gap: 6 },
    tag: { paddingHorizontal: 5, borderRadius: 4, backgroundColor: t.surfaceRaised },
    tagText: { ...mono(10, 400, 12), color: t.textFaint },
    rowCost: { ...mono(15, 700, 18), color: t.text },
    noPrice: { paddingVertical: 2, paddingHorizontal: 8, borderRadius: 6, borderWidth: 1, borderStyle: 'dashed', borderColor: t.borderStrong },
    noPriceText: { ...mono(12, 400, 16), color: t.waiting },
    floor: { flexDirection: 'row', alignItems: 'center', gap: 10, marginHorizontal: 18, marginTop: 20, marginBottom: 28, paddingVertical: 12, paddingHorizontal: 14, borderRadius: 14, backgroundColor: mix(t.waiting, 7), borderWidth: 1, borderColor: mix(t.waiting, 30) },
    floorMark: { ...mono(14, 700, 16), color: t.waiting },
    floorText: { ...sans(14, 400, 19), flex: 1, color: t.text },
    floorMuted: { color: t.textMuted },
    state: { alignItems: 'flex-start', gap: 14, paddingHorizontal: 18, paddingTop: 24 },
    retry: { paddingVertical: 8, paddingHorizontal: 16, borderRadius: 12, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.border },
    retryText: { ...sans(14, 600, 18), color: t.text },
  });

function Cost({ cost, unpriced }: { cost: number; unpriced: boolean }) {
  const s = useStyles(styles);
  if (unpriced) {
    return (
      <View style={s.noPrice}>
        <Text style={s.noPriceText}>no price</Text>
      </View>
    );
  }
  return <Text style={s.rowCost}>{money(cost)}</Text>;
}

function Head({ title, cut, expanded, onToggle }: { title: string; cut: SpendCut<unknown>; expanded: boolean; onToggle: () => void }) {
  const s = useStyles(styles);
  const more = seeAll(cut, expanded);
  return (
    <View style={s.listHead}>
      <Text style={s.caps}>{title}</Text>
      {more ? (
        <Press onPress={onToggle} label={more}>
          <Text style={s.caps}>{more}</Text>
        </Press>
      ) : null}
    </View>
  );
}

function OthersRow({ others, noun }: { others: SpendOthers; noun: string }) {
  const s = useStyles(styles);
  return (
    <View style={s.row}>
      <View style={s.rowText}>
        <Text style={s.rowName}>{`${others.keys} other ${noun}`}</Text>
        <Text style={s.rowNote}>{`${tokenText(tokenTotal(others.tokens))} tokens`}</Text>
      </View>
      <Cost cost={others.cost} unpriced={others.unpriced} />
    </View>
  );
}

function Models({ cut }: { cut: SpendCut<SpendModel> }) {
  const s = useStyles(styles);
  const [expanded, setExpanded] = useState(false);
  if (!cut.rows.length) return null;
  return (
    <View style={s.list}>
      <Head title="TOP MODELS" cut={cut} expanded={expanded} onToggle={() => setExpanded(!expanded)} />
      {shown(cut, expanded).map(row => (
        <View key={row.model} style={s.row}>
          <View style={s.rowText}>
            <Text style={s.rowName} numberOfLines={1}>
              {modelName(row.model)}
            </Text>
            <Text style={s.rowNote}>{`${tokenText(tokenTotal(row.tokens))} tokens`}</Text>
          </View>
          <Cost cost={row.cost} unpriced={row.unpriced} />
        </View>
      ))}
      {expanded && cut.others ? <OthersRow others={cut.others} noun="models" /> : null}
    </View>
  );
}

function AgentRow({ row }: { row: SpendAgent }) {
  const t = useTheme();
  const s = useStyles(styles);
  return (
    <View style={s.row}>
      <View style={[s.mark, row.deleted && s.deleted]}>
        <ProviderMark kind={row.kind} size={MARK} style={[mono(MARK, 700), { color: kindColor(t, row.kind) }]} />
      </View>
      <View style={s.rowText}>
        <Text style={[s.rowName, row.deleted && s.rowNameOld]} numberOfLines={1}>
          {row.name}
        </Text>
        <View style={s.noteLine}>
          <Text style={s.rowNote}>{agentNote(row, label(row.kind))}</Text>
          {row.deleted ? (
            <View style={s.tag}>
              <Text style={s.tagText}>deleted</Text>
            </View>
          ) : null}
        </View>
      </View>
      <Cost cost={row.cost} unpriced={row.unpriced} />
    </View>
  );
}

function Agents({ cut }: { cut: SpendCut<SpendAgent> }) {
  const s = useStyles(styles);
  const [expanded, setExpanded] = useState(false);
  if (!cut.rows.length) return null;
  return (
    <View style={s.list}>
      <Head title="TOP AGENTS" cut={cut} expanded={expanded} onToggle={() => setExpanded(!expanded)} />
      {shown(cut, expanded).map(row => (
        <AgentRow key={row.id} row={row} />
      ))}
      {expanded && cut.others ? <OthersRow others={cut.others} noun="agents" /> : null}
    </View>
  );
}

function Chart({ report }: { report: SpendReport }) {
  const s = useStyles(styles);
  const [picked, setPicked] = useState<string | null>(null);
  const first = report.days[0];
  const last = report.days[report.days.length - 1];
  if (!first || !last) return null;
  const day = report.days.find(item => item.day === picked) || null;
  const detail = day ? dayModelsLine(report, day.day) : null;
  return (
    <View style={s.chart}>
      <View style={s.chartHead}>
        <Text style={s.caps}>PER DAY</Text>
        <Text style={s.statNote}>{`peak ${money(peak(report))}`}</Text>
      </View>
      <View style={s.plot}>
        {bars(report, CHART).map(bar => (
          <Press key={bar.day} style={s.slot} onPress={() => setPicked(picked === bar.day ? null : bar.day)} label={`${dayLabel(bar.day)} ${money(report.days.find(item => item.day === bar.day)?.cost || 0)}`}>
            <View style={[s.bar, { height: bar.height }]} />
          </Press>
        ))}
      </View>
      {day ? <Text style={s.statNote}>{`${dayLabel(day.day)} · ${money(day.cost)}${detail ? ` · ${detail}` : ''}`}</Text> : null}
      <View style={s.axis}>
        <Text style={s.axisText}>{dayLabel(first.day)}</Text>
        {first.day === last.day ? null : <Text style={s.axisText}>{dayLabel(last.day)}</Text>}
      </View>
    </View>
  );
}

function Report({ report }: { report: SpendReport }) {
  const s = useStyles(styles);
  const { totals } = report;
  const unpriced = unpricedLine(report);
  const deleted = deletedAgents(report);
  const note = [perDay(report), unpriced].filter(Boolean).join(' · ');
  if (isEmpty(report)) return <Note text="No spend in this period" />;
  return (
    <>
      <View style={s.hero}>
        <View style={s.cost}>
          <Text style={s.caps}>COST · AT API PRICES</Text>
          <Text style={s.big}>{money(totals.cost)}</Text>
          {note ? <Text style={s.muted}>{note}</Text> : null}
        </View>
        <View style={s.pair}>
          <View style={s.stat}>
            <Text style={s.caps}>TOKENS</Text>
            <Text style={s.statValue}>{tokenText(tokenTotal(totals.tokens))}</Text>
            <Text style={s.statNote}>{`in ${tokenText(totals.tokens.input)} · out ${tokenText(totals.tokens.output)}`}</Text>
          </View>
          <View style={s.stat}>
            <Text style={s.caps}>AGENTS</Text>
            <Text style={s.statValue}>{String(totals.runs)}</Text>
            <Text style={s.statNote}>{deleted ? `${deleted} since deleted` : `${countOf(report.agents)} listed`}</Text>
          </View>
        </View>
      </View>
      <Chart report={report} />
      <Models cut={report.models} />
      <Agents cut={report.agents} />
      {unpriced ? (
        <View style={s.floor}>
          <Text style={s.floorMark}>!</Text>
          <Text style={s.floorText}>
            {`No price for ${totals.unpricedModels.length} ${totals.unpricedModels.length === 1 ? 'model' : 'models'}. `}
            <Text style={s.floorMuted}>The total is a floor.</Text>
          </Text>
        </View>
      ) : null}
    </>
  );
}

export function Spend({ feed, host, onBack }: Props) {
  const s = useStyles(styles);
  const insets = useSafeAreaInsets();
  const { period, status, report } = useStore(feed.store);
  return (
    <View style={{ flex: 1 }}>
      <View style={[s.top, { paddingTop: insets.top + 8 }]}>
        <Round icon="back" label="back" onPress={onBack} />
        <View style={s.who}>
          <Text style={s.title}>Spend</Text>
          <Text style={s.sub} numberOfLines={1}>{`${host} · at API prices`}</Text>
        </View>
      </View>
      <View style={s.tabs}>
        <Segmented<SpendPeriod> items={PERIODS.map(item => ({ value: item.key, text: item.text }))} value={period} label="period" stretch onPick={value => feed.pick(value)} />
      </View>
      <ScrollView contentContainerStyle={{ paddingBottom: insets.bottom + 28 }} showsVerticalScrollIndicator={false}>
        {status === 'error' ? (
          <View style={s.state}>
            <Note text="Could not read the spend from your computer" />
            <Press style={s.retry} onPress={() => feed.retry()} label="try again">
              <Text style={s.retryText}>Try again</Text>
            </Press>
          </View>
        ) : report ? (
          <Report report={report} />
        ) : (
          <View style={s.state}>
            <Text style={s.muted}>Reading the spend…</Text>
          </View>
        )}
      </ScrollView>
    </View>
  );
}
