import { useState } from 'react';
import { FlatList, StyleSheet, Text, TextInput, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { BotsFeed } from '../../core/bots';
import { MAX_SAY_CHARS, nameColor } from '../../core/bots';
import { canSayGroup, EVERYONE, groupFace, groupLine, insertMention, membersOf, mentionOptions, messageMood } from '../../core/groups';
import type { MentionOption } from '../../core/groups';
import type { BotView, GroupMessage, GroupView } from '../../core/protocol';
import { money } from '../../core/spend';
import { useStore } from '../../core/store';
import { mix } from '../../theme/color';
import { useStyles } from '../../theme/styles';
import { useTheme } from '../../theme/ThemeContext';
import type { Theme } from '../../theme/tokens';
import { mono, sans, TIGHT, tracking } from '../../theme/type';
import { Round } from '../../ui/atoms';
import { Icon } from '../../ui/Icon';
import { useKeyboard } from '../../ui/keyboard';
import { Mascot } from '../../ui/Mascot';
import { Press } from '../../ui/Press';
import { useFollow } from './Chat';

const ROW_MARK = 30;
const ROW_OVERLAP = 12;
const GRID_MARK = 19;
const GRID_SIZE = 40;
const HEAD_FACE = 30;
const TALK_MARK = 30;
const PICK_MARK = 22;
const INPUT_MAX = 120;

const styles = (t: Theme) =>
  StyleSheet.create({
    row: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingVertical: 13, paddingHorizontal: 18, borderTopWidth: 1, borderTopColor: t.border },
    rowText: { flex: 1, minWidth: 0, gap: 2 },
    rowName: { ...sans(18, 800, 22), ...tracking(18, TIGHT), color: t.text },
    rowSub: { ...mono(11, 400, 14), color: t.textMuted },
    cost: { ...mono(13, 700, 16), color: t.text },
    chevron: { ...sans(18), color: t.textFaint },
    faces: { flexDirection: 'row', alignItems: 'center' },
    grid: { flexDirection: 'row', flexWrap: 'wrap', width: GRID_SIZE, height: GRID_SIZE, alignItems: 'center', justifyContent: 'center' },
    more: { width: GRID_MARK, height: GRID_MARK, borderRadius: GRID_MARK / 2, alignItems: 'center', justifyContent: 'center', backgroundColor: t.surfaceRaised },
    moreText: { ...mono(9, 700, 11), color: t.textMuted },
    top: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 18, paddingBottom: 8 },
    who: { flex: 1, minWidth: 0, gap: 2 },
    name: { ...sans(20, 800, 22), ...tracking(20, TIGHT), color: t.text },
    sub: { ...mono(10, 400, 12), color: t.textMuted },
    list: { flex: 1, minHeight: 0 },
    listContent: { gap: 14, paddingHorizontal: 14, paddingVertical: 12 },
    mine: { alignSelf: 'flex-end', maxWidth: '82%', paddingVertical: 10, paddingHorizontal: 14, borderRadius: 14, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.border },
    mineText: { ...sans(14, 400, 20), color: t.text },
    mentionText: { fontWeight: '700', color: t.accent },
    note: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8, paddingHorizontal: 12 },
    noteText: { ...mono(11, 400, 15), color: t.textMuted, textAlign: 'center' },
    theirs: { flexDirection: 'row', gap: 10, alignItems: 'flex-start', paddingRight: 24 },
    theirsBody: { flex: 1, minWidth: 0, gap: 4 },
    theirsHead: { flexDirection: 'row', alignItems: 'baseline', gap: 6 },
    theirsName: { ...sans(13, 700, 16) },
    theirsAt: { ...mono(10, 400, 12), color: t.textFaint },
    theirsText: { ...sans(14, 400, 20), color: t.text },
    failed: { color: t.lost },
    status: { flexDirection: 'row', alignItems: 'center', gap: 10 },
    pill: { flexShrink: 1, minHeight: 26, justifyContent: 'center', paddingVertical: 6, paddingHorizontal: 10, borderRadius: 13, borderWidth: 1, borderColor: t.border, backgroundColor: t.surfaceRaised },
    pillQueued: { backgroundColor: 'transparent', borderColor: mix(t.waiting, 24) },
    pillText: { ...mono(11, 400, 15), color: t.textMuted },
    pillQueuedText: { color: t.waiting },
    empty: { ...sans(15, 400, 20), color: t.textMuted, paddingHorizontal: 18, paddingTop: 12 },
    picker: { marginHorizontal: 12, padding: 5, borderRadius: 12, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.borderStrong },
    option: { flexDirection: 'row', alignItems: 'center', gap: 10, height: 34, paddingHorizontal: 8, borderRadius: 8 },
    optionDot: { width: PICK_MARK, height: PICK_MARK, borderRadius: PICK_MARK / 2, backgroundColor: t.accent },
    optionText: { ...sans(14, 700, 18) },
    composer: { flexDirection: 'row', alignItems: 'flex-end', gap: 8, margin: 12, paddingTop: 6, paddingRight: 6, paddingBottom: 6, paddingLeft: 16, borderRadius: 22, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.borderStrong },
    input: { ...sans(16, 400, 22), flex: 1, color: t.text, padding: 0, paddingVertical: 7, maxHeight: INPUT_MAX, textAlignVertical: 'top' },
    send: { width: 36, height: 36, borderRadius: 12, alignItems: 'center', justifyContent: 'center', backgroundColor: t.accent },
    sendOff: { backgroundColor: t.surface },
  });

function Face({ id, bots, mood, size }: { id: number; bots: BotView[] | null; mood: ReturnType<typeof messageMood>; size: number }) {
  const bot = (bots || []).find(item => item.id === id) || { id };
  return <Mascot bot={bot} mood={mood} size={size} />;
}

export function GroupFaces({ members, bots }: { members: number[]; bots: BotView[] | null }) {
  const s = useStyles(styles);
  const face = groupFace(members);
  if (face.layout === 'row') {
    return (
      <View style={s.faces}>
        {face.ids.map((id, at) => (
          <View key={id} style={at ? { marginLeft: -ROW_OVERLAP } : null}>
            <Face id={id} bots={bots} mood="idle" size={ROW_MARK} />
          </View>
        ))}
      </View>
    );
  }
  return (
    <View style={s.grid}>
      {face.ids.map(id => (
        <Face key={id} id={id} bots={bots} mood="idle" size={GRID_MARK} />
      ))}
      <View style={s.more}>
        <Text style={s.moreText}>{`+${face.more}`}</Text>
      </View>
    </View>
  );
}

export function GroupRow({ group, bots, feed }: { group: GroupView; bots: BotView[] | null; feed: BotsFeed }) {
  const s = useStyles(styles);
  return (
    <Press style={s.row} label={group.name} onPress={() => feed.openGroup(group.id)}>
      <View style={{ width: GRID_SIZE + ROW_MARK, alignItems: 'flex-start' }}>
        <GroupFaces members={group.members} bots={bots} />
      </View>
      <View style={s.rowText}>
        <Text style={s.rowName} numberOfLines={1}>
          {group.name}
        </Text>
        <Text style={s.rowSub} numberOfLines={1}>
          {groupLine(group, bots)}
        </Text>
      </View>
      <Text style={s.cost}>{money(group.spentToday)}</Text>
      <Text style={s.chevron}>›</Text>
    </Press>
  );
}

function Spoken({ text, names }: { text: string; names: string[] }) {
  const s = useStyles(styles);
  const parts = mentionParts(text, names);
  return (
    <Text style={s.mineText}>
      {parts.map((part, at) => (
        <Text key={at} style={part.mention ? s.mentionText : null}>
          {part.text}
        </Text>
      ))}
    </Text>
  );
}

function mentionParts(text: string, names: string[]): { text: string; mention: boolean }[] {
  const wanted = [EVERYONE, 'todos', ...names].sort((a, b) => b.length - a.length).map(name => name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  const pattern = new RegExp(`@(${wanted.join('|')})(?![\\p{L}\\p{N}_])`, 'giu');
  const parts: { text: string; mention: boolean }[] = [];
  let from = 0;
  for (const found of text.matchAll(pattern)) {
    const at = found.index || 0;
    if (at > from) parts.push({ text: text.slice(from, at), mention: false });
    parts.push({ text: found[0], mention: true });
    from = at + found[0].length;
  }
  if (from < text.length) parts.push({ text: text.slice(from), mention: false });
  return parts;
}

function Line({ message, bots, members, now }: { message: GroupMessage; bots: BotView[] | null; members: BotView[]; now: number }) {
  const s = useStyles(styles);
  const t = useTheme();
  if (message.author === 'user') {
    return (
      <View style={s.mine}>
        <Spoken text={message.text} names={members.map(bot => bot.name)} />
      </View>
    );
  }
  if (message.author === 'coordinator' || !message.bot) {
    return (
      <View style={s.note}>
        <Text style={s.noteText}>{message.text}</Text>
      </View>
    );
  }
  const who = message.bot;
  const known = (bots || []).find(bot => bot.id === who.id) || { id: who.id };
  const color = nameColor(known);
  const mood = messageMood(message, now);
  if (message.status === 'thinking' || message.status === 'queued') {
    const queued = message.status === 'queued';
    return (
      <View style={s.status}>
        <Mascot bot={known} mood={mood} size={TALK_MARK} />
        <View style={[s.pill, queued && s.pillQueued]}>
          <Text style={[s.pillText, queued && s.pillQueuedText]}>
            <Text style={{ fontWeight: '700', color: queued ? t.waiting : color }}>{who.name}</Text>
            {queued ? ' is busy and will answer next' : ' is thinking…'}
          </Text>
        </View>
      </View>
    );
  }
  return (
    <View style={s.theirs}>
      <Mascot bot={known} mood={mood} size={TALK_MARK} />
      <View style={s.theirsBody}>
        <View style={s.theirsHead}>
          <Text style={[s.theirsName, { color }]}>{who.name}</Text>
          <Text style={s.theirsAt}>{clockOf(message.at)}</Text>
        </View>
        <Text style={[s.theirsText, message.status === 'failed' && s.failed]}>{message.text}</Text>
      </View>
    </View>
  );
}

function clockOf(at: number): string {
  const date = new Date(at);
  return `${String(date.getHours()).padStart(2, '0')}:${String(date.getMinutes()).padStart(2, '0')}`;
}

function Picker({ options, bots, pick }: { options: MentionOption[]; bots: BotView[] | null; pick: (option: MentionOption) => void }) {
  const s = useStyles(styles);
  return (
    <View style={s.picker}>
      {options.map(option => (
        <Press key={option.key} style={s.option} label={`mention ${option.name}`} onPress={() => pick(option)}>
          {option.bot ? <Face id={option.bot.id} bots={bots} mood="idle" size={PICK_MARK} /> : <View style={s.optionDot} />}
          <Text style={[s.optionText, { color: option.bot ? nameColor(option.bot) : undefined }]}>{option.name}</Text>
        </Press>
      ))}
    </View>
  );
}

export function GroupChat({ feed, group, now }: { feed: BotsFeed; group: GroupView; now: number }) {
  const s = useStyles(styles);
  const t = useTheme();
  const insets = useSafeAreaInsets();
  const keyboard = useKeyboard();
  const { bots, groupChat, sending } = useStore(feed.store);
  const [text, setText] = useState('');
  const { list, follow, scrolled } = useFollow<GroupMessage>();
  const members = membersOf(group, bots);
  const options = mentionOptions(text, members);
  const ready = canSayGroup(sending, text, MAX_SAY_CHARS);
  const send = () => {
    if (feed.sayGroup(text)) setText('');
  };
  const pick = (option: MentionOption) => setText(insertMention(text, option.name));
  return (
    <View style={{ flex: 1, paddingBottom: keyboard ? keyboard : insets.bottom }}>
      <View style={[s.top, { paddingTop: insets.top + 8 }]}>
        <Round icon="back" label="back" onPress={() => feed.back()} />
        <GroupFaces members={group.members} bots={bots} />
        <View style={s.who}>
          <Text style={s.name} numberOfLines={1}>
            {group.name}
          </Text>
          <Text style={s.sub} numberOfLines={1}>{`${groupLine(group, bots)} · ${money(group.spentToday)} today`}</Text>
        </View>
      </View>
      <FlatList
        ref={list}
        style={s.list}
        contentContainerStyle={s.listContent}
        data={groupChat || []}
        keyExtractor={(message, at) => `${message.id}-${at}`}
        renderItem={({ item }) => <Line message={item} bots={bots} members={members} now={now} />}
        ListEmptyComponent={groupChat ? <Text style={s.empty}>{`Say something to ${group.name}. Use @ to pick who answers.`}</Text> : <Text style={s.empty}>Reading the chat…</Text>}
        onContentSizeChange={follow}
        onLayout={() => follow()}
        onScroll={scrolled}
        scrollEventThrottle={64}
        keyboardShouldPersistTaps="handled"
      />
      {options.length ? <Picker options={options} bots={bots} pick={pick} /> : null}
      <View style={s.composer}>
        <TextInput
          style={s.input}
          value={text}
          onChangeText={setText}
          placeholder={`Message ${group.name}`}
          placeholderTextColor={t.textFaint}
          multiline
          maxLength={MAX_SAY_CHARS}
          accessibilityLabel={`Message ${group.name}`}
        />
        <Press style={[s.send, !ready && s.sendOff]} label="send" disabled={!ready} onPress={send}>
          <Icon name="send" size={18} color={ready ? t.accentInk : t.textFaint} />
        </Press>
      </View>
    </View>
  );
}
