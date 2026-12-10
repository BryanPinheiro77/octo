import type { MascotMood } from './mascot';
import type { BotView, BridgeMsg, GroupMessage, GroupView, PhoneMsg } from './protocol';

export type GroupFace = {
  layout: 'row' | 'grid';
  ids: number[];
  more: number;
};

export type MentionOption = {
  key: string;
  name: string;
  bot: BotView | null;
};

export const EVERYONE = 'everyone';
export const RESPONDED_MS = 30000;
export const GROUP_FACES = 3;

const MENTION_AT = /(^|\s)@([^@\n]*)$/;

export function groupSayMessage(id: number, text: string): PhoneMsg {
  return { type: 'groupSay', id, text: text.trim() };
}

export function readGroups(message: BridgeMsg): GroupView[] | null {
  return message.type === 'groups' && Array.isArray(message.groups) ? message.groups : null;
}

export function readGroup(message: BridgeMsg): GroupView | null {
  if (message.type !== 'group' || typeof message.id !== 'number' || !Array.isArray(message.members)) return null;
  const { type: _type, ...group } = message;
  return group;
}

export function readGroupChat(message: BridgeMsg): { id: number; messages: GroupMessage[] } | null {
  return message.type === 'groupChat' && Array.isArray(message.messages) ? { id: message.id, messages: message.messages } : null;
}

export function visibleGroups(groups: GroupView[] | null): GroupView[] {
  return (groups || []).filter(group => !group.archived);
}

export function groupFace(members: number[]): GroupFace {
  if (members.length <= GROUP_FACES) return { layout: 'row', ids: members, more: 0 };
  return { layout: 'grid', ids: members.slice(0, GROUP_FACES), more: members.length - GROUP_FACES };
}

export function membersOf(group: GroupView, bots: BotView[] | null): BotView[] {
  const known = new Map((bots || []).map(bot => [bot.id, bot]));
  return group.members.map(id => known.get(id)).filter((bot): bot is BotView => Boolean(bot));
}

export function groupLine(group: GroupView, bots: BotView[] | null): string {
  const count = `${group.members.length} ${group.members.length === 1 ? 'bot' : 'bots'}`;
  const lead = (bots || []).find(bot => bot.id === group.lead);
  return lead ? `${count} · lead ${lead.name}` : count;
}

export function messageMood(message: GroupMessage, now: number): MascotMood {
  if (message.status === 'thinking') return 'working';
  if (message.status === 'failed') return 'failed';
  if (message.status === 'queued') return 'idle';
  return now - message.at <= RESPONDED_MS ? 'responded' : 'idle';
}

export function mentionQuery(text: string): string | null {
  const found = MENTION_AT.exec(text);
  return found ? found[2] : null;
}

export function mentionOptions(text: string, members: BotView[]): MentionOption[] {
  const query = mentionQuery(text);
  if (query === null) return [];
  const wanted = query.toLowerCase();
  const options: MentionOption[] = [];
  if (EVERYONE.startsWith(wanted) || 'todos'.startsWith(wanted)) options.push({ key: EVERYONE, name: EVERYONE, bot: null });
  for (const bot of members) {
    if (bot.name.toLowerCase().startsWith(wanted)) options.push({ key: `bot-${bot.id}`, name: bot.name, bot });
  }
  return options;
}

export function insertMention(text: string, name: string): string {
  return text.replace(MENTION_AT, (_all, lead: string) => `${lead}@${name} `);
}

export function canSayGroup(sending: boolean, text: string, limit: number): boolean {
  const trimmed = text.trim();
  return Boolean(trimmed) && trimmed.length <= limit && !sending;
}
