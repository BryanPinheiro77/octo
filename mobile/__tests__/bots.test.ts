import { AppState } from 'react-native';

import type { Heard } from '../src/core/link';
import type { BotDraftBody, BotMessage, BotRun, BotView, BridgeMsg, PhoneMsg, Template } from '../src/core/protocol';
import {
  BOTS_POLL_MS,
  BOTS_REFRESH_MS,
  BOTS_WAIT_MS,
  afterSaveMessages,
  ALL_TEMPLATES,
  botAction,
  botLine,
  botMood,
  BotsFeed,
  botsCapable,
  canDescribe,
  canSay,
  capLine,
  checkLine,
  costText,
  DESCRIBE_NOTE,
  draftFromSentenceMessage,
  draftFromTemplateMessage,
  DRAFT_WAIT_MS,
  durationText,
  filterTemplates,
  INSTALL_NOTE,
  entryLine,
  MAX_SAY_CHARS,
  nameColor,
  needsApproval,
  readBot,
  readBots,
  readDraft,
  readTemplates,
  recentFolders,
  templateLine,
  draftLine,
  isDraftProblem,
  readChat,
  readTelegram,
  runCounts,
  runLine,
  SAY_WAIT_MS,
  sayMessage,
  scheduleLine,
  spentTotal,
  startedBy,
  telegramChange,
  telegramLine,
  thinkingIn,
  triggerText,
  webhookLine,
  webhookOffMessage,
  whenText,
} from '../src/core/bots';
import { colorOf } from '../src/core/mascot';

declare const __dirname: string;

const MIN = 60_000;
const NOW = new Date(2026, 11, 9, 12, 0).getTime();

function run(extra: Partial<BotRun> = {}): BotRun {
  return { at: NOW - 30 * MIN, result: 'done', note: '', summary: '', unpriced: false, ...extra };
}

function bot(extra: Partial<BotView> = {}): BotView {
  return {
    id: 2,
    name: 'Nightly',
    instructions: 'update deps',
    agent: 'claude',
    folder: '/w',
    autonomy: 'askBefore',
    effectiveAutonomy: 'askBefore',
    triggers: { manual: true, schedules: [] },
    spentToday: 0,
    enabled: true,
    running: false,
    history: [],
    ...extra,
  };
}

function message(extra: Partial<BotMessage> = {}): BotMessage {
  return { id: 1, at: NOW, author: 'bot', text: 'hi', status: 'done', ...extra };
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

function viewOf(view: BotView): BridgeMsg {
  return { type: 'bot', ...view };
}

describe('the version gate of the bots', () => {
  it('opens from 0.2.63 and hides the entry for an older or unknown desktop', () => {
    expect(botsCapable('0.2.63')).toBe(true);
    expect(botsCapable('0.3.0')).toBe(true);
    expect(botsCapable('0.2.62')).toBe(false);
    expect(botsCapable(null)).toBe(false);
  });
});

describe('the messages and replies of the bots', () => {
  it('builds the actions and the chat message the desktop reads', () => {
    expect(botAction('approveBot', 2)).toEqual({ type: 'approveBot', id: 2 });
    expect(botAction('denyBot', 2)).toEqual({ type: 'denyBot', id: 2 });
    expect(botAction('runBot', 2)).toEqual({ type: 'runBot', id: 2 });
    expect(botAction('pauseBot', 2)).toEqual({ type: 'pauseBot', id: 2 });
    expect(botAction('resumeBot', 2)).toEqual({ type: 'resumeBot', id: 2 });
    expect(sayMessage(2, '  hello  ')).toEqual({ type: 'botSay', id: 2, text: 'hello' });
  });

  it('reads only well formed replies', () => {
    expect(readBots({ type: 'bots', bots: [bot()] })).toHaveLength(1);
    expect(readBots({ type: 'bots' } as unknown as BridgeMsg)).toBeNull();
    expect(readBot(viewOf(bot()))).toEqual(bot());
    expect(readBot({ type: 'bot', id: 2 } as unknown as BridgeMsg)).toBeNull();
    expect(readChat({ type: 'botChat', id: 2, messages: [message()] })).toEqual({ id: 2, messages: [message()] });
    expect(readChat({ type: 'botChat', id: 2 } as unknown as BridgeMsg)).toBeNull();
    expect(readBots({ type: 'notice', text: 'x', tone: 'info' })).toBeNull();
  });
});

describe('the mood of a bot', () => {
  it('follows running, waiting, failed, paused, responded and idle in that order', () => {
    expect(botMood(bot({ running: true, waiting: 5, last: run({ result: 'failed' }) }), NOW)).toBe('working');
    expect(botMood(bot({ waiting: 5, last: run({ result: 'failed' }) }), NOW)).toBe('waiting');
    expect(botMood(bot({ last: run({ result: 'testsFailed' }), enabled: false }), NOW)).toBe('failed');
    expect(botMood(bot({ enabled: false, last: run() }), NOW)).toBe('asleep');
    expect(botMood(bot({ pausedUntil: NOW + MIN, last: run() }), NOW)).toBe('asleep');
    expect(botMood(bot({ pausedUntil: NOW - MIN, last: run({ at: NOW - 3 * 60 * MIN }) }), NOW)).toBe('idle');
    expect(botMood(bot({ last: run({ at: NOW - 5 * MIN }) }), NOW)).toBe('responded');
    expect(botMood(bot({ last: run() }), NOW)).toBe('idle');
    expect(botMood(bot({ last: run({ result: 'passed', ended: NOW - MIN }) }), NOW)).toBe('responded');
    expect(botMood(bot({ last: run({ at: NOW - 3 * 60 * MIN }) }), NOW)).toBe('idle');
    expect(botMood(bot(), NOW)).toBe('idle');
  });

  it('colors the name like the mascot', () => {
    expect(nameColor(bot({ avatarColor: '#123abc' }))).toBe('#123abc');
    expect(nameColor(bot({ avatarSeed: 'abc123' }))).toBe(colorOf('abc123'));
    expect(nameColor(bot())).toBe(colorOf('bot-2'));
  });
});

describe('the words of the bots', () => {
  it('formats durations and costs', () => {
    expect(durationText(14_000)).toBe('14s');
    expect(durationText(134_000)).toBe('2m 14s');
    expect(durationText(1_200_000)).toBe('20m 00s');
    expect(durationText(3_900_000)).toBe('1h 05m');
    expect(durationText(null)).toBe('0s');
    expect(costText({ cost: 140_000, unpriced: false })).toBe('$0.14');
    expect(costText({ cost: null, unpriced: false })).toBe('$0.00');
    expect(costText({ cost: null, unpriced: true })).toBe('no price');
    expect(capLine(bot({ spentToday: 140_000, dailyCap: 5_000_000 }))).toBe('$0.14 of $5.00 today');
    expect(capLine(bot())).toBeNull();
  });

  it('says when a run happened', () => {
    expect(whenText(new Date(2026, 11, 9, 9, 5).getTime(), NOW)).toBe('Today 09:05');
    expect(whenText(new Date(2026, 11, 8, 18, 30).getTime(), NOW)).toBe('Yesterday 18:30');
    expect(whenText(new Date(2026, 11, 5, 9, 0).getTime(), NOW)).toBe('Sat 09:00');
    expect(whenText(new Date(2026, 10, 20, 9, 0).getTime(), NOW)).toBe('Nov 20');
  });

  it('describes the schedules and the next run', () => {
    const weekdays = { manual: true, schedules: [{ kind: 'weekdays' as const, days: [1, 2, 3, 4, 5], at: 540 }] };
    expect(triggerText(bot({ triggers: weekdays }))).toBe('weekdays 09:00');
    expect(triggerText(bot({ triggers: { manual: true, schedules: [{ kind: 'weekdays', days: [1, 4], at: 450 }] } }))).toBe('Mon, Thu 07:30');
    expect(triggerText(bot({ triggers: { manual: true, schedules: [{ kind: 'daily', at: 120 }, { kind: 'every', hours: 4 }] } }))).toBe('daily 02:00 +1');
    expect(triggerText(bot({ triggers: { manual: true, schedules: [{ kind: 'every', hours: 4 }] } }))).toBe('every 4h');
    expect(triggerText(bot())).toBe('manual only');
    expect(scheduleLine(bot({ triggers: weekdays, nextDue: new Date(2026, 11, 10, 9, 0).getTime() }), NOW)).toBe('weekdays 09:00 · next Thu');
    expect(scheduleLine(bot({ triggers: weekdays, nextDue: new Date(2026, 11, 9, 15, 0).getTime() }), NOW)).toBe('weekdays 09:00 · next 15:00');
    expect(scheduleLine(bot({ nextDue: NOW + MIN }), NOW)).toBe('manual only');
  });

  it('writes the line of a run and of a bot', () => {
    expect(runLine(run({ summary: 'Triaged 14 issues\nmore' }))).toEqual({ mark: '✓', text: 'Triaged 14 issues', tone: 'green' });
    expect(runLine(run({ result: 'failed', note: 'timed out' }))).toEqual({ mark: '×', text: 'Failed: timed out', tone: 'red' });
    expect(runLine(run({ result: 'skippedCap' })).tone).toBe('yellow');
    expect(runLine(run({ result: 'skippedRunning' })).text).toBe('Skipped: still running');
    expect(runLine(run({ result: 'skippedCheck' })).text).toBe('Skipped: nothing new');
    expect(botLine(bot({ waiting: 4, running: true }), NOW).text).toBe('Waiting for your approval');
    expect(botLine(bot({ running: true }), NOW).text).toBe('Running');
    expect(botLine(bot({ pausedUntil: NOW + MIN, dailyCap: 1_000_000 }), NOW).text).toBe('Paused: over the $1.00 daily cap');
    expect(botLine(bot({ enabled: false }), NOW)).toEqual({ mark: '!', text: 'Paused', tone: 'muted' });
    expect(botLine(bot(), NOW).text).toBe('Has not run yet');
    expect(botLine(bot({ last: run({ summary: 'ok' }) }), NOW).text).toBe('ok');
  });

  it('counts the runs, the approvals and the day spend', () => {
    expect(runCounts([run(), run({ result: 'passed' }), run({ result: 'failed' }), run({ result: 'skippedCap' })])).toEqual({ runs: 4, done: 2, failed: 1 });
    const bots = [bot({ id: 1, waiting: 9, spentToday: 100_000 }), bot({ id: 2, spentToday: 250_000 })];
    expect(needsApproval(bots).map(item => item.id)).toEqual([1]);
    expect(needsApproval(null)).toEqual([]);
    expect(spentTotal(bots)).toBe(350_000);
    expect(entryLine(null)).toBe('Agents that work on their own');
    expect(entryLine([])).toBe('No bots yet');
    expect(entryLine([bot()])).toBe('1 bot');
    expect(entryLine(bots)).toBe('1 needs approval');
    expect(entryLine([bot({ waiting: 1 }), bot({ id: 3, waiting: 2 })])).toBe('2 need approval');
  });
});

describe('the chat of a bot', () => {
  it('blocks the send while the bot is thinking, while sending, when empty or too long', () => {
    const idle = [message()];
    const busy = [message({ author: 'user' }), message({ id: 2, status: 'thinking', text: '' })];
    expect(thinkingIn(busy)).toBe(true);
    expect(thinkingIn(idle)).toBe(false);
    expect(thinkingIn(null)).toBe(false);
    expect(canSay(idle, false, 'hello')).toBe(true);
    expect(canSay(null, false, 'hello')).toBe(true);
    expect(canSay(busy, false, 'hello')).toBe(false);
    expect(canSay(idle, true, 'hello')).toBe(false);
    expect(canSay(idle, false, '   ')).toBe(false);
    expect(canSay(idle, false, 'a'.repeat(MAX_SAY_CHARS))).toBe(true);
    expect(canSay(idle, false, 'a'.repeat(MAX_SAY_CHARS + 1))).toBe(false);
  });
});

describe('the feed of the bots', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  it('never asks an old desktop, which would not answer', () => {
    const { source, sent } = fake('0.2.62');
    const feed = new BotsFeed(source);
    feed.prefetch();
    feed.open();
    feed.pick(2, 'chat');
    feed.act('runBot', 2);
    expect(sent).toEqual([{ type: 'runBot', id: 2 }]);
    expect(feed.capable()).toBe(false);
    expect(feed.store.get().screen).toBeNull();
  });

  it('prefetches the list for the entry without opening the screen', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.prefetch();
    expect(sent).toEqual([{ type: 'bots' }]);
    hear({ type: 'bots', bots: [bot({ waiting: 3 })] });
    expect(feed.store.get()).toMatchObject({ screen: null, status: 'ready' });
    expect(needsApproval(feed.store.get().bots)).toHaveLength(1);
  });

  it('opens the list, fails when nothing answers and recovers on retry', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.open();
    expect(sent).toEqual([{ type: 'bots' }, { type: 'groups' }, { type: 'telegram' }]);
    expect(feed.store.get()).toMatchObject({ screen: 'list', status: 'loading' });
    jest.advanceTimersByTime(BOTS_WAIT_MS);
    expect(feed.store.get().status).toBe('error');
    feed.retry();
    expect(feed.store.get().status).toBe('loading');
    hear({ type: 'bots', bots: [bot()] });
    expect(feed.store.get().status).toBe('ready');
    jest.advanceTimersByTime(BOTS_WAIT_MS);
    expect(feed.store.get().status).toBe('ready');
  });

  it('turns an error notice into the error state only while loading', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    hear({ type: 'notice', text: 'x', tone: 'error' });
    expect(feed.store.get().status).toBe('loading');
    feed.open();
    hear({ type: 'notice', text: 'x', tone: 'info' });
    expect(feed.store.get().status).toBe('loading');
    hear({ type: 'notice', text: 'x', tone: 'error' });
    expect(feed.store.get().status).toBe('error');
  });

  it('asks the bot and its chat when one is picked, and ignores the replies of another', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    hear({ type: 'bots', bots: [bot(), bot({ id: 3, name: 'Other' })] });
    feed.pick(2, 'chat');
    expect(sent).toEqual([{ type: 'bots' }, { type: 'bot', id: 2 }, { type: 'botChat', id: 2, limit: 50 }]);
    hear(viewOf(bot({ spentToday: 5 })));
    expect(feed.store.get().detail?.spentToday).toBe(5);
    hear(viewOf(bot({ id: 3, name: 'Other', spentToday: 9 })));
    expect(feed.store.get().detail?.id).toBe(2);
    expect(feed.store.get().bots?.find(item => item.id === 3)?.spentToday).toBe(9);
    hear({ type: 'botChat', id: 3, messages: [message({ text: 'stale' })] });
    expect(feed.store.get().chat).toBeNull();
    hear({ type: 'botChat', id: 2, messages: [message({ text: 'fresh' })] });
    expect(feed.store.get().chat?.[0].text).toBe('fresh');
  });

  it('sends approve and deny with the id and refreshes soon after', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'approval');
    sent.length = 0;
    feed.act('approveBot', 2);
    feed.act('denyBot', 2);
    expect(sent).toEqual([{ type: 'approveBot', id: 2 }, { type: 'denyBot', id: 2 }]);
    jest.advanceTimersByTime(BOTS_REFRESH_MS);
    expect(sent.slice(2)).toEqual([{ type: 'bots' }, { type: 'bot', id: 2 }]);
  });

  it('sends a message once, shows it at once and stays blocked until the bot answers', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'chat');
    hear({ type: 'botChat', id: 2, messages: [message()] });
    sent.length = 0;
    expect(feed.say('  ')).toBe(false);
    expect(feed.say(' hello ')).toBe(true);
    expect(sent).toEqual([{ type: 'botSay', id: 2, text: 'hello' }]);
    expect(feed.store.get().sending).toBe(true);
    expect(feed.store.get().chat?.map(item => item.text)).toEqual(['hi', 'hello']);
    expect(feed.say('again')).toBe(false);
    expect(sent).toHaveLength(1);
    hear({ type: 'botChat', id: 2, messages: [message(), message({ id: 2, author: 'user', text: 'hello' }), message({ id: 3, text: 'answer' })] });
    expect(feed.store.get().sending).toBe(false);
    expect(feed.say('again')).toBe(true);
  });

  it('keeps the input blocked while the chat has a thinking message and frees it after the wait', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'chat');
    hear({ type: 'botChat', id: 2, messages: [message({ id: 2, status: 'thinking', text: '' })] });
    expect(feed.say('hello')).toBe(false);
    hear({ type: 'botChat', id: 2, messages: [message()] });
    expect(feed.say('hello')).toBe(true);
    jest.advanceTimersByTime(SAY_WAIT_MS);
    expect(feed.store.get().sending).toBe(false);
  });

  it('frees the input and reloads the chat when the desktop refuses the message', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'chat');
    hear({ type: 'bots', bots: [bot()] });
    feed.say('hello');
    sent.length = 0;
    hear({ type: 'notice', text: 'over the cap', tone: 'warn' });
    expect(feed.store.get().sending).toBe(false);
    expect(sent).toContainEqual({ type: 'botChat', id: 2, limit: 50 });
  });

  it('polls while open, steps back to the list and stops when closed', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'history');
    sent.length = 0;
    jest.advanceTimersByTime(BOTS_POLL_MS);
    expect(sent).toEqual([{ type: 'bots' }, { type: 'bot', id: 2 }]);
    feed.show('chat');
    expect(feed.store.get()).toMatchObject({ screen: 'chat', selected: 2 });
    feed.back();
    expect(feed.store.get()).toMatchObject({ screen: 'list', selected: null });
    feed.back();
    expect(feed.store.get().screen).toBeNull();
    sent.length = 0;
    jest.advanceTimersByTime(BOTS_POLL_MS * 3);
    expect(sent).toEqual([]);
  });

  it('stops polling while the app is in the background and asks again when it returns', () => {
    let changeApp: (state: string) => void = () => {};
    const removed = jest.fn();
    jest.spyOn(AppState, 'addEventListener').mockImplementation(((_: string, handler: (state: string) => void) => {
      changeApp = handler;
      return { remove: removed };
    }) as never);
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'history');
    changeApp('background');
    sent.length = 0;
    jest.advanceTimersByTime(BOTS_POLL_MS * 3);
    expect(sent).toEqual([]);
    changeApp('active');
    expect(sent).toEqual([{ type: 'bots' }, { type: 'bot', id: 2 }]);
    sent.length = 0;
    jest.advanceTimersByTime(BOTS_POLL_MS);
    expect(sent).toEqual([{ type: 'bots' }, { type: 'bot', id: 2 }]);
    feed.close();
    changeApp('background');
    changeApp('active');
    sent.length = 0;
    jest.advanceTimersByTime(BOTS_POLL_MS * 3);
    expect(sent).toEqual([]);
    feed.dispose();
    expect(removed).toHaveBeenCalled();
    jest.restoreAllMocks();
  });

  it('clears the chat of the selected bot and stops listening when disposed', () => {
    const { source, sent, listening } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.clearChat();
    expect(sent).toEqual([]);
    feed.pick(2, 'chat');
    sent.length = 0;
    feed.clearChat();
    expect(sent).toEqual([{ type: 'botChatClear', id: 2 }]);
    feed.dispose();
    expect(listening()).toBe(false);
  });
});

describe('the bots on the phone', () => {
  it('has its entry on the overview gated by the version and its screens reached from the device', () => {
    const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
    const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');
    const device = readFileSync(join(__dirname, '..', 'src', 'screens', 'device', 'DeviceScreen.tsx'), 'utf8');
    expect(device).toContain('botsCapable(link.version)');
    expect(device).toContain('<BotsEntry feed={bots}');
    expect(device).toContain('<Bots feed={bots}');
  });
});

describe('the triggers and the Telegram channel of the bots', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  const telegram = (extra: Partial<Extract<BridgeMsg, { type: 'telegram' }>> = {}): BridgeMsg => ({ type: 'telegram', configured: true, enabled: true, username: 'octo_bot', defaultBot: 2, approvals: true, contacts: [], ...extra });

  it('names what started a run, and nothing for a run from before the field', () => {
    expect((['manual', 'schedule', 'webhook', 'telegram'] as const).map(trigger => startedBy(run({ trigger })))).toEqual(['Manual', 'Schedule', 'Webhook', 'Telegram']);
    expect(startedBy(run())).toBeNull();
    expect(startedBy(run({ trigger: null }))).toBeNull();
    expect(startedBy(run({ trigger: 'constructor' as never }))).toBeNull();
    expect(runLine(run({ result: 'skippedCheck', trigger: 'webhook' }))).toEqual({ mark: '!', text: 'Skipped: nothing new', tone: 'yellow' });
  });

  it('reads the webhook and the check of a bot as read-only lines', () => {
    expect(webhookLine(bot())).toEqual({ on: false, url: null, text: 'Off. Turn it on from Octo on the computer.' });
    expect(webhookLine(bot({ webhook: { path: '/hook/a', url: 'https://x.octo.marujo.dev/hook/a' } }))).toEqual({ on: true, url: 'https://x.octo.marujo.dev/hook/a', text: 'On' });
    expect(webhookLine(bot({ webhook: { path: '/hook/a', url: null } }))).toEqual({ on: true, url: null, text: 'On, but remote access is off on the computer' });
    expect(checkLine(bot())).toBeNull();
    expect(checkLine(bot({ check: { command: './watch.sh', timeoutSecs: 90 } }))).toBe('./watch.sh · stops after 90s');
  });

  it('only ever asks the core to turn a webhook off, since it refuses to turn one on or rotate it from a phone', () => {
    expect(webhookOffMessage(2)).toEqual({ type: 'setBotWebhook', id: 2, action: 'off' });
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'history');
    sent.length = 0;
    feed.turnWebhookOff(2);
    expect(sent).toEqual([{ type: 'setBotWebhook', id: 2, action: 'off' }]);
    jest.advanceTimersByTime(BOTS_REFRESH_MS);
    expect(sent.slice(1)).toEqual([{ type: 'bots' }, { type: 'bot', id: 2 }]);
    const core = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs').readFileSync(jest.requireActual<{ join(...segments: string[]): string }>('path').join(__dirname, '..', '..', 'src', 'pwa', 'actions.rs'), 'utf8');
    expect(core).toContain('PhoneMsg::SetBotWebhook { action, .. } if origin == Origin::Remote && action != WebhookAction::Off');
    expect(core).toContain('PhoneMsg::SetTelegramToken { .. } | PhoneMsg::TelegramLink if origin == Origin::Remote');
  });

  it('asks Telegram with the list, keeps its state and sends only what changed', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.open();
    expect(sent).toContainEqual({ type: 'telegram' });
    expect(feed.store.get().telegram).toBeNull();
    hear(telegram({ problem: 'unreachable' }));
    expect(feed.store.get().telegram).toMatchObject({ configured: true, enabled: true, username: 'octo_bot', defaultBot: 2, problem: 'unreachable' });
    expect(feed.store.get().telegram).not.toHaveProperty('type');
    sent.length = 0;
    feed.setTelegram({ enabled: false });
    feed.setTelegram({ defaultBot: 3 });
    expect(sent).toEqual([{ type: 'setTelegram', enabled: false }, { type: 'setTelegram', defaultBot: 3 }]);
    expect(telegramChange({})).toEqual({ type: 'setTelegram' });
    feed.close();
  });

  it('does not ask Telegram from the other screens or from an old desktop', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.pick(2, 'history');
    expect(sent).not.toContainEqual({ type: 'telegram' });
    const old = fake('0.2.62');
    const stale = new BotsFeed(old.source);
    stale.open();
    expect(old.sent).toEqual([]);
    feed.close();
  });

  it('reads Telegram only from its own reply and writes its line', () => {
    expect(readTelegram({ type: 'bots', bots: [] })).toBeNull();
    expect(readTelegram({ type: 'telegram' } as BridgeMsg)).toBeNull();
    expect(readTelegram({ ...telegram(), contacts: undefined } as unknown as BridgeMsg)?.contacts).toEqual([]);
    expect(telegramLine(null)).toEqual({ text: 'Reading Telegram…', tone: 'faint' });
    expect(telegramLine(readTelegram(telegram({ configured: false, enabled: false, username: '' })))).toEqual({ text: 'Not set up. Add the bot token in Octo on the computer.', tone: 'muted' });
    expect(telegramLine(readTelegram(telegram()))).toEqual({ text: '@octo_bot · on', tone: 'green' });
    expect(telegramLine(readTelegram(telegram({ enabled: false })))).toEqual({ text: '@octo_bot · off', tone: 'muted' });
    expect(telegramLine(readTelegram(telegram({ problem: 'unreachable' })))).toEqual({ text: '@octo_bot: unreachable', tone: 'yellow' });
  });

  it('shows the triggers, the copy button and the Telegram block on the screens of the bots', () => {
    const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
    const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');
    const screen = readFileSync(join(__dirname, '..', 'src', 'screens', 'device', 'Bots.tsx'), 'utf8');
    expect(screen).toContain('<Triggers bot={bot} feed={feed} />');
    expect(screen).toContain('<Telegram bots={bots} feed={feed} />');
    expect(screen).toContain('feed.turnWebhookOff(bot.id)');
    expect(screen).toContain("copy(webhook.url || '', 'Webhook address copied')");
    expect(screen).toContain('startedBy(run)');
    expect(screen).not.toMatch(/action: '(on|rotate)'/);
    expect(screen).not.toMatch(/setTelegramToken|telegramLink/);
  });
});

function template(extra: Partial<Template> = {}): Template {
  return { id: 'pr-review-digest', name: 'PR review digest', category: 'engineering', description: 'Each morning.', instructions: 'Do it.', schedule: { kind: 'weekdays', days: [1, 2, 3, 4, 5], at: 540 }, autonomy: 'askBefore', connectors: ['github'], avatarSeed: 'pr-digest', avatarColor: '#3b93f0', ...extra };
}

function drafted(extra: Partial<BotDraftBody> = {}): BotDraftBody {
  return { name: 'PR review digest', instructions: 'Do it.', agent: 'claude', folder: '/w', autonomy: 'askBefore', triggers: { manual: true, schedules: [] }, ...extra };
}

describe('the templates and the draft of a bot on the phone', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  it('builds the requests of the core with the folder trimmed', () => {
    expect(draftFromTemplateMessage('pr-review-digest', ' /w ', 'claude')).toEqual({ type: 'draftFromTemplate', template: 'pr-review-digest', folder: '/w', agent: 'claude' });
    expect(draftFromSentenceMessage(' watch my PRs ', '/w', 'codex')).toEqual({ type: 'draftFromSentence', sentence: 'watch my PRs', folder: '/w', agent: 'codex' });
  });

  it('reads the replies and filters by category', () => {
    expect(readTemplates({ type: 'botTemplates', templates: [template()] })).toHaveLength(1);
    expect(readTemplates({ type: 'bots', bots: [] })).toBeNull();
    expect(readDraft({ type: 'botDraft', draft: drafted(), notes: ['off'] })).toEqual({ draft: drafted(), notes: ['off'] });
    const all = [template(), template({ id: 'b', category: 'ops' })];
    expect(filterTemplates(all, ALL_TEMPLATES)).toHaveLength(2);
    expect(filterTemplates(all, 'ops').map(item => item.id)).toEqual(['b']);
  });

  it('describes a template line and the recent folders without repeats', () => {
    expect(templateLine(template())).toBe('weekdays 09:00 · asks first');
    expect(templateLine(template({ schedule: null, autonomy: 'folderOnly' }))).toBe('manual · own folder');
    expect(recentFolders([{ cwd: '/a' }, { cwd: '/b' }, { cwd: '/a' }])).toEqual(['/a', '/b']);
  });

  it('describes the schedule, the autonomy and the connectors of a drafted bot', () => {
    expect(draftLine({ triggers: { manual: true, schedules: [{ kind: 'daily', at: 150 }] }, autonomy: 'askBefore', connectors: ['github', 'sentry'] })).toBe('daily 02:30 · asks first · uses github, sentry');
    expect(draftLine({ triggers: { manual: true, schedules: [] }, autonomy: 'folderOnly' })).toBe('manual only · own folder');
    expect(draftLine({ triggers: { manual: true, schedules: [{ kind: 'every', hours: 6 }, { kind: 'daily', at: 60 }] }, autonomy: 'fullAccess', connectors: [] })).toBe('every 6h +1 · full access');
  });

  it('bounds the sentence and needs a folder', () => {
    expect(canDescribe('watch', '/w', false)).toBe(true);
    expect(canDescribe('  ', '/w', false)).toBe(false);
    expect(canDescribe('watch', ' ', false)).toBe(false);
    expect(canDescribe('x'.repeat(1001), '/w', false)).toBe(false);
    expect(canDescribe('watch', '/w', true)).toBe(false);
  });

  it('keeps a bot installed from a template turned off and gives it the mascot', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.install(template(), '/w', 'claude');
    expect(sent).toEqual([{ type: 'draftFromTemplate', template: 'pr-review-digest', folder: '/w', agent: 'claude' }]);
    hear({ type: 'botDraft', draft: drafted(), notes: [] });
    expect(sent[1]).toEqual({ type: 'saveBot', bot: drafted(), off: true });
    hear(viewOf(bot({ id: 9, name: 'PR review digest' })));
    expect(sent.slice(2, 3)).toEqual([{ type: 'setBotAvatar', id: 9, seed: 'pr-digest', color: '#3b93f0' }]);
    expect(feed.store.get()).toMatchObject({ installing: null, drafting: false });
  });

  it('only gives the saved bot its mascot because the save already left it off', () => {
    expect(afterSaveMessages(4, { avatarSeed: 's', avatarColor: null })).toEqual([{ type: 'setBotAvatar', id: 4, seed: 's', color: null }]);
  });

  it('shows the draft of a sentence for review and saves it off only on confirmation', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.describe('watch my PRs', '/w', 'claude');
    expect(feed.store.get().drafting).toBe(true);
    hear({ type: 'botDraft', draft: drafted(), notes: ['Review the schedule'] });
    expect(feed.store.get()).toMatchObject({ drafting: false, draft: { notes: ['Review the schedule'] } });
    expect(sent).toHaveLength(1);
    feed.saveDraft();
    expect(sent[1]).toEqual({ type: 'saveBot', bot: drafted(), off: true });
    hear(viewOf(bot({ id: 7, name: 'PR review digest' })));
    expect(sent[2]).toMatchObject({ type: 'setBotAvatar', id: 7 });
    expect(sent.some(item => item.type === 'pauseBot')).toBe(false);
  });

  it('turns an error or a silent engine into a problem that keeps the sentence', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.describe('watch my PRs', '/w', 'claude');
    hear({ type: 'notice', tone: 'error', text: 'claude: the engine failed' });
    expect(feed.store.get()).toMatchObject({ drafting: false, draftProblem: true });
    feed.describe('watch my PRs', '/w', 'claude');
    jest.advanceTimersByTime(DRAFT_WAIT_MS);
    expect(feed.store.get()).toMatchObject({ drafting: false, draftProblem: true });
  });

  it('keeps drafting when an unrelated notice arrives and clears the install when the save is refused', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.describe('watch my PRs', '/w', 'claude');
    hear({ type: 'notice', tone: 'warn', text: 'that session no longer exists' });
    expect(feed.store.get()).toMatchObject({ drafting: true, draftProblem: false });
    hear({ type: 'notice', tone: 'warn', text: 'Another draft is still being written. Try again in a moment.' });
    expect(feed.store.get()).toMatchObject({ drafting: false, draftProblem: true });
    feed.install(template(), '/w', 'claude');
    hear({ type: 'botDraft', draft: drafted(), notes: [] });
    expect(feed.store.get().installing).not.toBeNull();
    hear({ type: 'notice', tone: 'warn', text: 'there is already a bot with that name' });
    expect(feed.store.get().installing).toBeNull();
  });

  it('knows the notices of the core that end a draft', () => {
    for (const text of ['describe the bot you want in a sentence', 'the agent did not answer with a bot description', 'the agent proposed a schedule that does not fit: it has no time', 'Another draft is still being written. Try again in a moment.', 'claude did not answer within 60 s', 'codex: no credits', 'give the bot a name', 'that template does not exist']) {
      expect(isDraftProblem(text, text.startsWith('codex') ? 'codex' : 'claude')).toBe(true);
    }
    for (const text of ['that session no longer exists', 'the bot did not answer in time', 'there is already a bot with that name']) expect(isDraftProblem(text, 'claude')).toBe(false);
    expect(isDraftProblem('claude: failed', null)).toBe(false);
  });

  it('opens the templates only on a desktop that answers and asks for them once', () => {
    const old = fake('0.2.62');
    new BotsFeed(old.source).openTemplates();
    expect(old.sent).toEqual([]);
    const { source, sent } = fake('0.2.63');
    new BotsFeed(source).openTemplates();
    expect(sent.filter(item => item.type === 'botTemplates')).toHaveLength(1);
  });

  it('tells in the screens that each draft is one call to the chosen agent and that the bot starts off', () => {
    const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
    const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');
    expect(DESCRIBE_NOTE).toBe('Each draft uses one call to the chosen agent.');
    expect(INSTALL_NOTE).toBe('Created turned off. Turn it on from your bots list.');
    const screen = readFileSync(join(__dirname, '..', 'src', 'screens', 'device', 'Templates.tsx'), 'utf8');
    expect(screen).toContain('{DESCRIBE_NOTE}');
    expect(screen).toContain('{draftLine(draft.draft)}');
    expect(screen).toContain('{INSTALL_NOTE}');
  });
});
