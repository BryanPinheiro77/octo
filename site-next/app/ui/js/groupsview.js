import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h, svg } from './dom.js';
import { plural } from './format.js';
import { hubText, language, t } from './i18n.js';
import { ICON_ARROW_UP, ICON_PLUS, ICON_TRASH } from './icons.js';
import { colorOf } from './mascot.js';
import { mergeChat } from './bots.js';
import { money } from './spendview.js';
import { send } from './transport.js';
import {
  EVERYONE, MAX_GROUPS, MAX_GROUP_MEMBERS, MAX_GROUP_NAME, SENDING_MS, FACE_OVERLAP,
  archiveGroupMessage, archivedGroups, deleteGroupMessage, emptyGroupForm, filterBots, groupChatApplies, groupChatBlocked, groupChatClearMessage, groupChatHint, groupFace, groupFormOf, groupLine,
  groupMessage, groupSayMessage, groupWorking, groupsMessage, groupsOf, insertMention, membersOf, mentionOptions, mentionSegments, messageMood, restoreGroupMessage, saveGroupMessage,
  toggleMember, updateGroupMessage, validateGroupForm, validateGroupSay, visibleGroups,
} from './groups.js';

const NEAR_BOTTOM_PX = 80;
const RESPONDED_TICK_MS = 10_000;

const store = { list: [], listed: false, chats: new Map() };
let hooks = { bots: () => [], now: () => Date.now(), onPage: () => false, go: () => {}, openGroup: () => {}, refresh: () => {}, repaint: () => {}, stillMascot: () => null, liveMascot: () => null, dropMascots: () => {}, botColor: () => '' };
let openId = null;
let chat = null;
let saving = null;
let showArchived = false;

export const groupsSignature = () => JSON.stringify([store.list.map((group) => [group.id, group.name, group.members, group.lead, group.archived, group.working, group.queued]), store.listed, showArchived, openId]);

export function initGroups(groupHooks) {
  hooks = { ...hooks, ...groupHooks };
}

export const askGroups = () => send(groupsMessage());

export function enterGroup(id) {
  openId = id;
  chat = null;
  send(groupMessage(id));
}

export function leaveGroups() {
  openId = null;
  chat = null;
}

export function onGroups(message) {
  store.list = groupsOf(message);
  store.listed = true;
  for (const id of [...store.chats.keys()]) if (!store.list.some((group) => group.id === id)) store.chats.delete(id);
  if (openId !== null && !store.list.some((group) => group.id === openId)) {
    hooks.go({ name: 'list' });
  }
}

export function onGroup(view) {
  if (!view || view.id === undefined) return;
  const known = store.list.some((group) => group.id === view.id);
  store.list = known ? store.list.map((group) => (group.id === view.id ? view : group)) : [...store.list, view];
  if (saving && ((saving.id !== null && saving.id === view.id) || (saving.id === null && !saving.known.includes(view.id) && view.name === saving.name))) {
    const done = saving;
    saving = null;
    closeDialog();
    if (done.id === null) hooks.openGroup(view.id);
  }
}

export function onGroupChat(message) {
  if (!message || !Array.isArray(message.messages) || !groupChatApplies(openId, message)) return false;
  store.chats.set(message.id, mergeChat(store.chats.get(message.id) || [], message.messages));
  if (chat) chat.sendingSince = 0;
  hooks.refresh();
  return true;
}

const groupById = (id) => store.list.find((group) => group.id === id) || null;
const timeText = (at) => new Date(at).toLocaleTimeString(language(), { hour: '2-digit', minute: '2-digit' });

function groupAvatar(group, size) {
  const members = membersOf(group, hooks.bots());
  const byId = new Map(members.map((bot) => [bot.id, bot]));
  const face = groupFace(members.map((bot) => bot.id));
  const working = group.working || [];
  const mood = (id) => (working.includes(id) ? 'working' : 'idle');
  if (face.layout === 'row') {
    const overlap = Math.round(size * FACE_OVERLAP);
    return h('span', { class: 'group-faces', style: `height:${size}px` }, ...face.ids.map((id, index) => h('span', { class: 'group-face', style: index ? `margin-left:-${overlap}px` : '' }, hooks.stillMascot(byId.get(id), mood(id), size))));
  }
  const cell = Math.round(size * 0.55);
  return h(
    'span',
    { class: 'group-faces grid', style: `width:${cell * 2}px;height:${cell * 2}px` },
    ...face.ids.map((id) => hooks.stillMascot(byId.get(id), mood(id), cell)),
    h('span', { class: 'group-more', style: `width:${cell}px;height:${cell}px;font-size:${Math.max(7, Math.floor(cell * 0.5))}px` }, `+${face.more}`),
  );
}

export function groupsNav() {
  const bots = hooks.bots();
  const shown = visibleGroups(store.list);
  const archived = archivedGroups(store.list);
  if (!bots.length && !store.list.length) return [];
  const row = (group) => {
    const current = hooks.onPage() && openId === group.id;
    return h(
      'button',
      { class: `session-row bot-row group-row${current ? ' active' : ''}${group.archived ? ' archived' : ''}`, type: 'button', 'aria-current': String(current), dataset: { group: String(group.id) }, title: group.name, onclick: () => hooks.openGroup(group.id) },
      h('span', { class: 'group-slot' }, groupAvatar(group, 18)),
      h('span', { class: 'session-name' }, group.name),
      groupWorking(group) && !group.archived ? h('span', { class: 'group-working', role: 'img', 'aria-label': t('Working') }) : null,
    );
  };
  const head = h(
    'div',
    { class: 'groups-head' },
    h('span', { class: 'caps' }, t('Groups')),
    h('button', { class: 'icon-button', type: 'button', disabled: !bots.length || store.list.length >= MAX_GROUPS, title: t('New group'), 'aria-label': t('New group'), onclick: () => openEditor(null) }, svg(ICON_PLUS)),
  );
  const toggle = archived.length
    ? h('button', { class: 'groups-archived', type: 'button', 'aria-expanded': String(showArchived), onclick: () => { showArchived = !showArchived; hooks.repaint(); } }, t('Archived · {count}', { count: archived.length }))
    : null;
  return [head, ...shown.map(row), toggle, ...(showArchived ? archived.map(row) : [])].filter(Boolean);
}

function pill(text, tone) {
  return h('div', { class: `group-pill ${tone}`, role: 'status' }, tone === 'busy' ? h('span', { class: 'bot-dotpulse' }) : null, h('span', null, text));
}

function userBubble(message, members) {
  const parts = mentionSegments(message.text, members).map((segment) => (segment.mention ? h('span', { class: 'group-mention', style: segment.bot ? `color:${hooks.botColor(segment.bot)}` : '' }, segment.text) : segment.text));
  return h('div', { class: 'bot-msg user', dataset: { message: String(message.id) } }, h('div', { class: 'bot-bubble' }, parts));
}

function botMessageNode(message, members) {
  const reference = message.bot || { id: 0, name: '' };
  const member = members.find((bot) => bot.id === reference.id) || { id: reference.id };
  const name = reference.name || member.name || '';
  const color = member.name ? hooks.botColor(member) : colorOf(`bot-${reference.id}`);
  const mood = messageMood(message, hooks.now());
  const failed = message.status === 'failed';
  const base = `bot-msg bot group-msg${failed ? ' failed' : ''}`;
  if (message.status === 'queued') {
    return h('div', { class: `${base} queued`, dataset: { message: String(message.id), mood } }, h('span', { class: 'group-queued-face' }, hooks.stillMascot(member, mood, 36), h('span', { class: 'group-queued-dot' })), pill(t('{name} is busy with another run and will answer next', { name }), 'wait'));
  }
  if (message.status === 'thinking') {
    return h('div', { class: `${base} thinking`, dataset: { message: String(message.id), mood } }, hooks.liveMascot('chat', member, mood, 36), pill(t('{name} is thinking…', { name }), 'busy'));
  }
  return h(
    'div',
    { class: base, dataset: { message: String(message.id), mood } },
    hooks.stillMascot(member, mood, 36),
    h(
      'div',
      { class: 'bot-msg-body' },
      h('div', { class: 'bot-msg-head' }, h('strong', { style: `color:${color}` }, name), h('span', { class: 'bots-when' }, timeText(message.at)), message.cost ? h('span', { class: 'bots-when' }, money(message.cost)) : null),
      h('div', { class: `bot-text${failed ? ' t-red' : ''}` }, failed ? hubText(message.text) : message.text),
    ),
  );
}

function messageNode(message, members) {
  if (message.author === 'user') return userBubble(message, members);
  if (message.author === 'coordinator') return h('div', { class: 'group-note', dataset: { message: String(message.id) } }, hubText(message.text));
  return botMessageNode(message, members);
}

function groupHeader(group) {
  const working = groupWorking(group);
  const clear = async () => {
    const sure = await confirm({ title: t('Clear the chat of {name}?', { name: group.name }), text: t('Its messages are removed. The bots keep their notes.'), action: t('Clear'), danger: true });
    if (sure) send(groupChatClearMessage(group.id));
  };
  const chip = h('span', { class: 'bots-chip static' }, h('span', { class: 'bots-chip-dot', style: `background:${working ? 'var(--color-waiting)' : 'var(--color-done)'}` }), plural(group.members.length, t('member'), t('members')));
  const spent = h('div', { class: 'bot-spend' }, h('div', { class: 'bot-spend-line' }, h('strong', null, money(group.spentToday || 0)), h('span', { class: 'bots-when' }, ` ${t('today')}`)));
  const buttons = [chip, spent, h('button', { class: 'button', type: 'button', onclick: () => openEditor(group) }, t('Edit')), h('button', { class: 'link-button', type: 'button', onclick: clear }, t('Clear'))];
  return h(
    'header',
    { class: 'bots-head bot-head' },
    h('span', { class: 'group-slot head' }, groupAvatar(group, 52)),
    h('div', { class: 'bots-headline' }, h('h1', { class: 'bots-title' }, group.name), h('div', { class: 'bots-subtitle' }, groupLine(group, hooks.bots()))),
    h('div', { class: 'bots-actions' }, ...buttons),
  );
}

function fit(box) {
  box.style.height = 'auto';
  box.style.height = `${Math.min(box.scrollHeight, 160)}px`;
}

function hidePicker() {
  chat.options = [];
  chat.index = 0;
  chat.picker.hidden = true;
  chat.picker.replaceChildren();
  chat.input.setAttribute('aria-expanded', 'false');
  chat.input.removeAttribute('aria-activedescendant');
}

function choose(option) {
  const box = chat.input;
  const caret = box.selectionStart === null ? box.value.length : box.selectionStart;
  const before = insertMention(box.value.slice(0, caret), option.name);
  box.value = before + box.value.slice(caret);
  box.setSelectionRange(before.length, before.length);
  fit(box);
  hidePicker();
  box.focus();
}

function drawPicker() {
  const group = groupById(openId);
  const lead = group ? group.lead : null;
  chat.picker.replaceChildren(
    ...chat.options.map((option, index) =>
      h(
        'div',
        { class: `group-option${index === chat.index ? ' active' : ''}`, id: `group-option-${index}`, role: 'option', 'aria-selected': String(index === chat.index), onmousedown: (event) => { event.preventDefault(); choose(option); } },
        option.bot ? hooks.stillMascot(option.bot, 'idle', 24) : h('span', { class: 'group-everyone' }),
        h('span', { class: 'group-option-name', style: `color:${option.bot ? hooks.botColor(option.bot) : 'var(--color-accent)'}` }, option.name),
        option.bot ? (option.bot.id === lead ? h('span', { class: 'group-option-note' }, t('lead')) : null) : h('span', { class: 'group-option-note' }, t('all {count}', { count: group ? group.members.length : 0 })),
      ),
    ),
  );
  chat.picker.hidden = false;
  chat.input.setAttribute('aria-expanded', 'true');
  chat.input.setAttribute('aria-activedescendant', `group-option-${chat.index}`);
}

function updatePicker() {
  const group = groupById(openId);
  const box = chat.input;
  const caret = box.selectionStart === null ? box.value.length : box.selectionStart;
  const options = group && !box.disabled ? mentionOptions(box.value.slice(0, caret), membersOf(group, hooks.bots())) : [];
  if (!options.length) {
    if (!chat.picker.hidden) hidePicker();
    return;
  }
  chat.options = options;
  chat.index = Math.min(chat.index, options.length - 1);
  drawPicker();
}

function sendChat() {
  const group = groupById(openId);
  if (!group || chat.input.disabled) return;
  const problem = validateGroupSay(chat.input.value);
  if (problem) {
    chat.problem.textContent = problem;
    return;
  }
  chat.problem.textContent = '';
  const text = chat.input.value;
  chat.input.value = '';
  fit(chat.input);
  hidePicker();
  chat.sendingSince = Date.now();
  send(groupSayMessage(group.id, text));
  paintGroup();
}

function buildChat(group) {
  const log = h('div', { class: 'bot-log', role: 'log', 'aria-live': 'polite' });
  const input = h('textarea', { class: 'bot-input', rows: '1', spellcheck: 'false', role: 'combobox', 'aria-autocomplete': 'list', 'aria-expanded': 'false', 'aria-controls': 'group-mentions', 'aria-label': t('Message the group {name}', { name: group.name }), placeholder: t('Message the group {name}', { name: group.name }) });
  const picker = h('div', { class: 'group-mentions', id: 'group-mentions', role: 'listbox', 'aria-label': t('Mention a bot'), hidden: true });
  const problem = h('p', { class: 'bots-problem', role: 'alert' });
  const hint = h('p', { class: 'bots-hint bot-hint', role: 'status' });
  const sendButton = h('button', { class: 'bot-send', type: 'button', 'aria-label': t('Send') }, svg(ICON_ARROW_UP));
  const head = h('div', { class: 'bot-chat-head' });
  const root = h('div', { class: 'bot-chat group-chat' }, head, log, h('div', { class: 'bot-composer group-composer' }, picker, problem, hint, h('div', { class: 'bot-composer-box' }, input, sendButton)));
  const built = { root, head, log, input, picker, sendButton, hint, problem, signature: '', headSignature: '', fresh: true, options: [], index: 0, sendingSince: 0 };
  sendButton.addEventListener('click', sendChat);
  input.addEventListener('input', () => { fit(input); built.index = 0; updatePicker(); });
  input.addEventListener('click', updatePicker);
  input.addEventListener('blur', () => { if (chat === built && !built.picker.hidden) hidePicker(); });
  input.addEventListener('keydown', (event) => {
    if (event.isComposing) return;
    const open = !picker.hidden && built.options.length > 0;
    if (open && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      event.preventDefault();
      built.index = (built.index + (event.key === 'ArrowDown' ? 1 : built.options.length - 1)) % built.options.length;
      drawPicker();
      return;
    }
    if (open && (event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey) {
      event.preventDefault();
      choose(built.options[built.index]);
      return;
    }
    if (open && event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      hidePicker();
      return;
    }
    if (event.key !== 'Enter' || event.shiftKey) return;
    event.preventDefault();
    sendChat();
  });
  return built;
}

export function paintGroup() {
  const group = groupById(openId);
  const host = $('bots-view');
  if (!group) {
    if (!chat) host.replaceChildren(h('p', { class: 'bots-note' }, t('Loading…')));
    return;
  }
  if (!chat) {
    chat = buildChat(group);
    hooks.dropMascots('page');
    host.replaceChildren(chat.root);
  }
  const members = membersOf(group, hooks.bots());
  const messages = store.chats.get(group.id) || [];
  const headSignature = JSON.stringify([group, members.map((bot) => [bot.id, bot.name, bot.avatarSeed, bot.avatarColor]), language()]);
  if (chat.headSignature !== headSignature) {
    chat.headSignature = headSignature;
    hooks.dropMascots('page');
    chat.head.replaceChildren(groupHeader(group));
  }
  const logSignature = JSON.stringify([messages, members.map((bot) => [bot.id, bot.name, bot.avatarSeed, bot.avatarColor]), language(), Math.floor(hooks.now() / RESPONDED_TICK_MS)]);
  if (chat.signature !== logSignature) {
    chat.signature = logSignature;
    const near = chat.log.scrollHeight - chat.log.scrollTop - chat.log.clientHeight < NEAR_BOTTOM_PX;
    hooks.dropMascots('chat');
    const nodes = messages.length ? messages.map((message) => messageNode(message, members)) : [h('p', { class: 'bots-note bot-empty' }, t('Say something to the group. Mention @name to pick who answers, or @everyone for all.'))];
    chat.log.replaceChildren(...nodes);
    if (near || chat.fresh) chat.log.scrollTop = chat.log.scrollHeight;
    chat.fresh = false;
  }
  const sending = chat.sendingSince > 0 && Date.now() - chat.sendingSince < SENDING_MS;
  const blocked = groupChatBlocked(group, sending);
  chat.input.disabled = blocked;
  chat.sendButton.disabled = blocked;
  chat.hint.textContent = groupChatHint(group);
  if (blocked && !chat.picker.hidden) hidePicker();
}

export function tickGroups() {
  if (chat && chat.sendingSince > 0 && Date.now() - chat.sendingSince >= SENDING_MS) {
    chat.sendingSince = 0;
    paintGroup();
  }
}

function pickRow(editor, bot) {
  const { form } = editor;
  const checked = form.members.includes(bot.id);
  const full = !checked && form.members.length >= MAX_GROUP_MEMBERS;
  const box = h('input', { class: 'group-check', type: 'checkbox', checked, disabled: full, dataset: { bot: String(bot.id) }, onchange: () => { toggleMember(form, bot.id); editor.problem = ''; editor.draw(); } });
  box.checked = checked;
  return h('label', { class: `group-pick${checked ? ' on' : ''}` }, box, hooks.stillMascot(bot, 'idle', 28), h('span', { class: 'group-pick-name', style: `color:${hooks.botColor(bot)}` }, bot.name));
}

function leadChips(editor) {
  const { form } = editor;
  const members = hooks.bots().filter((bot) => form.members.includes(bot.id));
  if (!members.length) return h('p', { class: 'bots-hint' }, t('Choose members first'));
  return h(
    'div',
    { class: 'group-leads', role: 'group', 'aria-label': t('Lead'), dataset: { field: 'lead' } },
    ...members.map((bot) => h('button', { class: 'group-lead', type: 'button', 'aria-pressed': String(form.lead === bot.id), onclick: () => { form.lead = form.lead === bot.id ? null : bot.id; editor.problem = ''; editor.draw(); } }, hooks.stillMascot(bot, 'idle', 24), h('span', { style: `color:${hooks.botColor(bot)}` }, bot.name))),
  );
}

function openEditor(group) {
  const bots = hooks.bots();
  const editor = { form: group ? groupFormOf(group) : emptyGroupForm(), search: '', problem: '', draw: () => {} };
  const { form } = editor;
  const name = h('input', { class: 'field', type: 'text', spellcheck: 'false', value: form.name, maxlength: String(MAX_GROUP_NAME), 'aria-label': t('Name'), placeholder: t('Content team'), dataset: { field: 'name' }, oninput: (event) => { form.name = event.target.value; } });
  const instructions = h('textarea', { class: 'field group-instructions', spellcheck: 'false', 'aria-label': t('Instructions'), placeholder: t('How should the bots work together?'), dataset: { field: 'instructions' }, oninput: (event) => { form.instructions = event.target.value; } }, form.instructions);
  const count = h('span', { class: 'bots-hint' });
  const search = h('input', { class: 'field', type: 'search', spellcheck: 'false', 'aria-label': t('Search bots'), placeholder: t('Search bots'), oninput: (event) => { editor.search = event.target.value; editor.draw(); } });
  const list = h('div', { class: 'group-picks', role: 'group', 'aria-label': t('Members'), dataset: { field: 'members' } });
  const leads = h('div', { class: 'group-lead-box' });
  const problem = h('p', { class: 'bots-problem', role: 'alert' });
  editor.draw = () => {
    count.textContent = t('{count} selected', { count: form.members.length });
    const shown = filterBots(bots, editor.search);
    list.replaceChildren(...(shown.length ? shown.map((bot) => pickRow(editor, bot)) : [h('p', { class: 'bots-note' }, t('No bots match'))]));
    leads.replaceChildren(leadChips(editor));
    problem.textContent = editor.problem;
  };
  const submit = () => {
    const found = validateGroupForm(form, store.list, bots, group ? group.id : null);
    editor.problem = found ? found.message : '';
    problem.textContent = editor.problem;
    if (found) {
      const dialog = $('dialog');
      const control = dialog.querySelector(`[data-field="${found.field}"]`);
      const target = control && (found.field === 'members' ? control.querySelector('input') || search : found.field === 'lead' ? control.querySelector('button') : control);
      if (target) target.focus();
      return;
    }
    saving = { id: group ? group.id : null, name: form.name.trim(), known: store.list.map((one) => one.id) };
    send(group ? updateGroupMessage(group.id, form) : saveGroupMessage(form));
    askGroups();
  };
  const remove = async () => {
    $('dialog').classList.remove('group-dialog');
    const sure = await confirm({ title: t('Delete the group {name}?', { name: group.name }), text: t('Its chat is removed. The bots are not touched.'), action: t('Delete'), danger: true });
    if (!sure) return;
    send(deleteGroupMessage(group.id));
    hooks.go({ name: 'list' });
    askGroups();
  };
  const archive = () => {
    send(group.archived ? restoreGroupMessage(group.id) : archiveGroupMessage(group.id));
    closeDialog();
    askGroups();
  };
  const field = (caption, control) => h('div', { class: 'bots-field' }, h('span', { class: 'caps' }, caption), control);
  const body = [
    field(t('Name'), name),
    field(t('Instructions'), instructions),
    h('div', { class: 'bots-field' }, h('div', { class: 'group-label' }, h('span', { class: 'caps' }, t('Members')), count), search, list),
    h('div', { class: 'bots-field' }, h('span', { class: 'caps' }, t('Lead')), leads, h('p', { class: 'bots-hint' }, t('The lead reads each message and decides who answers. Mention @name to pick, or @everyone for all.'))),
    problem,
  ];
  const actions = [
    group ? h('button', { class: 'button warn group-delete', type: 'button', onclick: remove }, svg(ICON_TRASH), h('span', null, t('Delete'))) : null,
    group ? h('button', { class: 'button group-archive', type: 'button', onclick: archive }, group.archived ? t('Restore') : t('Archive')) : null,
    h('button', { class: 'button', type: 'button', onclick: () => closeDialog() }, t('Cancel')),
    h('button', { class: 'button primary', type: 'button', onclick: submit }, group ? t('Save') : t('Create group')),
  ].filter(Boolean);
  const dialog = openDialog(group ? t('Edit group') : t('New group'), body, actions);
  dialog.classList.add('group-dialog');
  dialog.addEventListener('close', () => { dialog.classList.remove('group-dialog'); saving = null; }, { once: true });
  editor.draw();
  name.focus();
}

export const newGroup = () => openEditor(null);
