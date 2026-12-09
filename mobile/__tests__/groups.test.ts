import { BotsFeed } from '../src/core/bots';
import {
  canSayGroup,
  groupFace,
  groupLine,
  groupSayMessage,
  insertMention,
  membersOf,
  mentionOptions,
  mentionQuery,
  messageMood,
  readGroup,
  readGroupChat,
  readGroups,
  RESPONDED_MS,
  visibleGroups,
} from '../src/core/groups';
import type { Heard } from '../src/core/link';
import type { BotView, BridgeMsg, GroupMessage, GroupView, PhoneMsg } from '../src/core/protocol';

const NOW = new Date(2026, 11, 9, 12, 0).getTime();

function bot(id: number, name: string): BotView {
  return {
    id,
    name,
    instructions: '',
    agent: 'claude',
    folder: '/w',
    autonomy: 'askBefore',
    effectiveAutonomy: 'askBefore',
    triggers: { manual: true, schedules: [] },
    spentToday: 0,
    enabled: true,
    running: false,
    history: [],
  };
}

function group(extra: Partial<GroupView> = {}): GroupView {
  return { id: 3, name: 'Crew', instructions: '', members: [1, 2], lead: 1, archived: false, spentToday: 120, working: [], queued: 0, createdAt: 1, updatedAt: 2, ...extra };
}

function line(extra: Partial<GroupMessage> = {}): GroupMessage {
  return { id: 1, at: NOW, author: 'bot', bot: { id: 2, name: 'Bob' }, text: 'hi', status: 'done', ...extra };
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
  return { sent, source, hear: (item: BridgeMsg) => heard && heard(item, null) };
}

const members = [bot(1, 'Ann'), bot(2, 'Bob Stone'), bot(3, 'Annie')];

describe('the group avatar', () => {
  it('shows up to three mascots in a row', () => {
    expect(groupFace([])).toEqual({ layout: 'row', ids: [], more: 0 });
    expect(groupFace([1, 2, 3])).toEqual({ layout: 'row', ids: [1, 2, 3], more: 0 });
  });

  it('shows a two by two grid with the rest counted from four members', () => {
    expect(groupFace([1, 2, 3, 4])).toEqual({ layout: 'grid', ids: [1, 2, 3], more: 1 });
    expect(groupFace([1, 2, 3, 4, 5, 6])).toEqual({ layout: 'grid', ids: [1, 2, 3], more: 3 });
  });
});

describe('the groups of the list', () => {
  it('hides the archived ones', () => {
    const groups = [group({ id: 1 }), group({ id: 2, archived: true })];
    expect(visibleGroups(groups).map(item => item.id)).toEqual([1]);
    expect(visibleGroups(null)).toEqual([]);
  });

  it('describes the members and the lead', () => {
    expect(groupLine(group(), members)).toBe('2 bots · lead Ann');
    expect(groupLine(group({ members: [1], lead: null }), members)).toBe('1 bot');
    expect(membersOf(group({ members: [2, 9, 1] }), members).map(item => item.id)).toEqual([2, 1]);
  });

  it('reads the replies of the bridge and builds what the phone says', () => {
    expect(readGroups({ type: 'groups', groups: [group()] })).toEqual([group()]);
    expect(readGroups({ type: 'bots', bots: [] })).toBeNull();
    expect(readGroup({ type: 'group', ...group() })).toEqual(group());
    expect(readGroup({ type: 'group', id: 3 } as unknown as BridgeMsg)).toBeNull();
    expect(readGroupChat({ type: 'groupChat', id: 3, messages: [line()] })).toEqual({ id: 3, messages: [line()] });
    expect(readGroupChat({ type: 'botChat', id: 3, messages: [] })).toBeNull();
    expect(groupSayMessage(3, '  @all hi ')).toEqual({ type: 'groupSay', id: 3, text: '@all hi' });
  });
});

describe('the mood of a message', () => {
  it('maps the status of the message', () => {
    expect(messageMood(line({ status: 'thinking' }), NOW)).toBe('working');
    expect(messageMood(line({ status: 'queued' }), NOW)).toBe('idle');
    expect(messageMood(line({ status: 'failed' }), NOW)).toBe('failed');
  });

  it('answers briefly and then rests', () => {
    expect(messageMood(line(), NOW + RESPONDED_MS)).toBe('responded');
    expect(messageMood(line(), NOW + RESPONDED_MS + 1)).toBe('idle');
  });
});

describe('the mention picker', () => {
  it('opens on an at sign and reads the typed name', () => {
    expect(mentionQuery('hello @an')).toBe('an');
    expect(mentionQuery('@')).toBe('');
    expect(mentionQuery('hello')).toBeNull();
    expect(mentionQuery('mail a@b')).toBeNull();
  });

  it('lists everyone and the members, ignoring the case', () => {
    expect(mentionOptions('@', members).map(item => item.name)).toEqual(['everyone', 'Ann', 'Bob Stone', 'Annie']);
    expect(mentionOptions('hi @AN', members).map(item => item.name)).toEqual(['Ann', 'Annie']);
    expect(mentionOptions('@EVE', members).map(item => item.name)).toEqual(['everyone']);
    expect(mentionOptions('@tod', members).map(item => item.name)).toEqual(['everyone']);
  });

  it('follows names with spaces and closes when nothing matches', () => {
    expect(mentionOptions('@bob s', members).map(item => item.name)).toEqual(['Bob Stone']);
    expect(mentionOptions('@Ann hello', members)).toEqual([]);
    expect(mentionOptions('no mention', members)).toEqual([]);
  });

  it('replaces the typed part with the picked name', () => {
    expect(insertMention('hi @bo', 'Bob Stone')).toBe('hi @Bob Stone ');
    expect(insertMention('@', 'everyone')).toBe('@everyone ');
  });

  it('allows sending only text that fits while nothing is being sent', () => {
    expect(canSayGroup(false, ' hi ', 10)).toBe(true);
    expect(canSayGroup(true, 'hi', 10)).toBe(false);
    expect(canSayGroup(false, '   ', 10)).toBe(false);
    expect(canSayGroup(false, 'x'.repeat(11), 10)).toBe(false);
  });
});

describe('the feed of the groups', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  it('asks the groups with the bots when the list opens', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.open();
    expect(sent).toEqual([{ type: 'bots' }, { type: 'groups' }, { type: 'telegram' }]);
    hear({ type: 'groups', groups: [group()] });
    expect(feed.store.get().groups).toEqual([group()]);
    feed.close();
  });

  it('asks the group and its chat once it is opened', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.openGroup(3);
    expect(sent).toEqual([{ type: 'bots' }, { type: 'groups' }, { type: 'group', id: 3, limit: 50 }]);
    expect(feed.store.get()).toMatchObject({ screen: 'group', selectedGroup: 3, selected: null });
    feed.close();
  });

  it('does not open a group on a version without bots', () => {
    const { source, sent } = fake('0.2.62');
    const feed = new BotsFeed(source);
    feed.openGroup(3);
    expect(sent).toEqual([]);
    expect(feed.store.get().screen).toBeNull();
  });

  it('keeps the broadcast of the open group and ignores a stale one', () => {
    const { source, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    hear({ type: 'groups', groups: [group(), group({ id: 4, name: 'Other' })] });
    feed.openGroup(3);
    hear({ type: 'groupChat', id: 4, messages: [line({ text: 'stale' })] });
    expect(feed.store.get().groupChat).toBeNull();
    hear({ type: 'groupChat', id: 3, messages: [line({ text: 'fresh' })] });
    expect(feed.store.get().groupChat?.[0].text).toBe('fresh');
    hear({ type: 'group', ...group({ spentToday: 900 }) });
    expect(feed.store.get().groupDetail?.spentToday).toBe(900);
    hear({ type: 'group', ...group({ id: 4, name: 'Other', spentToday: 5 }) });
    expect(feed.store.get().groupDetail?.id).toBe(3);
    expect(feed.store.get().groups?.find(item => item.id === 4)?.spentToday).toBe(5);
    feed.close();
  });

  it('says to the group, blocks a second send and releases it on the reply', () => {
    const { source, sent, hear } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.openGroup(3);
    sent.length = 0;
    expect(feed.sayGroup('   ')).toBe(false);
    expect(feed.sayGroup(' @everyone hi ')).toBe(true);
    expect(sent).toEqual([{ type: 'groupSay', id: 3, text: '@everyone hi' }]);
    expect(feed.store.get()).toMatchObject({ sending: true });
    expect(feed.store.get().groupChat?.[0]).toMatchObject({ author: 'user', text: '@everyone hi' });
    expect(feed.sayGroup('again')).toBe(false);
    hear({ type: 'groupChat', id: 3, messages: [line()] });
    expect(feed.store.get().sending).toBe(false);
    feed.close();
  });

  it('clears the chat of the open group and leaves the group on back', () => {
    const { source, sent } = fake('0.2.63');
    const feed = new BotsFeed(source);
    feed.clearGroupChat();
    expect(sent).toEqual([]);
    feed.openGroup(3);
    sent.length = 0;
    feed.clearGroupChat();
    expect(sent).toEqual([{ type: 'groupChatClear', id: 3 }]);
    feed.back();
    expect(feed.store.get()).toMatchObject({ screen: 'list', selectedGroup: null, groupDetail: null, groupChat: null });
    feed.back();
    expect(feed.store.get().screen).toBeNull();
  });
});
