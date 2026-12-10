import { plural } from './format.js';
import { t } from './i18n.js';

export const MAX_GROUPS = 50;
export const MAX_GROUP_MEMBERS = 12;
export const MAX_GROUP_NAME = 60;
export const MAX_GROUP_INSTRUCTIONS_BYTES = 16 * 1024;
export const MAX_GROUP_MESSAGE = 8000;
export const GROUP_CHAT_PAGE = 50;
export const GROUP_FACES = 3;
export const RESPONDED_MS = 30_000;
export const SENDING_MS = 8_000;
export const EVERYONE = 'everyone';
export const EVERYONE_ALIASES = [EVERYONE, 'todos'];
export const FACE_OVERLAP = 0.38;

const MENTION_AT = /(^|\s)@([^@\n]*)$/;
const WORD = /[\p{L}\p{N}_]/u;
const encoder = new TextEncoder();

export const groupsOf = (message) => (message && Array.isArray(message.groups) ? message.groups.filter(Boolean) : []);

export const visibleGroups = (groups) => groups.filter((group) => !group.archived);

export const archivedGroups = (groups) => groups.filter((group) => group.archived);

export const groupWorking = (group) => (group.working || []).length > 0 || group.queued > 0;

export function groupFace(members) {
  if (members.length <= GROUP_FACES) return { layout: 'row', ids: members, more: 0 };
  return { layout: 'grid', ids: members.slice(0, GROUP_FACES), more: members.length - GROUP_FACES };
}

export function membersOf(group, bots) {
  const known = new Map(bots.map((bot) => [bot.id, bot]));
  return group.members.map((id) => known.get(id)).filter(Boolean);
}

export function groupLine(group, bots) {
  const lead = bots.find((bot) => bot.id === group.lead);
  const parts = [plural(group.members.length, t('member'), t('members'))];
  if (lead) parts.push(t('lead: {name}', { name: lead.name }));
  parts.push(t('@everyone reaches all'));
  return parts.join(' · ');
}

export function messageMood(message, now) {
  if (message.status === 'thinking') return 'working';
  if (message.status === 'failed') return 'failed';
  if (message.status === 'queued') return 'idle';
  return now - message.at <= RESPONDED_MS ? 'responded' : 'idle';
}

export function mentionQuery(text) {
  const found = MENTION_AT.exec(text);
  return found ? found[2] : null;
}

export function mentionOptions(text, members) {
  const query = mentionQuery(text);
  if (query === null) return [];
  const wanted = query.toLowerCase();
  const options = [];
  if (EVERYONE_ALIASES.some((alias) => alias.startsWith(wanted))) options.push({ key: EVERYONE, name: EVERYONE, bot: null });
  for (const bot of members) if (bot.name.toLowerCase().startsWith(wanted)) options.push({ key: `bot-${bot.id}`, name: bot.name, bot });
  return options;
}

export function insertMention(text, name) {
  return text.replace(MENTION_AT, (_all, lead) => `${lead}@${name} `);
}

export function mentionSegments(text, members) {
  const names = [...EVERYONE_ALIASES.map((name) => ({ name, bot: null })), ...members.map((bot) => ({ name: bot.name, bot }))].sort((a, b) => b.name.length - a.name.length);
  const lower = text.toLowerCase();
  const segments = [];
  let plain = '';
  let at = 0;
  while (at < text.length) {
    const starts = text[at] === '@' && (at === 0 || /\s/.test(text[at - 1]));
    const found = starts ? names.find((entry) => lower.startsWith(entry.name.toLowerCase(), at + 1) && !WORD.test(text[at + 1 + entry.name.length] || ' ')) : null;
    if (!found) {
      plain += text[at];
      at += 1;
      continue;
    }
    if (plain) segments.push({ text: plain, bot: null, mention: false });
    plain = '';
    segments.push({ text: text.slice(at, at + 1 + found.name.length), bot: found.bot, mention: true });
    at += 1 + found.name.length;
  }
  if (plain) segments.push({ text: plain, bot: null, mention: false });
  return segments;
}

export const emptyGroupForm = () => ({ name: '', instructions: '', members: [], lead: null });

export const groupFormOf = (group) => ({ name: group.name, instructions: group.instructions || '', members: [...group.members], lead: group.lead === undefined ? null : group.lead });

export function toggleMember(form, id) {
  if (form.members.includes(id)) {
    form.members = form.members.filter((member) => member !== id);
    if (form.lead === id) form.lead = null;
    return;
  }
  if (form.members.length < MAX_GROUP_MEMBERS) form.members = [...form.members, id];
}

export function filterBots(bots, query) {
  const wanted = query.trim().toLowerCase();
  return wanted ? bots.filter((bot) => bot.name.toLowerCase().includes(wanted)) : bots;
}

export function validateGroupForm(form, groups = [], bots = [], editing = null) {
  const name = form.name.trim();
  if (!name) return { field: 'name', message: t('Give the group a name') };
  if ([...name].length > MAX_GROUP_NAME) return { field: 'name', message: t('A group name can have up to {max} characters', { max: MAX_GROUP_NAME }) };
  if (groups.some((group) => group.id !== editing && group.name.toLowerCase() === name.toLowerCase())) return { field: 'name', message: t('There is already a group with that name') };
  if (editing === null && groups.length >= MAX_GROUPS) return { field: 'name', message: t('Too many groups; delete some first') };
  if (encoder.encode(form.instructions.trim()).length > MAX_GROUP_INSTRUCTIONS_BYTES) return { field: 'instructions', message: t('The instructions can have up to {max} characters', { max: MAX_GROUP_INSTRUCTIONS_BYTES }) };
  if (!form.members.length) return { field: 'members', message: t('Choose at least one bot') };
  if (form.members.length > MAX_GROUP_MEMBERS) return { field: 'members', message: t('A group can have up to {max} bots', { max: MAX_GROUP_MEMBERS }) };
  if (form.members.some((id) => !bots.some((bot) => bot.id === id))) return { field: 'members', message: t('One of those bots no longer exists') };
  if (form.lead !== null && !form.members.includes(form.lead)) return { field: 'lead', message: t('The lead must be one of the members') };
  return null;
}

export function validateGroupSay(text) {
  const typed = text.trim();
  if (!typed) return t('Write a message for the group');
  if ([...typed].length > MAX_GROUP_MESSAGE) return t('A message can have up to {max} characters', { max: MAX_GROUP_MESSAGE });
  return '';
}

export const groupChatBlocked = (group, sending) => group.archived || sending;

export function groupChatHint(group) {
  return group.archived ? t('This group is archived. Restore it to talk to it') : '';
}

export const groupChatApplies = (openId, message) => openId !== null && openId !== undefined && Boolean(message) && message.id === openId;

export const groupsMessage = () => ({ type: 'groups' });
export const groupMessage = (id) => ({ type: 'group', id, limit: GROUP_CHAT_PAGE });
export const deleteGroupMessage = (id) => ({ type: 'deleteGroup', id });
export const archiveGroupMessage = (id) => ({ type: 'archiveGroup', id });
export const restoreGroupMessage = (id) => ({ type: 'restoreGroup', id });
export const groupSayMessage = (id, text) => ({ type: 'groupSay', id, text: text.trim() });
export const groupChatClearMessage = (id) => ({ type: 'groupChatClear', id });

export function saveGroupMessage(form) {
  const group = { name: form.name.trim(), instructions: form.instructions.trim(), members: [...form.members] };
  if (form.lead !== null) group.lead = form.lead;
  return { type: 'saveGroup', group };
}

export function updateGroupMessage(id, form) {
  const group = { name: form.name.trim(), instructions: form.instructions.trim(), members: [...form.members], clearLead: form.lead === null };
  if (form.lead !== null) group.lead = form.lead;
  return { type: 'updateGroup', id, group };
}
