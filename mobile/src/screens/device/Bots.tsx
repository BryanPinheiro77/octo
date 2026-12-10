import * as Clipboard from 'expo-clipboard';
import { useState } from 'react';
import { FlatList, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { label } from '../../core/agents';
import type { BotAction } from '../../core/bots';
import { autonomyText, botLine, botMood, canSay, capLine, checkLine, costText, durationText, entryLine, MAX_SAY_CHARS, nameColor, needsApproval, pausedBot, runCounts, runLine, scheduleLine, spentTotal, startedBy, telegramLine, thinkingIn, triggerText, webhookLine, whenText } from '../../core/bots';
import type { BotsFeed } from '../../core/bots';
import { visibleGroups } from '../../core/groups';
import type { Asked } from '../../core/model';
import type { AgentKind, BotMessage, BotRun, BotView } from '../../core/protocol';
import { money } from '../../core/spend';
import { useSelect, useStore } from '../../core/store';
import { Switch } from '../../sheets/Appearance';
import { mix } from '../../theme/color';
import { useStyles } from '../../theme/styles';
import { useTheme } from '../../theme/ThemeContext';
import type { Theme } from '../../theme/tokens';
import { CAPS, mono, sans, TIGHT, tracking } from '../../theme/type';
import { kindColor, Round, toneColor } from '../../ui/atoms';
import { Brand } from '../../ui/Brand';
import { Button } from '../../ui/Button';
import { Icon } from '../../ui/Icon';
import { useKeyboard } from '../../ui/keyboard';
import { Mascot } from '../../ui/Mascot';
import { Note } from '../../ui/Option';
import { Press } from '../../ui/Press';
import { toast } from '../../ui/Toast';
import { useFollow } from './Chat';
import { GroupChat, GroupRow } from './Groups';
import { Templates } from './Templates';

type Props = {
  feed: BotsFeed;
  host: string;
  previews: ReadonlyMap<number, Asked>;
  now: number;
  onAgent: (id: number) => void;
  folders: string[];
  agent: AgentKind;
};

const MARK = 40;
const BIG_MARK = 36;
const CHAT_MARK = 24;
const INPUT_MAX = 120;

const styles = (t: Theme) =>
  StyleSheet.create({
    top: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 18, paddingBottom: 8 },
    who: { flex: 1, minWidth: 0, gap: 2 },
    title: { ...sans(24, 800, 26), ...tracking(24, TIGHT), color: t.text },
    sub: { ...mono(11, 400, 14), color: t.textFaint },
    caps: { ...mono(11, 400, 14), ...tracking(11, CAPS), color: t.textFaint },
    head: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 18, paddingTop: 14, paddingBottom: 6 },
    banner: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 18, marginTop: 8, paddingVertical: 12, paddingHorizontal: 14, borderRadius: 16, backgroundColor: mix(t.waiting, 7), borderWidth: 1, borderColor: mix(t.waiting, 32) },
    bannerText: { flex: 1, minWidth: 0, gap: 2 },
    bannerTitle: { ...sans(16, 700, 20), color: t.text },
    bannerSub: { ...mono(12, 400, 16), color: t.textMuted },
    bannerGo: { ...sans(14, 700, 18), color: t.waiting },
    row: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingVertical: 14, paddingHorizontal: 18, borderTopWidth: 1, borderTopColor: t.border },
    rowText: { flex: 1, minWidth: 0, gap: 2 },
    rowName: { ...sans(20, 800, 24), ...tracking(20, TIGHT) },
    rowSub: { ...mono(12, 400, 16), color: t.textMuted },
    rowLine: { ...sans(15, 400, 20) },
    rowSide: { alignItems: 'flex-end', gap: 8, flexShrink: 0 },
    cost: { ...mono(15, 700, 18), color: t.text },
    state: { alignItems: 'flex-start', gap: 14, paddingHorizontal: 18, paddingTop: 24 },
    muted: { ...sans(14, 400, 18), color: t.textMuted },
    retry: { paddingVertical: 8, paddingHorizontal: 16, borderRadius: 12, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.border },
    retryText: { ...sans(14, 600, 18), color: t.text },
    hero: { gap: 14, paddingHorizontal: 18, paddingTop: 8, paddingBottom: 16 },
    heroTop: { flexDirection: 'row', alignItems: 'flex-end', justifyContent: 'space-between', gap: 12 },
    big: { ...sans(48, 800, 50), ...tracking(48, TIGHT), color: t.text },
    counts: { alignItems: 'flex-end', gap: 2 },
    countText: { ...mono(12, 400, 16), color: t.textMuted },
    actions: { flexDirection: 'row', gap: 10, paddingHorizontal: 18 },
    grow: { flex: 1 },
    run: { gap: 8, paddingVertical: 12, paddingHorizontal: 18, borderTopWidth: 1, borderTopColor: t.border },
    runHead: { flexDirection: 'row', alignItems: 'center', gap: 10 },
    runMark: { ...mono(14, 700, 18), width: 14, textAlign: 'center' },
    runText: { flex: 1, minWidth: 0, gap: 2 },
    runTitle: { ...sans(16, 700, 20), color: t.text },
    runSub: { ...mono(12, 400, 16), color: t.textFaint },
    runCost: { ...mono(15, 700, 18), color: t.text },
    summary: { marginLeft: 24, padding: 12, borderRadius: 14, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    summaryText: { ...mono(13, 400, 19), color: t.text },
    session: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', marginLeft: 24, paddingVertical: 10, paddingHorizontal: 14, borderRadius: 14, borderWidth: 1, borderColor: t.border },
    sessionText: { ...sans(15, 700, 18), color: t.accent },
    card: { gap: 12, marginHorizontal: 18, padding: 16, borderRadius: 20, backgroundColor: mix(t.waiting, 6, t.surface), borderWidth: 1, borderColor: mix(t.waiting, 32) },
    cardHead: { ...sans(16, 700, 20), color: t.waiting },
    cardCaps: { ...mono(11, 400, 14), ...tracking(11, CAPS), color: t.textFaint },
    command: { padding: 12, borderRadius: 12, backgroundColor: t.bg, borderWidth: 1, borderColor: t.border },
    commandText: { ...mono(14, 700, 20), color: t.text },
    context: { ...sans(14, 400, 20), color: t.textMuted },
    tags: { ...mono(12, 400, 16), color: t.textFaint },
    answers: { gap: 10, paddingHorizontal: 18, paddingTop: 16 },
    link: { alignSelf: 'center', flexDirection: 'row', alignItems: 'center', gap: 6, paddingVertical: 16 },
    linkText: { ...sans(15, 700, 18), color: t.accent },
    chatTop: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 18, paddingBottom: 8 },
    chatWho: { flex: 1, minWidth: 0, gap: 2 },
    chatName: { ...sans(20, 800, 22), ...tracking(20, TIGHT) },
    pill: { height: 34, paddingHorizontal: 12, borderRadius: 12, alignItems: 'center', justifyContent: 'center', backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    pillText: { ...sans(14, 700, 18), color: t.text },
    list: { flex: 1, minHeight: 0 },
    listContent: { gap: 16, paddingHorizontal: 18, paddingVertical: 12 },
    mine: { alignSelf: 'flex-end', maxWidth: '82%', paddingVertical: 10, paddingHorizontal: 14, borderRadius: 18, backgroundColor: t.surfaceRaised },
    mineText: { ...sans(16, 400, 22), color: t.text },
    theirs: { flexDirection: 'row', gap: 10, alignItems: 'flex-start', paddingRight: 24 },
    theirsBody: { flex: 1, minWidth: 0, gap: 2 },
    theirsHead: { flexDirection: 'row', alignItems: 'baseline', gap: 8 },
    theirsName: { ...sans(15, 700, 18) },
    theirsAt: { ...mono(11, 400, 14), color: t.textFaint },
    theirsText: { ...sans(16, 400, 22), color: t.text },
    failed: { color: t.lost },
    thinking: { ...mono(12, 400, 16), color: t.textMuted },
    empty: { ...sans(15, 400, 20), color: t.textMuted, paddingHorizontal: 18, paddingTop: 12 },
    composer: { flexDirection: 'row', alignItems: 'flex-end', gap: 8, margin: 12, paddingTop: 6, paddingRight: 6, paddingBottom: 6, paddingLeft: 16, borderRadius: 22, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.borderStrong },
    input: { ...sans(16, 400, 22), flex: 1, color: t.text, padding: 0, paddingVertical: 7, maxHeight: INPUT_MAX, textAlignVertical: 'top' },
    send: { width: 36, height: 36, borderRadius: 12, alignItems: 'center', justifyContent: 'center', backgroundColor: t.accent },
    sendOff: { backgroundColor: t.surface },
    entry: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 18, marginBottom: 12, paddingVertical: 12, paddingRight: 12, paddingLeft: 14, borderRadius: 18, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    entryWaiting: { backgroundColor: mix(t.waiting, 6, t.surface), borderColor: mix(t.waiting, 32) },
    entryHeld: { backgroundColor: t.surfaceRaised },
    entryBody: { flex: 1, minWidth: 0 },
    entryTitle: { ...sans(16, 700, 20), color: t.text },
    entrySub: { ...mono(12, 400, 16), color: t.textMuted },
    chevron: { ...sans(18), color: t.textFaint, flexShrink: 0 },
    block: { gap: 10, paddingHorizontal: 18, paddingVertical: 12, borderTopWidth: 1, borderTopColor: t.border },
    blockRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12 },
    blockText: { flex: 1, minWidth: 0, gap: 2 },
    blockTitle: { ...sans(16, 700, 20), color: t.text },
    blockSub: { ...mono(12, 400, 16), color: t.textMuted },
    urlRow: { flexDirection: 'row', alignItems: 'center', gap: 10 },
    url: { flex: 1, minWidth: 0, ...mono(12, 400, 16), color: t.text },
    chips: { flexDirection: 'row', flexWrap: 'wrap', gap: 8 },
    chip: { paddingVertical: 6, paddingHorizontal: 12, borderRadius: 14, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    chipOn: { backgroundColor: t.surfaceRaised, borderColor: t.borderStrong },
    chipText: { ...sans(14, 600, 18), color: t.textMuted },
    chipTextOn: { color: t.text },
    templatesLink: { ...sans(14, 700, 18), color: t.accent },
  });

function Top({ title, sub, onBack, children }: { title: string; sub: string; onBack: () => void; children?: React.ReactNode }) {
  const s = useStyles(styles);
  const insets = useSafeAreaInsets();
  return (
    <View style={[s.top, { paddingTop: insets.top + 8 }]}>
      <Round icon="back" label="back" onPress={onBack} />
      {children}
      <View style={s.who}>
        <Text style={s.title} numberOfLines={1}>
          {title}
        </Text>
        <Text style={s.sub} numberOfLines={1}>
          {sub}
        </Text>
      </View>
    </View>
  );
}

function Face({ bot, size, now }: { bot: BotView; size: number; now: number }) {
  return <Mascot bot={bot} mood={botMood(bot, now)} size={size} />;
}

export function BotsEntry({ feed }: { feed: BotsFeed }) {
  const s = useStyles(styles);
  const line = useSelect(feed.store, state => entryLine(state.bots));
  const needs = useSelect(feed.store, state => needsApproval(state.bots).length);
  return (
    <Press style={[s.entry, needs > 0 && s.entryWaiting]} held={s.entryHeld} label={needs ? `Bots, ${needs} need approval` : 'Bots'} onPress={() => feed.open()}>
      <Brand mood={needs ? 'needs' : 'idle'} size={30} />
      <View style={s.entryBody}>
        <Text style={s.entryTitle}>Bots</Text>
        <Text style={s.entrySub} numberOfLines={1}>
          {line}
        </Text>
      </View>
      <Text style={s.chevron}>›</Text>
    </Press>
  );
}

function copy(text: string, done: string) {
  Clipboard.setStringAsync(text).then(
    () => toast(done, 'success'),
    () => toast('Could not copy', 'error'),
  );
}

function Triggers({ bot, feed }: { bot: BotView; feed: BotsFeed }) {
  const s = useStyles(styles);
  const webhook = webhookLine(bot);
  const check = checkLine(bot);
  return (
    <>
      <View style={s.head}>
        <Text style={s.caps}>TRIGGERS</Text>
      </View>
      <View style={s.block}>
        <Text style={s.blockTitle}>Schedule</Text>
        <Text style={s.blockSub}>{triggerText(bot)}</Text>
      </View>
      <View style={s.block}>
        <View style={s.blockRow}>
          <View style={s.blockText}>
            <Text style={s.blockTitle}>Webhook</Text>
            <Text style={s.blockSub}>{webhook.text}</Text>
          </View>
          {webhook.on ? <Switch on flip={() => feed.turnWebhookOff(bot.id)} label={`turn off the webhook of ${bot.name}`} /> : null}
        </View>
        {webhook.url ? (
          <View style={s.urlRow}>
            <Text style={s.url} selectable numberOfLines={2}>
              {webhook.url}
            </Text>
            <Button kind="ghost" text="Copy" onPress={() => copy(webhook.url || '', 'Webhook address copied')} />
          </View>
        ) : null}
      </View>
      {check ? (
        <View style={s.block}>
          <Text style={s.blockTitle}>Check script</Text>
          <Text style={s.blockSub} selectable>
            {check}
          </Text>
          <Text style={s.blockSub}>Change it in Octo on the computer.</Text>
        </View>
      ) : null}
    </>
  );
}

function Telegram({ bots, feed }: { bots: BotView[]; feed: BotsFeed }) {
  const s = useStyles(styles);
  const t = useTheme();
  const view = useSelect(feed.store, state => state.telegram);
  const line = telegramLine(view);
  return (
    <>
      <View style={s.head}>
        <Text style={s.caps}>TELEGRAM</Text>
      </View>
      <View style={s.block}>
        <View style={s.blockRow}>
          <View style={s.blockText}>
            <Text style={[s.blockTitle, { color: toneColor(t, line.tone) }]}>{line.text}</Text>
          </View>
          {view && view.configured ? <Switch on={view.enabled} flip={() => feed.setTelegram({ enabled: !view.enabled })} label={view.enabled ? 'turn Telegram off' : 'turn Telegram on'} /> : null}
        </View>
        {view && view.configured && bots.length ? (
          <>
            <Text style={s.blockSub}>Default bot</Text>
            <View style={s.chips}>
              {bots.map(bot => (
                <Press key={bot.id} style={[s.chip, view.defaultBot === bot.id && s.chipOn]} label={`default bot ${bot.name}`} onPress={() => feed.setTelegram({ defaultBot: bot.id })}>
                  <Text style={[s.chipText, view.defaultBot === bot.id && s.chipTextOn]}>{bot.name}</Text>
                </Press>
              ))}
            </View>
          </>
        ) : null}
      </View>
    </>
  );
}

function Row({ bot, now, feed }: { bot: BotView; now: number; feed: BotsFeed }) {
  const s = useStyles(styles);
  const line = botLine(bot, now);
  const t = useTheme();
  const paused = pausedBot(bot, now);
  return (
    <Press style={s.row} label={bot.name} onPress={() => feed.pick(bot.id, 'history')}>
      <Face bot={bot} size={MARK} now={now} />
      <View style={s.rowText}>
        <Text style={[s.rowName, { color: nameColor(bot) }]} numberOfLines={1}>
          {bot.name}
        </Text>
        <Text style={s.rowSub} numberOfLines={1}>
          <Text style={{ color: kindColor(t, bot.agent) }}>{`${label(bot.agent)} `}</Text>
          {scheduleLine(bot, now)}
        </Text>
        <Text style={[s.rowLine, { color: toneColor(t, line.tone) }]} numberOfLines={1}>
          {line.mark ? `${line.mark} ${line.text}` : line.text}
        </Text>
      </View>
      <View style={s.rowSide}>
        <Text style={s.cost}>{money(bot.spentToday)}</Text>
        <Switch on={!paused} flip={() => feed.act(paused ? 'resumeBot' : 'pauseBot', bot.id)} label={paused ? `resume ${bot.name}` : `pause ${bot.name}`} />
      </View>
    </Press>
  );
}

function List({ feed, host, previews, now }: { feed: BotsFeed; host: string; previews: ReadonlyMap<number, Asked>; now: number }) {
  const s = useStyles(styles);
  const insets = useSafeAreaInsets();
  const { status, bots, groups } = useStore(feed.store);
  const shown = visibleGroups(groups);
  const asking = needsApproval(bots)[0];
  const ask = asking && asking.waiting !== null && asking.waiting !== undefined ? previews.get(asking.waiting) : undefined;
  return (
    <View style={{ flex: 1 }}>
      <Top title="Bots" sub={bots ? `${host} · ${bots.length} ${bots.length === 1 ? 'bot' : 'bots'} · ${money(spentTotal(bots))} today` : host} onBack={() => feed.back()} />
      <ScrollView contentContainerStyle={{ paddingBottom: insets.bottom + 28 }} showsVerticalScrollIndicator={false}>
        {asking ? (
          <Press style={s.banner} label={`${asking.name} needs approval`} onPress={() => feed.pick(asking.id, 'approval')}>
            <View style={s.bannerText}>
              <Text style={s.bannerTitle} numberOfLines={1}>{`${asking.name} needs approval`}</Text>
              {ask ? (
                <Text style={s.bannerSub} numberOfLines={1}>
                  {ask.question}
                </Text>
              ) : null}
            </View>
            <Text style={s.bannerGo}>Review</Text>
          </Press>
        ) : null}
        {bots ? (
          <>
            <View style={s.head}>
              <Text style={s.caps}>YOUR BOTS</Text>
              <Press label="Templates" onPress={() => feed.openTemplates()}>
                <Text style={s.templatesLink}>+ From a template</Text>
              </Press>
            </View>
            {bots.length ? bots.map(bot => <Row key={bot.id} bot={bot} now={now} feed={feed} />) : <Text style={s.empty}>No bots yet. Create one in Octo on the computer, or with octo bot add.</Text>}
            <Telegram bots={bots} feed={feed} />
            {shown.length ? (
              <>
                <View style={s.head}>
                  <Text style={s.caps}>GROUPS</Text>
                  <Text style={s.caps}>today</Text>
                </View>
                {shown.map(group => (
                  <GroupRow key={group.id} group={group} bots={bots} feed={feed} />
                ))}
              </>
            ) : null}
          </>
        ) : status === 'error' ? (
          <View style={s.state}>
            <Note text="Could not read the bots from your computer" />
            <Press style={s.retry} onPress={() => feed.retry()} label="try again">
              <Text style={s.retryText}>Try again</Text>
            </Press>
          </View>
        ) : (
          <View style={s.state}>
            <Text style={s.muted}>Reading the bots…</Text>
          </View>
        )}
      </ScrollView>
    </View>
  );
}

function RunRow({ run, now, onAgent }: { run: BotRun; now: number; onAgent: (id: number) => void }) {
  const s = useStyles(styles);
  const t = useTheme();
  const [open, setOpen] = useState(false);
  const line = runLine(run);
  const color = toneColor(t, line.tone);
  const sub = [whenText(run.at, now), startedBy(run), run.duration ? durationText(run.duration) : ''].filter(Boolean).join(' · ');
  return (
    <View style={s.run}>
      <Press style={s.runHead} label={line.text} onPress={() => setOpen(!open)}>
        <Text style={[s.runMark, { color }]}>{line.mark}</Text>
        <View style={s.runText}>
          <Text style={[s.runTitle, { color }]} numberOfLines={open ? undefined : 1}>
            {line.text}
          </Text>
          <Text style={s.runSub}>{sub}</Text>
        </View>
        <Text style={s.runCost}>{costText(run)}</Text>
      </Press>
      {open && run.summary ? (
        <View style={s.summary}>
          <Text style={s.summaryText} selectable>
            {run.summary}
          </Text>
        </View>
      ) : null}
      {open && typeof run.agent === 'number' ? <AgentLink id={run.agent} onAgent={onAgent} /> : null}
    </View>
  );
}

function AgentLink({ id, onAgent }: { id: number; onAgent: (id: number) => void }) {
  const s = useStyles(styles);
  const t = useTheme();
  return (
    <Press style={s.session} label="open agent session" onPress={() => onAgent(id)}>
      <Text style={s.sessionText}>Open agent session</Text>
      <Icon name="chevron" size={16} color={t.accent} />
    </Press>
  );
}

function History({ feed, bot, now, onAgent }: { feed: BotsFeed; bot: BotView; now: number; onAgent: (id: number) => void }) {
  const s = useStyles(styles);
  const t = useTheme();
  const insets = useSafeAreaInsets();
  const counts = runCounts(bot.history);
  const cap = capLine(bot);
  return (
    <View style={{ flex: 1 }}>
      <Top title={bot.name} sub={`${label(bot.agent)} · ${triggerText(bot)}`} onBack={() => feed.back()}>
        <Face bot={bot} size={BIG_MARK} now={now} />
      </Top>
      <ScrollView contentContainerStyle={{ paddingBottom: insets.bottom + 28 }} showsVerticalScrollIndicator={false}>
        <View style={s.hero}>
          <View style={s.heroTop}>
            <View>
              <Text style={s.caps}>SPENT TODAY</Text>
              <Text style={s.big}>{money(bot.spentToday)}</Text>
            </View>
            <View style={s.counts}>
              <Text style={s.countText}>{`${counts.runs} runs`}</Text>
              <Text style={[s.countText, { color: toneColor(t, 'green') }]}>{`${counts.done} done`}</Text>
              {counts.failed ? <Text style={[s.countText, { color: toneColor(t, 'red') }]}>{`${counts.failed} failed`}</Text> : null}
              {cap ? <Text style={s.countText}>{cap}</Text> : null}
            </View>
          </View>
        </View>
        {bot.waiting !== null && bot.waiting !== undefined ? (
          <View style={s.actions}>
            <View style={s.grow}>
              <Button kind="primary" big text="Review approval" onPress={() => feed.show('approval')} />
            </View>
          </View>
        ) : null}
        <View style={[s.actions, { paddingTop: 10 }]}>
          <View style={s.grow}>
            <Button kind={bot.running ? 'ghost' : 'primary'} big text={bot.running ? 'Running…' : 'Run now'} onPress={() => (bot.running ? undefined : feed.act('runBot', bot.id))} />
          </View>
          <Button kind="ghost" big text="Chat" onPress={() => feed.show('chat')} />
        </View>
        <Triggers bot={bot} feed={feed} />
        <View style={s.head}>
          <Text style={s.caps}>RUNS</Text>
          <Text style={s.caps}>cost</Text>
        </View>
        {bot.history.length ? bot.history.map((run, at) => <RunRow key={`${run.at}-${at}`} run={run} now={now} onAgent={onAgent} />) : <Text style={s.empty}>This bot has not run yet.</Text>}
      </ScrollView>
    </View>
  );
}

function Approval({ feed, bot, now, ask, onAgent }: { feed: BotsFeed; bot: BotView; now: number; ask: Asked | undefined; onAgent: (id: number) => void }) {
  const s = useStyles(styles);
  const waiting = bot.waiting !== null && bot.waiting !== undefined;
  const answer = (type: BotAction) => {
    feed.act(type, bot.id);
    feed.back();
  };
  return (
    <View style={{ flex: 1 }}>
      <Top title="Approval" sub={`${bot.name} · ${autonomyText(bot)}`} onBack={() => feed.back()}>
        <Face bot={bot} size={BIG_MARK} now={now} />
      </Top>
      {waiting ? (
        <>
          <View style={s.card}>
            <Text style={s.cardHead}>Waiting for your approval</Text>
            <Text style={s.cardCaps}>IT WANTS TO</Text>
            <View style={s.command}>
              <Text style={s.commandText} selectable>
                {ask ? ask.question : 'Open the agent session to see what it asks'}
              </Text>
            </View>
            {ask && ask.context.length ? <Text style={s.context}>{ask.context.join('\n')}</Text> : null}
            <Text style={s.tags}>{`${label(bot.agent)}  ${bot.folder}`}</Text>
          </View>
          <View style={s.answers}>
            <Button kind="primary" big text="Approve" onPress={() => answer('approveBot')} />
            <Button kind="ghost" big text="Deny" onPress={() => answer('denyBot')} />
          </View>
          {typeof bot.waiting === 'number' ? <AgentLinkCenter id={bot.waiting} onAgent={onAgent} /> : null}
        </>
      ) : (
        <Text style={s.empty}>Nothing is waiting for you from this bot.</Text>
      )}
    </View>
  );
}

function AgentLinkCenter({ id, onAgent }: { id: number; onAgent: (id: number) => void }) {
  const s = useStyles(styles);
  const t = useTheme();
  return (
    <Press style={s.link} label="open agent session" onPress={() => onAgent(id)}>
      <Text style={s.linkText}>Open agent session</Text>
      <Icon name="chevron" size={16} color={t.accent} />
    </Press>
  );
}

function Bubble({ bot, message, now }: { bot: BotView; message: BotMessage; now: number }) {
  const s = useStyles(styles);
  if (message.author === 'user') {
    return (
      <View style={s.mine}>
        <Text style={s.mineText}>{message.text}</Text>
      </View>
    );
  }
  const failed = message.status === 'failed';
  return (
    <View style={s.theirs}>
      <Face bot={bot} size={CHAT_MARK} now={now} />
      <View style={s.theirsBody}>
        <View style={s.theirsHead}>
          <Text style={[s.theirsName, { color: nameColor(bot) }]}>{bot.name}</Text>
          <Text style={s.theirsAt}>{whenText(message.at, now)}</Text>
        </View>
        {message.status === 'thinking' ? <Text style={s.thinking}>Thinking…</Text> : <Text style={[s.theirsText, failed && s.failed]}>{message.text}</Text>}
      </View>
    </View>
  );
}

function Chat({ feed, bot, now, ask }: { feed: BotsFeed; bot: BotView; now: number; ask: Asked | undefined }) {
  const s = useStyles(styles);
  const t = useTheme();
  const insets = useSafeAreaInsets();
  const keyboard = useKeyboard();
  const { chat, sending } = useStore(feed.store);
  const [text, setText] = useState('');
  const { list, follow, scrolled } = useFollow<BotMessage>();
  const busy = sending || thinkingIn(chat);
  const ready = canSay(chat, sending, text);
  const send = () => {
    if (feed.say(text)) setText('');
  };
  const waiting = bot.waiting !== null && bot.waiting !== undefined;
  const foot = (
    <View style={{ gap: 12 }}>
      {sending ? <Text style={s.thinking}>{`${bot.name} is thinking…`}</Text> : null}
      {waiting ? (
        <View style={[s.card, { marginHorizontal: 0 }]}>
          <Text style={s.cardHead}>{ask ? `Wants to: ${ask.question}` : 'Waiting for your approval'}</Text>
          <View style={s.actions}>
            <View style={s.grow}>
              <Button kind="primary" text="Approve" onPress={() => feed.act('approveBot', bot.id)} />
            </View>
            <View style={s.grow}>
              <Button kind="ghost" text="Deny" onPress={() => feed.act('denyBot', bot.id)} />
            </View>
          </View>
        </View>
      ) : null}
    </View>
  );
  return (
    <View style={{ flex: 1, paddingBottom: keyboard ? keyboard : insets.bottom }}>
      <View style={[s.chatTop, { paddingTop: insets.top + 8 }]}>
        <Round icon="back" label="back" onPress={() => feed.back()} />
        <Face bot={bot} size={BIG_MARK} now={now} />
        <View style={s.chatWho}>
          <Text style={[s.chatName, { color: nameColor(bot) }]} numberOfLines={1}>
            {bot.name}
          </Text>
          <Text style={s.sub} numberOfLines={1}>{`${autonomyText(bot)} · ${money(bot.spentToday)}${bot.dailyCap ? `/${money(bot.dailyCap)}` : ''}`}</Text>
        </View>
        <Press style={s.pill} label="history" onPress={() => feed.show('history')}>
          <Text style={s.pillText}>History</Text>
        </Press>
      </View>
      <FlatList
        ref={list}
        style={s.list}
        contentContainerStyle={s.listContent}
        data={chat || []}
        keyExtractor={(message, at) => `${message.id}-${at}`}
        renderItem={({ item }) => <Bubble bot={bot} message={item} now={now} />}
        ListFooterComponent={foot}
        ListEmptyComponent={chat ? <Text style={s.empty}>{`Say something to ${bot.name}.`}</Text> : <Text style={s.empty}>Reading the chat…</Text>}
        onContentSizeChange={follow}
        onLayout={() => follow()}
        onScroll={scrolled}
        scrollEventThrottle={64}
        keyboardShouldPersistTaps="handled"
      />
      <View style={s.composer}>
        <TextInput
          style={s.input}
          value={text}
          onChangeText={setText}
          placeholder={`Message ${bot.name}`}
          placeholderTextColor={t.textFaint}
          multiline
          maxLength={MAX_SAY_CHARS}
          editable={!busy}
          accessibilityLabel={`Message ${bot.name}`}
        />
        <Press style={[s.send, !ready && s.sendOff]} label="send" disabled={!ready} onPress={send}>
          <Icon name="send" size={18} color={ready ? t.accentInk : t.textFaint} />
        </Press>
      </View>
    </View>
  );
}

export function Bots({ feed, host, previews, now, onAgent, folders, agent }: Props) {
  const { screen, bots, selected, detail, groups, selectedGroup, groupDetail } = useStore(feed.store);
  const group = (groupDetail && groupDetail.id === selectedGroup ? groupDetail : null) || (groups || []).find(item => item.id === selectedGroup) || null;
  if (screen === 'templates') return <Templates feed={feed} host={host} folders={folders} agent={agent} />;
  if (screen === 'group' && group) return <GroupChat feed={feed} group={group} now={now} />;
  const bot = (detail && detail.id === selected ? detail : null) || (bots || []).find(item => item.id === selected) || null;
  const ask = bot && bot.waiting !== null && bot.waiting !== undefined ? previews.get(bot.waiting) : undefined;
  if (screen === 'history' && bot) return <History feed={feed} bot={bot} now={now} onAgent={onAgent} />;
  if (screen === 'approval' && bot) return <Approval feed={feed} bot={bot} now={now} ask={ask} onAgent={onAgent} />;
  if (screen === 'chat' && bot) return <Chat feed={feed} bot={bot} now={now} ask={ask} />;
  return <List feed={feed} host={host} previews={previews} now={now} />;
}
