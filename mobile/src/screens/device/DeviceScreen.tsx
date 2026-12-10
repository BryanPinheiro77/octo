import { useEffect, useMemo, useRef, useState } from 'react';
import { BackHandler, ScrollView, StyleSheet, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { Device } from '../../core/devices';
import { changeDevice, findDevice } from '../../core/devices';
import { BotsFeed, botsCapable, recentFolders } from '../../core/bots';
import { ConnectorsFeed, connectorsCapable } from '../../core/connectors';
import { openFile } from '../../core/files';
import { buzz } from '../../core/haptics';
import type { DeviceLink } from '../../core/link';
import { watching } from '../../core/nav';
import { gateOf, octoCapable } from '../../core/octo';
import type { Layout } from '../../core/settings';
import { changeSettings, settings } from '../../core/settings';
import { entryText, SpendFeed } from '../../core/spend';
import { useSelect, useStore } from '../../core/store';
import { inView } from '../../core/views';
import { Workspace } from '../../core/workspace';
import { openAgentMenu } from '../../sheets/AgentMenu';
import { openAppearance } from '../../sheets/Appearance';
import { openAttach } from '../../sheets/Attach';
import { openDiff } from '../../sheets/Diff';
import { openOctoSettings } from '../../sheets/OctoSettings';
import { openProfiles } from '../../sheets/Profiles';
import { openPrompt } from '../../sheets/Prompt';
import { openUsage } from '../../sheets/Usage';
import { openWhere } from '../../sheets/Where';
import { openWho } from '../../sheets/Who';
import { useKeyboard } from '../../ui/keyboard';
import { Rise } from '../../ui/Rise';
import { toast } from '../../ui/Toast';
import type { PairKind } from '../Pair';
import { Pair } from '../Pair';
import { AgentList, Skeleton } from './AgentList';
import { Lost, Needs, Offline } from './Alerts';
import { Approval, Keys } from './Approval';
import { Board } from './Board';
import { Bots, BotsEntry } from './Bots';
import { Chat } from './Chat';
import type { ComposerHandle } from './Composer';
import { Composer } from './Composer';
import { Connectors, ConnectorsEntry } from './Connectors';
import type { DeviceScope } from './context';
import { DeviceContext } from './context';
import { Header } from './Header';
import { Octo, OctoEntry } from './Octo';
import { Rings } from './Rings';
import { Sessions } from './Sessions';
import { Spend } from './Spend';
import { Chips, Terminal } from './Terminal';
import { ViewChips, ViewEmpty } from './ViewChips';
import { Viewbar } from './Viewbar';

type Props = {
  device: Device;
  link: DeviceLink;
  agent?: number;
  at?: number;
  onBack: () => void;
  onMenu: () => void;
  onPaired: (device: Device) => void;
};

const DOCK_ROOM = 160;
const VIEW_FROM = 8;
const OFFLINE_OPACITY = 0.4;
const STOPPED: Partial<Record<string, PairKind>> = { unpaired: 'unpaired', replaced: 'replaced', outdated: 'outdated' };
const NO_PREFS = { who: null, worktree: false, bypass: false };

const styles = StyleSheet.create({
  view: { flex: 1 },
  main: { flex: 1, minHeight: 0 },
  dimmed: { opacity: OFFLINE_OPACITY },
});

export function DeviceScreen({ device, link, agent: wanted, at, onBack, onMenu, onPaired }: Props) {
  const insets = useSafeAreaInsets();
  const keyboard = useKeyboard();
  const composer = useRef<ComposerHandle>(null);
  const scopeRef = useRef<DeviceScope | null>(null);
  const [spending, setSpending] = useState(false);

  const workspace = useMemo(
    () =>
      new Workspace(link, {
        toast: (text, tone, ask) => toast(text, tone, ask),
        buzz,
        diff: message => {
          if (scopeRef.current) openDiff(scopeRef.current, message);
        },
        prefs: () => findDevice(device.id)?.prefs || NO_PREFS,
        reduced: () => settings.get().reduced,
        open: openFile,
      }),
    [link, device.id],
  );
  useEffect(() => () => workspace.dispose(), [workspace]);

  const spend = useMemo(() => new SpendFeed(link), [link]);
  useEffect(() => () => spend.dispose(), [spend]);

  const bots = useMemo(() => new BotsFeed(link), [link]);
  useEffect(() => () => bots.dispose(), [bots]);

  const connectors = useMemo(() => new ConnectorsFeed(link), [link]);
  useEffect(() => () => connectors.dispose(), [connectors]);

  const scope = useMemo<DeviceScope>(() => ({ device, link, workspace }), [device, link, workspace]);
  const chat = useStore(workspace.chat);
  scopeRef.current = scope;

  const state = useStore(workspace.store);
  const { phase, overview, usage } = useStore(link.store);
  const layout = useStore(settings).layout;
  const octoReady = useSelect(workspace.octo.view, view => Boolean(view && gateOf(view) === 'ready'));
  const month = useSelect(spend.store, state => state.month);
  const botsShown = useSelect(bots.store, state => state.screen !== null);
  const connectorsShown = useSelect(connectors.store, state => state.open);

  useEffect(() => {
    if (wanted !== undefined) workspace.openAgent(wanted);
  }, [workspace, wanted, at]);

  useEffect(() => {
    watching.set({ device: device.id, agent: state.view === 'agent' ? state.agent : null });
  }, [device.id, state.view, state.agent]);
  useEffect(() => () => watching.set(null), []);

  useEffect(() => {
    if (phase === 'live') {
      spend.prefetch();
      bots.prefetch();
      connectors.prefetch();
    }
  }, [spend, bots, connectors, phase]);

  useEffect(() => {
    if (!spending) return undefined;
    spend.open();
    return () => spend.close();
  }, [spend, spending]);

  useEffect(() => {
    const back = BackHandler.addEventListener('hardwareBackPress', () => {
      const shown = workspace.store.get().view;
      if (botsShown) bots.back();
      else if (connectorsShown) connectors.close();
      else if (spending) setSpending(false);
      else if (shown === 'agent') workspace.leaveAgent();
      else if (shown === 'octo') workspace.leaveOcto();
      else onBack();
      return true;
    });
    return () => back.remove();
  }, [workspace, onBack, spending, bots, botsShown, connectors, connectorsShown]);

  const stopped = STOPPED[phase];
  if (stopped) return <Pair kind={stopped} replace={device.id} onBack={onBack} onPaired={onPaired} onRetry={() => link.retryNow()} />;

  if (botsShown) {
    const openAgent = (id: number) => {
      bots.close();
      workspace.openAgent(id);
    };
    return <Bots feed={bots} host={overview ? overview.host : device.name} previews={state.previews} now={link.now()} onAgent={openAgent} folders={recentFolders(workspace.agents())} agent={workspace.currentWho()} />;
  }

  if (connectorsShown) return <Connectors feed={connectors} host={overview ? overview.host : device.name} />;

  if (spending) return <Spend feed={spend} host={overview ? overview.host : device.name} onBack={() => setSpending(false)} />;

  const setLayout = (mode: Layout) => {
    if (mode === layout) return;
    changeSettings({ layout: mode });
    workspace.replay();
  };
  const setPrefs = (part: Partial<Device['prefs']>) => {
    const current = findDevice(device.id);
    if (current) changeDevice(device.id, { prefs: { ...current.prefs, ...part } });
  };
  const toggleWorktree = () => {
    const on = !device.prefs.worktree;
    setPrefs({ worktree: on });
    toast(on ? 'New agents get their own git worktree' : 'New agents run directly in the folder', 'info', { mark: { text: '⎇', tile: 'idle' } });
  };
  const toggleBypass = () => {
    const on = !device.prefs.bypass;
    setPrefs({ bypass: on });
    if (on) toast('Bypass on: new agents skip every permission check', 'warn', { mark: { text: '⚡', tile: 'working' } });
    else toast('New agents ask before running tools', 'info');
  };
  const newSession = () => openPrompt('New session', 'name', '', name => workspace.newSession(name));
  const openSettings = () => openAppearance({ paired: { name: overview ? overview.host : device.name, open: onMenu }, onLayout: () => workspace.replay() });

  const list = workspace.inSession();
  const views = (overview && overview.views) || [];
  const chosen = views.find(view => view.id === state.savedView) || null;
  const shown = chosen ? inView(list, chosen, usage, workspace.agents()) : list;
  const now = link.now();
  const agent = state.view === 'agent' ? workspace.findAgent(state.agent) : null;
  const dimmed = phase === 'offline' ? styles.dimmed : null;
  const talks = Boolean(chat && chat.session && chat.blocks.length);
  const raw = state.raw || !talks;
  const composing = state.view !== 'octo' || (state.tab === 'chat' && octoReady);

  return (
    <DeviceContext.Provider value={scope}>
      <View style={[styles.view, { paddingBottom: keyboard }]}>
        <Header onBack={onBack} onSettings={openSettings} onMenu={() => openAgentMenu(scope)} onOcto={() => openOctoSettings(scope)} />
        {state.view === 'agent' ? (
          <Rise key="agent" replay={state.agent || 0} from={VIEW_FROM} shrink={1} style={styles.main}>
            <Chips agent={agent} raw={raw} onRaw={talks ? () => workspace.showRaw(!state.raw) : undefined} />
            <View style={styles.main}>
              {raw ? null : <Chat blocks={chat ? chat.blocks : []} agent={agent} />}
              <Terminal agent={agent} hidden={!raw} />
            </View>
            {state.approval ? <Approval asking={state.approval} agent={agent} /> : raw ? <Keys /> : null}
          </Rise>
        ) : state.view === 'octo' ? (
          <Rise key="octo" from={VIEW_FROM} shrink={1} style={[styles.main, { paddingBottom: composing || keyboard ? 0 : insets.bottom }]}>
            {phase === 'offline' ? <Offline onRetry={() => link.retryNow()} /> : null}
            <View style={[styles.main, dimmed]} pointerEvents={phase === 'offline' ? 'none' : 'auto'}>
              <Octo />
            </View>
          </Rise>
        ) : (
          <Rise key="overview" from={VIEW_FROM} shrink={1} style={styles.main}>
            <ScrollView contentContainerStyle={{ paddingBottom: (keyboard ? 0 : insets.bottom) + DOCK_ROOM }} keyboardShouldPersistTaps="handled" showsVerticalScrollIndicator={false}>
              {overview ? (
                <>
                  <Sessions overview={overview} filter={state.filter} onPick={name => workspace.pickSession(name)} onNew={newSession} />
                  {views.length ? <ViewChips views={views} overview={overview} session={state.filter} usage={usage} chosen={state.savedView} onPick={id => workspace.pickView(id)} /> : null}
                  {phase === 'offline' ? <Offline onRetry={() => link.retryNow()} /> : null}
                  <Lost agents={list} now={now} onRecover={() => workspace.send({ type: 'recover', session: state.filter || '' })} />
                  <View style={dimmed}>
                    <Needs agents={list} previews={state.previews} now={now} />
                    {octoCapable(link.version) ? <OctoEntry /> : null}
                    {botsCapable(link.version) ? <BotsEntry feed={bots} /> : null}
                    {connectorsCapable(link.version) ? <ConnectorsEntry feed={connectors} /> : null}
                    <Rings entries={usage || []} now={now} spending={spend.capable() ? { text: entryText(month), onOpen: () => setSpending(true) } : undefined} onOpen={() => openUsage(link)} />
                    <Viewbar layout={layout} agents={list} onLayout={setLayout} />
                    {chosen && list.length && !shown.length ? (
                      <ViewEmpty name={chosen.name} />
                    ) : layout === 'board' && shown.length ? (
                      <Board agents={shown} now={now} entered={state.entered} />
                    ) : (
                      <AgentList agents={shown} now={now} entered={state.entered} session={state.filter || ''} onStarter={text => composer.current?.fill(text)} />
                    )}
                  </View>
                </>
              ) : (
                <Skeleton />
              )}
            </ScrollView>
          </Rise>
        )}
        {composing ? <Composer ref={composer} onProfile={() => openProfiles(scope)} onWho={() => openWho(scope)} onWhere={() => openWhere(scope)} onWorktree={toggleWorktree} onBypass={toggleBypass} onAttach={() => openAttach(scope)} /> : null}
      </View>
    </DeviceContext.Provider>
  );
}
