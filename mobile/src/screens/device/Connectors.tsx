import { Linking, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { SvgXml } from 'react-native-svg';

import type { Ask } from '../../core/agents';
import type { ConnectorsFeed, TestResult } from '../../core/connectors';
import { connectorMark, connectorState, entryLine, hostOf, markColor, needsLogin, PLUG_XML, statusText, testText, workingCount } from '../../core/connectors';
import type { ConnectionView } from '../../core/protocol';
import { useSelect, useStore } from '../../core/store';
import { openConfirm } from '../../sheets/Confirm';
import { Switch } from '../../sheets/Appearance';
import { mix } from '../../theme/color';
import { useStyles } from '../../theme/styles';
import { useTheme } from '../../theme/ThemeContext';
import type { Theme } from '../../theme/tokens';
import { CAPS, mono, sans, TIGHT, tracking } from '../../theme/type';
import { Round } from '../../ui/atoms';
import { Note } from '../../ui/Option';
import { Press } from '../../ui/Press';
import { toast } from '../../ui/Toast';

type Props = {
  feed: ConnectorsFeed;
  host: string;
};

const TILE = 40;
const GLYPH = 22;
const ENTRY_GLYPH = 18;
const OFF_OPACITY = 0.5;

const styles = (t: Theme) =>
  StyleSheet.create({
    top: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 18, paddingBottom: 8 },
    who: { flex: 1, minWidth: 0, gap: 2 },
    title: { ...sans(24, 800, 26), ...tracking(24, TIGHT), color: t.text },
    sub: { ...mono(11, 400, 14), color: t.textFaint },
    caps: { ...mono(11, 400, 14), ...tracking(11, CAPS), color: t.textFaint },
    head: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', marginHorizontal: 18, marginTop: 14, height: 22, borderBottomWidth: 1, borderBottomColor: t.border },
    banner: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 18, marginTop: 12, paddingVertical: 12, paddingHorizontal: 14, borderRadius: 12, backgroundColor: mix(t.waiting, 8), borderWidth: 1, borderColor: t.waiting },
    bannerMark: { ...mono(14, 700, 16), color: t.waiting },
    bannerText: { flex: 1, minWidth: 0, gap: 2 },
    bannerTitle: { ...sans(14, 700, 18), color: t.text },
    bannerSub: { ...mono(11, 400, 14), color: t.textMuted },
    bannerGo: { ...sans(13, 700, 16), color: t.waiting },
    row: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 18, paddingVertical: 13, borderBottomWidth: 1, borderBottomColor: t.border },
    tile: { width: TILE, height: TILE, borderRadius: 10, alignItems: 'center', justifyContent: 'center', flexShrink: 0, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.borderStrong },
    letter: { ...sans(18, 800, 22) },
    rowText: { flex: 1, minWidth: 0, gap: 4 },
    rowName: { ...sans(17, 700, 20), color: t.text },
    rowOff: { color: t.textMuted },
    rowHost: { ...mono(11, 400, 14), color: t.textFaint },
    rowStatus: { ...sans(13, 400, 16), color: t.textMuted },
    rowTest: { ...mono(11, 400, 14) },
    actions: { flexDirection: 'row', gap: 18 },
    action: { paddingVertical: 6 },
    actionText: { ...sans(13, 700, 16), color: t.link },
    actionDanger: { ...sans(13, 700, 16), color: t.lost },
    switchOff: { opacity: OFF_OPACITY },
    card: { flexDirection: 'row', alignItems: 'flex-start', gap: 12, marginHorizontal: 18, marginTop: 18, padding: 14, borderRadius: 12, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    cardBody: { flex: 1, minWidth: 0, gap: 6 },
    cardTitle: { ...sans(14, 700, 18), color: t.text },
    cardText: { ...sans(13, 400, 18), color: t.textMuted },
    cardLink: { alignSelf: 'flex-start', paddingVertical: 4 },
    cardLinkText: { ...sans(13, 700, 16), color: t.link },
    empty: { ...sans(15, 400, 20), color: t.textMuted, paddingHorizontal: 18, paddingTop: 12 },
    state: { alignItems: 'flex-start', gap: 14, paddingHorizontal: 18, paddingTop: 24 },
    muted: { ...sans(14, 400, 18), color: t.textMuted },
    retry: { paddingVertical: 8, paddingHorizontal: 16, borderRadius: 12, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.border },
    retryText: { ...sans(14, 600, 18), color: t.text },
    entry: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 18, marginBottom: 12, paddingVertical: 12, paddingRight: 12, paddingLeft: 14, borderRadius: 18, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    entryWaiting: { backgroundColor: mix(t.waiting, 6, t.surface), borderColor: mix(t.waiting, 32) },
    entryHeld: { backgroundColor: t.surfaceRaised },
    entryMark: { width: 30, height: 30, borderRadius: 9, alignItems: 'center', justifyContent: 'center', backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.borderStrong },
    entryBody: { flex: 1, minWidth: 0 },
    entryTitle: { ...sans(16, 700, 20), color: t.text },
    entrySub: { ...mono(12, 400, 16), color: t.textMuted },
    chevron: { ...sans(18), color: t.textFaint, flexShrink: 0 },
  });

const FAILED_LINK = 'Could not open the link';

function openLink(url: string): void {
  Linking.openURL(url).catch(() => toast(FAILED_LINK, 'warn'));
}

export function disconnectAsk(connection: Pick<ConnectionView, 'name'>): Ask {
  return { title: `Disconnect ${connection.name}?`, text: 'Bots stop using it and its saved login is removed from the keychain of your computer.', action: 'Disconnect' };
}

export function ConnectorsEntry({ feed }: { feed: ConnectorsFeed }) {
  const s = useStyles(styles);
  const t = useTheme();
  const line = useSelect(feed.store, state => entryLine(state.connections));
  const needs = useSelect(feed.store, state => needsLogin(state.connections).length);
  return (
    <Press style={[s.entry, needs > 0 && s.entryWaiting]} held={s.entryHeld} label={needs ? `Connectors, ${needs} need login` : 'Connectors'} onPress={() => feed.open()}>
      <View style={s.entryMark}>
        <SvgXml xml={PLUG_XML} width={ENTRY_GLYPH} height={ENTRY_GLYPH} color={t.text} />
      </View>
      <View style={s.entryBody}>
        <Text style={s.entryTitle}>Connectors</Text>
        <Text style={s.entrySub} numberOfLines={1}>
          {line}
        </Text>
      </View>
      <Text style={s.chevron}>›</Text>
    </Press>
  );
}

function Tile({ connection }: { connection: ConnectionView }) {
  const s = useStyles(styles);
  const t = useTheme();
  const mark = connectorMark(connection.id, connection.name);
  const color = markColor(mark, t.light, t.text, t.textMuted);
  return (
    <View style={s.tile}>
      {mark.kind === 'letter' ? <Text style={[s.letter, { color }]}>{mark.text}</Text> : <SvgXml xml={mark.xml} width={GLYPH} height={GLYPH} color={color} />}
    </View>
  );
}

function Row({ connection, test, feed }: { connection: ConnectionView; test: TestResult | undefined; feed: ConnectorsFeed }) {
  const s = useStyles(styles);
  const t = useTheme();
  const state = connectorState(connection);
  const lines = { working: `✓ ${statusText(connection)}`, needsLogin: `! ${statusText(connection)}`, off: statusText(connection) };
  const tone = { working: t.textMuted, needsLogin: t.waiting, off: t.textFaint }[state];
  const testTone = test && test.state === 'failed' ? t.lost : t.done;
  return (
    <View style={s.row}>
      <Tile connection={connection} />
      <View style={s.rowText}>
        <Text style={[s.rowName, state !== 'working' && s.rowOff]} numberOfLines={1}>
          {connection.name}
        </Text>
        <Text style={s.rowHost} numberOfLines={1}>
          {hostOf(connection.url)}
        </Text>
        <Text style={[s.rowStatus, { color: tone }]} numberOfLines={1}>
          {lines[state]}
        </Text>
        {test ? (
          <Text style={[s.rowTest, { color: test.state === 'testing' ? t.textMuted : testTone }]} numberOfLines={2}>
            {testText(test)}
          </Text>
        ) : null}
        <View style={s.actions}>
          {state === 'working' ? (
            <Press style={s.action} label={`test ${connection.name}`} onPress={() => feed.test(connection.id)}>
              <Text style={s.actionText}>Test</Text>
            </Press>
          ) : null}
          <Press style={s.action} label={`disconnect ${connection.name}`} onPress={() => openConfirm(disconnectAsk(connection), () => feed.disconnect(connection.id))}>
            <Text style={s.actionDanger}>Disconnect</Text>
          </Press>
        </View>
      </View>
      <View style={state === 'needsLogin' ? s.switchOff : undefined} pointerEvents={state === 'needsLogin' ? 'none' : 'auto'}>
        <Switch on={state === 'working'} flip={() => feed.toggle(connection.id, state !== 'working')} label={state === 'working' ? `turn off ${connection.name}` : `turn on ${connection.name}`} />
      </View>
    </View>
  );
}

function LoginAction({ feed, id, style }: { feed: ConnectorsFeed; id: string; style: object }) {
  const { login, connecting } = useStore(feed.store);
  if (login && login.id === id) {
    return (
      <Press label="open link" onPress={() => openLink(login.url)}>
        <Text style={style}>Open link</Text>
      </Press>
    );
  }
  if (connecting === id) return <Text style={style}>Waiting…</Text>;
  return (
    <Press label="get link" onPress={() => feed.connect(id)}>
      <Text style={style}>Get link</Text>
    </Press>
  );
}

function Banner({ feed, connection }: { feed: ConnectorsFeed; connection: ConnectionView }) {
  const s = useStyles(styles);
  return (
    <View style={s.banner}>
      <Text style={s.bannerMark}>!</Text>
      <View style={s.bannerText}>
        <Text style={s.bannerTitle} numberOfLines={1}>{`${connection.name} needs login`}</Text>
        <Text style={s.bannerSub} numberOfLines={1}>
          sign in again on your computer
        </Text>
      </View>
      <LoginAction feed={feed} id={connection.id} style={s.bannerGo} />
    </View>
  );
}

function Card({ feed }: { feed: ConnectorsFeed }) {
  const s = useStyles(styles);
  const t = useTheme();
  const login = useSelect(feed.store, state => state.login);
  return (
    <View style={s.card}>
      <SvgXml xml={PLUG_XML} width={ENTRY_GLYPH} height={ENTRY_GLYPH} color={t.textMuted} />
      <View style={s.cardBody}>
        <Text style={s.cardTitle}>Connect on your computer</Text>
        <Text style={s.cardText}>Signing in to a new app happens in Octo on your computer. If it has no browser, it shows a link: open it here.</Text>
        {login ? (
          <Press style={s.cardLink} label="open link" onPress={() => openLink(login.url)}>
            <Text style={s.cardLinkText}>Open link</Text>
          </Press>
        ) : null}
      </View>
    </View>
  );
}

export function Connectors({ feed, host }: Props) {
  const s = useStyles(styles);
  const insets = useSafeAreaInsets();
  const { status, connections, tests } = useStore(feed.store);
  const waiting = needsLogin(connections);
  const sub = connections ? `${host} · ${workingCount(connections)} on${waiting.length ? ` · ${waiting.length} needs login` : ''}` : host;
  return (
    <View style={{ flex: 1 }}>
      <View style={[s.top, { paddingTop: insets.top + 8 }]}>
        <Round icon="back" label="back" onPress={() => feed.close()} />
        <View style={s.who}>
          <Text style={s.title} numberOfLines={1}>
            Connectors
          </Text>
          <Text style={s.sub} numberOfLines={1}>
            {sub}
          </Text>
        </View>
      </View>
      <ScrollView contentContainerStyle={{ paddingBottom: insets.bottom + 28 }} showsVerticalScrollIndicator={false}>
        {connections ? (
          <>
            {waiting.map(connection => (
              <Banner key={connection.id} feed={feed} connection={connection} />
            ))}
            <View style={s.head}>
              <Text style={s.caps}>YOUR CONNECTORS</Text>
              <Text style={s.caps}>on / off</Text>
            </View>
            {connections.length ? connections.map(connection => <Row key={connection.id} connection={connection} test={tests[connection.id]} feed={feed} />) : <Text style={s.empty}>No apps connected yet. Connect one in Octo on the computer, or with octo connector add.</Text>}
            <Card feed={feed} />
          </>
        ) : status === 'error' ? (
          <View style={s.state}>
            <Note text="Could not read the connectors from your computer" />
            <Press style={s.retry} onPress={() => feed.retry()} label="try again">
              <Text style={s.retryText}>Try again</Text>
            </Press>
          </View>
        ) : (
          <View style={s.state}>
            <Text style={s.muted}>Reading the connectors…</Text>
          </View>
        )}
      </ScrollView>
    </View>
  );
}
