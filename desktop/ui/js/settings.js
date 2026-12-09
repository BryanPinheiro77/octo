import { ACCENT_DEFAULT, ACCENT_PRESETS, HUE_MAX, hexToRgb, hueOf, normalizeHex, rgbToHex, withHue } from './accent.js';
import { $, floating, h, storage, svg } from './dom.js';
import { closeDialog, closeMenu, confirm, menuItem, menuShown, openDialog, openMenu } from './dialogs.js';
import { clampWarn } from './handoff.js';
import { alive, installKind, joinArgs, kindColor, label, soundFlip, soundOn, splitArgs, volumeChanges } from './format.js';
import { LANGUAGES, language, setLanguage, t } from './i18n.js';
import { ICON_BELL, ICON_BELL_OFF, ICON_CHECK, ICON_CHEVRON_DOWN, ICON_COPY } from './icons.js';
import { choose, hideTip, motion, reducedMotion, rise, settle, slideThumb } from './motion.js';
import { NOTES, noteBlock } from './notes.js';
import { profilesSection, profilesSignature } from './profilesview.js';
import { agents, state } from './state.js';
import { ACCENT_KEY, DEFAULT_THEME, KAI_KEY, KAI_ON, OLD_THEME, THEME_KEY, accentChoice, applyAccent, applyTheme, kaiChoice, shownAccent, shownTheme, themeChoice } from './theme.js';
import { toast } from './toast.js';
import { channel, invoke } from './transport.js';
import { BARS, ENGINES, COMPUTES, LANGS, DEFAULT_MODEL, MODIFIERS, barHeights, chordOf, keycaps, micChoices, modelsFor, pushLevel, shortcutLabel, tokenOf } from './transcribe.js';

const CHANNELS = ['R', 'G', 'B'];
const CHANNEL_MAX = 255;
const THEMES = [
  ['octo', t('Octo')],
  ['gray', t('Gray')],
  ['light', t('Light')],
  ['old', t('Old')],
  ['system', t('System')],
];
const TUNNELS = [
  ['cloudflare', 'Cloudflare'],
  ['tailscale', 'Tailscale'],
];
const CHIME_GAP_MS = 1300;
const PREVIEW_DELAY_MS = 150;
const POPOVER_CLOSE_MS = 220;
const POPOVER_GAP = 6;
const POPOVER_MARGIN = 8;

let current = null;
let acked = null;
let saves = 0;
let dragging = false;
let hovering = false;
let dismissed = false;
let closeTimer = 0;
let previewTimer = 0;
let liveInstalls = new Map();
let openAgent = () => {};
let openBots = () => {};
const pendingInstalls = new Map();
let shownSection = 'Appearance';
let update = null;
let shownProfiles = '';

export { accentChoice, applyTheme, kaiChoice, themeChoice };

const commandKey = (kind) => `${kind === 'antigravity' ? 'agy' : kind}_command`;
const argsKey = (kind) => `${kind === 'antigravity' ? 'agy' : kind}_args`;
const mono = (text) => h('span', { class: 'mono-inline' }, text);

function setTheme(choice) {
  storage.set(THEME_KEY, choice === DEFAULT_THEME ? null : choice);
  applyTheme();
  render();
}

function setKai(on) {
  storage.set(KAI_KEY, on ? KAI_ON : null);
  applyTheme();
  render();
}

function storeAccent(hex) {
  storage.set(ACCENT_KEY, hex === ACCENT_DEFAULT ? null : hex);
  applyAccent();
}

function setAccent(hex) {
  storeAccent(hex);
  render();
}

function paintAccent(host) {
  const accent = shownAccent();
  const rgb = hexToRgb(accent);
  for (const swatch of host.querySelectorAll('.accent-swatch')) swatch.setAttribute('aria-pressed', String(swatch.dataset.color === accent));
  host.querySelectorAll('.accent-channel').forEach((input, index) => {
    if (input !== document.activeElement) input.value = String(rgb[index]);
  });
  const hex = host.querySelector('.accent-hex');
  if (hex && hex !== document.activeElement) hex.value = accent.toUpperCase();
  const well = host.querySelector('.accent-well');
  if (well && well !== document.activeElement) well.value = accent;
  const hue = host.querySelector('.hue-slider');
  if (hue) {
    if (hue !== document.activeElement) hue.value = String(hueOf(accent));
    hue.style.setProperty('--thumb', accent);
  }
}

function previewAccent(hex, host) {
  storeAccent(hex);
  paintAccent(host);
}

function accentChannel(name, index, value, host) {
  const input = h('input', {
    class: 'accent-channel',
    type: 'number',
    min: '0',
    max: String(CHANNEL_MAX),
    value: String(value),
    'aria-label': name,
    oninput: (event) => previewAccent(rgbToHex(hexToRgb(shownAccent()).map((channel, at) => (at === index ? Number(event.target.value) : channel))), host),
    onchange: () => render(),
    onkeydown: (event) => event.key === 'Enter' && event.target.blur(),
  });
  return h('label', { class: 'accent-channel-box' }, h('span', null, name), input);
}

function accentPanel(accent, host) {
  const hue = h('input', {
    class: 'hue-slider',
    type: 'range',
    min: '0',
    max: String(HUE_MAX),
    step: '1',
    value: String(hueOf(accent)),
    style: `--thumb:${accent}`,
    'aria-label': t('Hue'),
    oninput: (event) => previewAccent(withHue(shownAccent(), Number(event.target.value)), host),
    onchange: () => render(),
  });
  const rgb = hexToRgb(accent);
  const reset = h('button', { class: 'button', type: 'button', disabled: !accentChoice(), onclick: () => setAccent(ACCENT_DEFAULT) }, t('Reset to Octo aqua'));
  return h(
    'div',
    { class: 'accent-panel' },
    h('div', { class: 'accent-hue' }, h('span', { class: 'caps' }, t('Hue')), hue),
    h('div', { class: 'accent-channels' }, ...CHANNELS.map((name, index) => accentChannel(name, index, rgb[index], host))),
    reset,
  );
}

function accentControls(locked) {
  const accent = shownAccent();
  const host = h('div', { class: 'accent' });
  const swatches = ACCENT_PRESETS.map((color) =>
    h('button', {
      class: 'accent-swatch',
      type: 'button',
      disabled: locked,
      style: `--swatch:${color}`,
      dataset: { color },
      'aria-pressed': String(color === accent),
      'aria-label': color.toUpperCase(),
      title: color.toUpperCase(),
      onclick: () => setAccent(color),
    }),
  );
  const well = h('input', {
    class: 'accent-well',
    type: 'color',
    value: accent,
    disabled: locked,
    'aria-label': t('Custom color'),
    title: t('Custom color'),
    oninput: (event) => previewAccent(event.target.value, host),
    onchange: (event) => setAccent(event.target.value),
  });
  const hex = h('input', {
    class: 'field accent-hex',
    type: 'text',
    value: accent.toUpperCase(),
    maxlength: '7',
    spellcheck: 'false',
    disabled: locked,
    'aria-label': t('Accent color'),
    onchange: (event) => setAccent(normalizeHex(event.target.value) || accent),
    onkeydown: (event) => event.key === 'Enter' && event.target.blur(),
  });
  host.append(h('div', { class: 'accent-row' }, ...swatches, h('div', { class: 'accent-custom' }, well, hex)));
  if (!locked) host.append(accentPanel(accent, host));
  return host;
}

function accentRow() {
  const locked = shownTheme() === OLD_THEME;
  const description = locked ? t('Not available in the Old theme.') : t('Buttons, focus, the cursor, every highlight of the app and the Kai.');
  return h(
    'div',
    { class: `setting accent-setting${locked ? ' locked' : ''}` },
    h('div', { class: 'setting-text' }, h('span', { class: 'setting-title' }, t('Accent color')), h('span', { class: 'setting-description' }, description)),
    accentControls(locked),
  );
}

function kaiRow() {
  const locked = shownTheme() === OLD_THEME;
  const control = toggle(locked || kaiChoice(), setKai, t('Kai in the sidebar'));
  control.disabled = locked;
  return row(t('Kai in the sidebar'), locked ? t('Always on in the Old theme.') : t('The animated Kai replaces the Octo mark in the sidebar, in any theme.'), control);
}

async function excludeDefender(event) {
  const button = event.currentTarget;
  button.disabled = true;
  try {
    await invoke('defender_exclude');
    toast(t('Octo’s folders were added to the Windows Defender exclusions.'), 'success');
  } catch (err) {
    toast(String(err), 'error');
  } finally {
    button.disabled = false;
  }
}

function defenderBlock() {
  if (!current.defenderAvailable) return null;
  return h(
    'div',
    { class: 'setting stacked' },
    h(
      'div',
      { class: 'setting-text' },
      h('span', { class: 'setting-title' }, t('Windows Defender')),
      h('span', { class: 'setting-description' }, t('Add the folders Octo uses to the Windows Defender exclusions, so scans do not slow its agents down or flag it. Windows asks for administrator permission.')),
    ),
    h('div', { class: 'setting-controls' }, h('button', { class: 'button', type: 'button', onclick: excludeDefender }, t('Add Octo’s folders'))),
  );
}

function islandRow() {
  if (!current.islandAvailable) return null;
  return row(
    t('Island on the screen'),
    t('Hover over the island to see your agents. Drag the pill or the panel header to any edge of your screen.'),
    toggle(current.config.island, (on) => save({ island: on }), t('Island on the screen')),
  );
}

export function segmented(options, value, onPick, label) {
  return h(
    'div',
    { class: 'segmented', role: 'group', 'aria-label': label },
    ...options.map(([option, text]) =>
      h('button', { type: 'button', 'aria-pressed': String(option === value), onclick: (event) => option !== value && choose(event.currentTarget, () => onPick(option)) }, text),
    ),
  );
}

export function toggle(on, onFlip, label) {
  const flip = (event) => {
    event.currentTarget.setAttribute('aria-checked', String(!on));
    settle(() => onFlip(!on));
  };
  return h('button', { class: 'switch', type: 'button', role: 'switch', 'aria-checked': String(on), 'aria-label': label, onclick: flip }, h('span', { class: 'switch-knob' }));
}

export function field(value, placeholder, onSave, classes) {
  return h('input', {
    class: `field ${classes || ''}`,
    type: 'text',
    value,
    placeholder,
    spellcheck: 'false',
    onchange: (event) => onSave(event.target.value),
    onkeydown: (event) => event.key === 'Enter' && event.target.blur(),
  });
}

function row(title, description, control) {
  return h('div', { class: 'setting' }, h('div', { class: 'setting-text' }, h('span', { class: 'setting-title' }, title), h('span', { class: 'setting-description' }, description)), control);
}

function selectField(value, options, onPick, placeholder, label) {
  const current = options.find(([option]) => option === value);
  const button = h(
    'button',
    { class: `select ${current ? '' : 't-muted'}`, type: 'button', 'aria-haspopup': 'menu', 'aria-label': label },
    h('span', { class: 'select-value' }, current ? current[1] : placeholder),
    h('span', { class: 'select-caret', 'aria-hidden': 'true' }, svg(ICON_CHEVRON_DOWN)),
  );
  button.onclick = (event) => {
    event.stopPropagation();
    if (menuShown()) closeMenu();
    else openMenu(button, options.map(([option, text]) => menuItem(text, () => option !== value && onPick(option))), false);
  };
  return button;
}

function keycapRow(shortcut, small = false) {
  const caps = keycaps(shortcut);
  const items = [];
  caps.forEach((cap, index) => {
    if (index) items.push(h('span', { class: 'keycap-plus', 'aria-hidden': 'true' }, '+'));
    items.push(h('kbd', { class: `keycap ${small ? 'small' : ''}` }, cap));
  });
  return items;
}

function shortcutField(value, onSet, label) {
  const button = h(
    'button',
    { class: 'select shortcut-field', type: 'button', 'aria-label': `${label}: ${shortcutLabel(value)}` },
    h('span', { class: 'shortcut-caps' }, ...(value ? keycapRow(value, true) : [h('span', { class: 't-muted' }, t('Not set'))])),
  );
  button.onclick = () => captureShortcut(value, onSet);
  return button;
}

function captureShortcut(value, onSet) {
  const caps = h('div', { class: 'keycaps idle', role: 'status', 'aria-live': 'polite' }, ...keycapRow(value));
  const hint = h('p', { class: 'keycap-hint' }, t('Press one key or a few together, then let go.'));
  const save = h('button', { class: 'button primary', type: 'button', disabled: true }, t('Save'));
  const held = new Set();
  let pressed = [];
  let chord = null;
  const show = (tokens, down) => {
    const shown = chordOf(tokens) || [...MODIFIERS.filter((mod) => tokens.includes(mod)), ...tokens.filter((token) => !MODIFIERS.includes(token))].join('+');
    caps.replaceChildren(...keycapRow(shown));
    caps.classList.toggle('idle', false);
    for (const cap of caps.querySelectorAll('.keycap')) cap.classList.toggle('down', down);
  };
  const sync = (event) => {
    const flags = { '<ctrl>': event.ctrlKey, '<alt>': event.altKey, '<shift>': event.shiftKey, '<cmd>': event.metaKey };
    for (const [mod, on] of Object.entries(flags)) if (!on) held.delete(mod);
  };
  const finish = () => {
    chord = chordOf(pressed);
    show(pressed, false);
    caps.classList.toggle('invalid', !chord);
    hint.classList.toggle('error', !chord);
    hint.textContent = chord ? t('Looks good. Save it, or press other keys.') : t('Use one key like F9 or Ctrl, or Ctrl, Alt, Shift or Win with one more key.');
    save.disabled = !chord;
    pressed = [];
  };
  const onDown = (event) => {
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    if (event.key === 'Escape' && !held.size) {
      closeDialog();
      return;
    }
    sync(event);
    const token = tokenOf(event);
    if (!token) return;
    if (!held.size) pressed = [];
    held.add(token);
    if (!pressed.includes(token)) pressed.push(token);
    caps.classList.remove('invalid');
    hint.classList.remove('error');
    hint.textContent = t('Press one key or a few together, then let go.');
    show(pressed, true);
  };
  const onUp = (event) => {
    event.preventDefault();
    event.stopPropagation();
    sync(event);
    const token = tokenOf(event);
    if (token) held.delete(token);
    if (!held.size && pressed.length) finish();
  };
  const onBlur = () => {
    held.clear();
    if (pressed.length) finish();
  };
  const dialog = openDialog(
    t('Set the shortcut'),
    [h('p', { class: 'dialog-text' }, t('Hold it to dictate while held, or tap it twice to keep dictating until the next tap.')), caps, hint],
    [h('button', { class: 'button', type: 'button', onclick: closeDialog }, t('Cancel')), save],
  );
  dialog.classList.add('shortcut-dialog');
  invoke('transcribe_command', { action: 'pause' }).catch(() => {});
  window.addEventListener('keydown', onDown, true);
  window.addEventListener('keyup', onUp, true);
  window.addEventListener('blur', onBlur);
  save.onclick = () => {
    const picked = chord;
    closeDialog();
    if (picked && picked !== value) onSet(picked);
  };
  dialog.addEventListener(
    'close',
    () => {
      window.removeEventListener('keydown', onDown, true);
      window.removeEventListener('keyup', onUp, true);
      window.removeEventListener('blur', onBlur);
      dialog.classList.remove('shortcut-dialog');
      invoke('transcribe_command', { action: 'resume' }).catch(() => {});
    },
    { once: true },
  );
  save.blur();
}

function langChips(selected, onToggle) {
  return h(
    'div',
    { class: 'tx-langs', role: 'group' },
    ...LANGS.map(([code, name]) => {
      const on = selected.includes(code);
      return h('button', { class: `tx-lang ${on ? 'on' : ''}`, type: 'button', 'aria-pressed': String(on), onclick: () => onToggle(on ? selected.filter((item) => item !== code) : [...selected, code]) }, name);
    }),
  );
}

function section(...body) {
  return h('section', { class: 'settings-section' }, ...body);
}

function renderSound() {
  const on = !current || soundOn(current.config);
  const button = $('sound');
  const name = on ? t('Sound on') : t('Sound off');
  button.replaceChildren(svg(on ? ICON_BELL : ICON_BELL_OFF));
  button.setAttribute('aria-pressed', String(on));
  button.setAttribute('aria-label', name);
  button.title = name;
  paintVolume();
}

function paintVolume() {
  if (!current) return;
  const volume = current.config.notify_volume;
  const off = !soundOn(current.config);
  for (const slider of document.querySelectorAll('.volume-slider')) {
    slider.value = String(volume);
    slider.style.setProperty('--volume', `${volume}%`);
    slider.classList.toggle('off', off);
    slider.setAttribute('aria-valuetext', `${volume}%`);
  }
  for (const value of document.querySelectorAll('.volume-value')) value.textContent = `${volume}%`;
}

async function save(changes) {
  const turn = ++saves;
  current = { ...current, config: { ...current.config, ...changes } };
  renderSound();
  try {
    const saved = await invoke('save_settings', { config: current.config });
    acked = saved;
    if (turn === saves && !dragging) current = saved;
  } catch (err) {
    toast(String(err), 'error');
    if (turn === saves) current = acked;
  }
  renderSound();
  render();
}

function flipSound() {
  if (!current) return;
  save(soundFlip(current.config));
  render();
}

function moveVolume(volume) {
  if (!current) return;
  current = { ...current, config: { ...current.config, ...volumeChanges(current.config, volume) } };
  renderSound();
}

function previewChime() {
  clearTimeout(previewTimer);
  previewTimer = setTimeout(() => invoke('play_chime', { sound: 'waiting' }).catch(() => {}), PREVIEW_DELAY_MS);
}

async function commitVolume(volume) {
  if (!current) return;
  dragging = false;
  await save(volumeChanges(current.config, volume));
  if (soundOn(current.config) && current.config.notify_volume === volume) previewChime();
}

function bindVolume(slider) {
  slider.addEventListener('pointerdown', () => {
    dragging = true;
  });
  slider.addEventListener('input', () => moveVolume(Number(slider.value)));
  slider.addEventListener('change', () => commitVolume(Number(slider.value)));
  return slider;
}

function volumeControl() {
  const slider = bindVolume(h('input', { class: 'volume-slider', type: 'range', min: '0', max: '100', step: '1', 'aria-label': t('Volume') }));
  return h('div', { class: 'volume-control' }, slider, h('span', { class: 'volume-value' }));
}

function usingKeyboard() {
  return $('sound').matches(':focus-visible') || $('sound-volume').matches(':focus-visible');
}

function placePopover() {
  const box = $('sound').getBoundingClientRect();
  const popover = $('sound-popover');
  const beside = document.documentElement.dataset.sidebar === 'collapsed';
  const spot = floating(popover);
  const left = beside ? box.right + POPOVER_GAP : box.left + box.width / 2 - spot.width / 2;
  const top = beside ? box.top + box.height / 2 - spot.height / 2 : box.top - spot.height - POPOVER_GAP;
  spot.moveTo(
    Math.max(POPOVER_MARGIN, Math.min(left, spot.view.width - spot.width - POPOVER_MARGIN)),
    Math.max(POPOVER_MARGIN, Math.min(top, spot.view.height - spot.height - POPOVER_MARGIN)),
  );
}

function openPopover() {
  clearTimeout(closeTimer);
  const popover = $('sound-popover');
  if (!popover.hidden || dismissed) return;
  hideTip();
  $('sound').setAttribute('data-tip-off', '');
  popover.hidden = false;
  placePopover();
}

function closePopover() {
  clearTimeout(closeTimer);
  $('sound-popover').hidden = true;
  $('sound').removeAttribute('data-tip-off');
}

function closeSoon() {
  clearTimeout(closeTimer);
  closeTimer = setTimeout(() => {
    if (!hovering && !dragging && !usingKeyboard()) closePopover();
  }, POPOVER_CLOSE_MS);
}

function initPopover() {
  const bell = $('sound');
  const popover = $('sound-popover');
  const enter = () => {
    hovering = true;
    dismissed = false;
    openPopover();
  };
  const leave = () => {
    hovering = false;
    closeSoon();
  };
  for (const part of [bell, popover]) {
    part.addEventListener('pointerenter', enter);
    part.addEventListener('pointerleave', leave);
    part.addEventListener('focusout', (event) => {
      if (event.relatedTarget === bell || popover.contains(event.relatedTarget)) return;
      dismissed = false;
      if (!hovering && !dragging) closePopover();
    });
  }
  bell.addEventListener('focusin', () => {
    if (bell.matches(':focus-visible')) openPopover();
  });
  bindVolume($('sound-volume'));
  window.addEventListener('pointerup', () => {
    dragging = false;
    if (!hovering && !popover.hidden) closeSoon();
  });
  window.addEventListener('resize', () => {
    if (!popover.hidden) placePopover();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || popover.hidden) return;
    dismissed = true;
    const focusedInside = popover.contains(document.activeElement);
    closePopover();
    if (focusedInside) bell.focus();
  });
}

const installing = (kind) => pendingInstalls.has(kind) || agents().some((agent) => alive(agent) && installKind(agent) === kind);

export function setAgentOpener(open) {
  openAgent = open;
}

export function setBotsOpener(open) {
  openBots = open;
}

async function recheck() {
  try {
    const statuses = await invoke('recheck_agents');
    if (current && JSON.stringify(statuses) !== JSON.stringify(current.agents)) {
      current = { ...current, agents: statuses };
      acked = { ...acked, agents: statuses };
      render();
    }
    return statuses;
  } catch {
    return null;
  }
}

async function installsEnded(kinds) {
  const statuses = await recheck();
  if (!statuses) return;
  for (const kind of kinds) {
    const name = label(kind);
    if (statuses.some((agent) => agent.kind === kind && agent.installed)) toast(t('{name} is installed.', { name }), 'success');
    else toast(t('{name} is still not on PATH. If the install worked, check that its folder is on PATH and restart Octo.', { name }), 'warn');
  }
}

export function watchInstalls(list) {
  for (const [kind, id] of pendingInstalls) {
    const agent = list.find((item) => item.id === id);
    if (!agent) continue;
    pendingInstalls.delete(kind);
    liveInstalls.set(id, kind);
    openAgent(agent);
  }
  const live = new Map(list.filter((agent) => alive(agent) && installKind(agent)).map((agent) => [agent.id, installKind(agent)]));
  const ended = [...liveInstalls].filter(([id]) => !live.has(id)).map(([, kind]) => kind);
  const changed = ended.length > 0 || live.size !== liveInstalls.size;
  liveInstalls = live;
  if (changed) render();
  if (ended.length) installsEnded(ended);
}

async function install(agent) {
  const sure = await confirm({
    title: t('Install {name}?', { name: label(agent.kind) }),
    text: t('This downloads and runs software from the vendor.'),
    code: agent.install,
    action: t('Install'),
  });
  if (!sure) return;
  pendingInstalls.set(agent.kind, null);
  render();
  try {
    pendingInstalls.set(agent.kind, await invoke('install_agent', { kind: agent.kind, session: state.session }));
    watchInstalls(agents());
  } catch (err) {
    pendingInstalls.delete(agent.kind);
    toast(String(err), 'error');
    render();
  }
}

function installCell(agent) {
  if (agent.installed || !agent.install) return h('span', { class: 'agent-install' });
  const busy = installing(agent.kind);
  return h('span', { class: 'agent-install' }, h('button', { class: 'button tiny', type: 'button', disabled: busy, onclick: () => install(agent) }, busy ? t('Installing…') : t('Install')));
}

function agentRow(agent) {
  const { config } = current;
  const status = agent.installed
    ? h('span', { class: 'agent-status' }, h('span', { class: 'status-dot on' }), t('On PATH'))
    : h('span', { class: 'agent-status t-faint' }, h('span', { class: 'status-dot' }), t('Not found'));
  return h(
    'div',
    { class: 'agents-row' },
    h('span', { class: 'agents-name', style: `color:${kindColor(agent.kind)}` }, label(agent.kind)),
    field(config[commandKey(agent.kind)], label(agent.kind), (value) => save({ [commandKey(agent.kind)]: value }), 'agents-command'),
    field(joinArgs(config[argsKey(agent.kind)]), t('No extra arguments'), (value) => save({ [argsKey(agent.kind)]: splitArgs(value) }), 'agents-args'),
    status,
    installCell(agent),
  );
}

function agentsSection() {
  return section(
    h(
      'div',
      { class: 'settings-heading with-text' },
      h('h2', null, t('Agents')),
      h('p', null, t('The program Octo runs for each agent and the extra arguments it passes. Only installed agents can be picked in the task box.')),
    ),
    h('div', { class: 'agents-head' }, h('span', { class: 'caps agents-name' }, t('Agent')), h('span', { class: 'caps agents-command' }, t('Command')), h('span', { class: 'caps agents-args' }, t('Arguments')), h('span', { class: 'caps agent-status' }, t('Status')), h('span', { class: 'agent-install' })),
    ...current.agents.map(agentRow),
  );
}

async function playChimes() {
  try {
    const played = await invoke('play_chime', { sound: 'waiting' });
    if (!played) {
      toast(t('This computer cannot play the chime here.'), 'warn');
      return;
    }
    setTimeout(() => invoke('play_chime', { sound: 'done' }), CHIME_GAP_MS);
  } catch (err) {
    toast(String(err), 'error');
  }
}

async function checkUpdate() {
  update = { checking: true };
  render();
  try {
    update = await invoke('check_update');
    if (update.ready) state.updateReady = update.latest;
  } catch (err) {
    update = { failed: true };
    toast(t('Could not check for updates: {error}', { error: t(String(err)) }), 'warn');
  }
  render();
}

function updateLine() {
  const version = `Octo ${state.version || ''}`.trim();
  if (state.updateReady) return [version, h('span', { class: 'update-note t-green' }, ` · ${t('{version} is ready, restart to use it', { version: state.updateReady })}`)];
  if (!update) return [version];
  if (update.checking) return [version, h('span', { class: 'update-note t-muted' }, ` · ${t('checking…')}`)];
  if (update.failed) return [version, h('span', { class: 'update-note t-muted' }, ` · ${t('could not check')}`)];
  if (update.newer) return [version, h('span', { class: 'update-note t-yellow' }, ` · ${t('{version} available', { version: update.latest })}`)];
  return [version, h('span', { class: 'update-note t-green' }, ` · ${t('up to date')}`)];
}

function appearanceSection() {
  const { config } = current;
  return section(
    h('div', { class: 'settings-heading' }, h('h2', null, t('Appearance'))),
    row(t('Theme'), t('The agent terminals follow the theme too.'), segmented(THEMES, themeChoice(), setTheme, t('Theme'))),
    accentRow(),
    kaiRow(),
    islandRow(),
    row(t('Language'), t('English by default. Applies to the whole app.'), segmented(LANGUAGES.map((entry) => [entry.code, entry.name]), language(), (code) => setLanguage(code, 'settings'), t('Language'))),
    row(
      t('Terminal shell'),
      [t('Used by terminals and'), ' ', mono('!command'), '. ', t('Empty uses {rule}.', { rule: t(current.shellRule) })],
      field(config.shell || '', current.defaultShell, (value) => save({ shell: value.trim() || null }), 'wide'),
    ),
  );
}

function alertsSection() {
  const { config } = current;
  return section(
    h('div', { class: 'settings-heading' }, h('h2', null, t('Alerts'))),
    row(t('Alert when an agent needs you or finishes'), t('Sound, desktop notification and the count in the taskbar title.'), toggle(config.notify, (on) => save({ notify: on }), t('Alerts'))),
    row(
      t('Octo chime'),
      t('Falling tone when an agent waits for you, rising when it finishes. Off plays no sound.'),
      h('div', { class: 'setting-controls' }, h('button', { class: 'link-button', type: 'button', onclick: playChimes }, t('Play')), toggle(config.notify_sound, (on) => save({ notify_sound: on }), t('Octo chime'))),
    ),
    row(t('Warn when a plan is running out'), t('An agent shows a warning, with a way to continue its task in another agent, once its plan passes this percent.'), field(String(config.plan_warn_percent), '80', (value) => save({ plan_warn_percent: clampWarn(value) }), 'narrow')),
    row(t('Continue by itself when a plan is full'), t('When the plan of a working agent reaches 100%, an agent of another plan takes over in the same folder. Once per agent.'), toggle(config.plan_auto_continue, (on) => save({ plan_auto_continue: on }), t('Continue by itself when a plan is full'))),
    row(t('Volume'), soundOn(config) ? t('How loud the chime plays. The volume of the system stays as it is.') : t('The sound is off. Moving this turns it back on.'), volumeControl()),
    h(
      'div',
      { class: 'setting stacked' },
      h(
        'div',
        { class: 'setting-text' },
        h('span', { class: 'setting-title' }, t('Notify command')),
        h('span', { class: 'setting-description' }, t('Runs on every alert, without a shell, with'), ' ', mono('ORKAI_MESSAGE'), ', ', mono('ORKAI_AGENT_NAME'), ' ', t('and more. Killed after 30 s.')),
      ),
      h(
        'div',
        { class: 'setting-fields' },
        field(config.notify_command || '', t('Program'), (value) => save({ notify_command: value.trim() || null }), 'narrow'),
        field(joinArgs(config.notify_args), t('Arguments'), (value) => save({ notify_args: splitArgs(value) }), 'grow'),
      ),
    ),
    defenderBlock(),
  );
}

function phoneSection() {
  const { config } = current;
  return section(
    h('div', { class: 'settings-heading' }, h('h2', null, t('Phone'))),
    row(t('Tunnel'), t('How the phone reaches this computer. End-to-end encrypted either way.'), segmented(TUNNELS, config.pwa_tunnel, (tunnel) => save({ pwa_tunnel: tunnel }), t('Tunnel'))),
    row(t('Local port'), t('The bridge only listens on 127.0.0.1.'), field(String(config.pwa_port), '7470', (value) => save({ pwa_port: Number(value) || 0 }), 'narrow')),
  );
}

function updatesSection() {
  return section(
    h('div', { class: 'settings-heading' }, h('h2', null, t('Updates'))),
    current.storeUpdates
      ? row(`Octo ${state.version || ''}`.trim(), t('The Microsoft Store installs the updates. Running agents are never stopped.'), null)
      : row(
          h('span', null, ...updateLine()),
          t('Updates install on their own, checked by size and SHA-256. Running agents are never stopped.'),
          state.updateReady
            ? h('button', { class: 'button primary', type: 'button', onclick: () => invoke('restart_app') }, t('Restart now'))
            : h('button', { class: 'button', type: 'button', disabled: Boolean(update && update.checking), onclick: checkUpdate }, t('Check now')),
        ),
    h('div', { class: 'settings-heading notes-heading' }, h('h2', null, t('Release notes'))),
    h('div', { class: 'notes' }, NOTES.map((note) => noteBlock(note, note.version === state.version))),
  );
}

let tx = null;
let txMics = null;
let txHistory = [];
let txProgress = null;
let txLoaded = false;
let txMicsAsked = false;
let micLevels = [];
let meterTimer = null;
const METER_EVERY_MS = 1500;

function paintMeter() {
  const heights = barHeights(micLevels);
  for (const meter of document.querySelectorAll('.tx-meter')) {
    [...meter.children].forEach((bar, index) => {
      bar.style.transform = `scaleY(${heights[index]})`;
    });
  }
}

function micMeter() {
  return h('span', { class: 'tx-meter', 'aria-hidden': 'true', title: t('What the microphone hears') }, ...Array.from({ length: BARS }, () => h('i')));
}

function stopMeter() {
  clearInterval(meterTimer);
  meterTimer = null;
  micLevels = [];
}

function keepMeter() {
  const meter = document.querySelector('.tx-meter');
  if (!meter || meter.offsetParent === null || !current) {
    stopMeter();
    return;
  }
  invoke('transcribe_meter', { device: current.config.transcribe_mic || null }).catch(stopMeter);
}

function watchMeter() {
  if (meterTimer) return;
  meterTimer = setInterval(keepMeter, METER_EVERY_MS);
  setTimeout(keepMeter, 0);
}

function copyTranscription(button, text) {
  navigator.clipboard
    .writeText(text)
    .then(() => {
      button.replaceChildren(svg(ICON_CHECK));
      button.classList.add('copied');
      setTimeout(() => {
        button.replaceChildren(svg(ICON_COPY));
        button.classList.remove('copied');
      }, 1400);
    })
    .catch(() => toast(t('Could not copy the transcription.'), 'warn'));
}

async function loadTranscribe(withMics = false) {
  try {
    tx = await invoke('transcribe_status');
    txHistory = await invoke('transcribe_history');
    if (withMics && tx.installed) txMics = await invoke('transcribe_mics');
  } catch (err) {
    toast(String(err), 'error');
  }
  render();
}

async function installTranscribe() {
  txProgress = t('Starting…');
  render();
  const notes = channel((progress) => {
    txProgress = progress.note;
    const line = document.querySelector('.tx-progress');
    if (line) line.textContent = progress.note;
  });
  try {
    await invoke('transcribe_install', { channel: notes });
    toast(t('The transcription engine is installed.'), 'success');
    txMics = null;
    await loadTranscribe(true);
  } catch (err) {
    toast(String(err), 'error');
  } finally {
    txProgress = null;
    render();
  }
}

async function setTranscribeEnabled(on) {
  try {
    const saved = await invoke('transcribe_set_enabled', { on });
    acked = saved;
    current = saved;
    await loadTranscribe();
  } catch (err) {
    toast(String(err), 'error');
    render();
  }
}

async function changeTranscribe(changes, reloadMics = false) {
  await save(changes);
  await loadTranscribe(reloadMics);
}

function languagesOf(raw) {
  return (raw || '')
    .split(',')
    .map((code) => code.trim())
    .filter(Boolean);
}

async function changeEngine(engine) {
  const changes = { transcribe_engine: engine };
  if (!modelsFor(engine).includes(current.config.transcribe_model)) changes.transcribe_model = DEFAULT_MODEL;
  await changeTranscribe(changes, true);
}

async function clearTranscribeHistory() {
  try {
    await invoke('transcribe_clear_history');
    txHistory = [];
    render();
  } catch (err) {
    toast(String(err), 'error');
  }
}

function transcribeHistory() {
  if (!txHistory.length) return h('p', { class: 'setting-description' }, t('Nothing dictated yet.'));
  return h(
    'div',
    { class: 'tx-history' },
    ...txHistory.map((entry) =>
      h(
        'div',
        { class: 'tx-entry' },
        h('div', { class: 'tx-entry-body' }, h('span', { class: 'tx-entry-time caps' }, new Date(entry.at).toLocaleString()), h('span', { class: 'tx-entry-text selectable' }, entry.text)),
        h('button', { class: 'icon-button tx-copy', type: 'button', title: t('Copy'), 'aria-label': t('Copy'), onclick: (event) => copyTranscription(event.currentTarget, entry.text) }, svg(ICON_COPY)),
      ),
    ),
  );
}

function transcribeSection() {
  const { config } = current;
  if (!txLoaded) {
    txLoaded = true;
    txMicsAsked = true;
    loadTranscribe(true);
  }
  const ready = Boolean(tx && tx.installed);
  if (ready && !txMics && !txMicsAsked) {
    txMicsAsked = true;
    loadTranscribe(true);
  }
  const micOptions = micChoices(txMics, t('Default microphone'));
  if (ready) watchMeter();
  const install = txProgress
    ? h('span', { class: 'tx-progress t-muted' }, txProgress)
    : h('button', { class: 'button', type: 'button', onclick: installTranscribe }, ready ? t('Reinstall') : t('Install'));
  return section(
    h(
      'div',
      { class: 'settings-heading with-text' },
      h('h2', null, t('Transcription')),
      h('p', null, t('Dictate with your microphone. The model runs on your machine, in a separate process, and types where your cursor is. Free.')),
    ),
    row(
      t('Transcription engine'),
      t('Faster Whisper is the default and uses the graphics card on NVIDIA. whisper.cpp runs on the processor on any machine.'),
      segmented(ENGINES, config.transcribe_engine, (engine) => changeEngine(engine), t('Transcription engine')),
    ),
    row(
      ready ? t('Installed') : t('Install the engine'),
      t('Downloads a private Python and the chosen engine the first time. Switching engines may download again.'),
      install,
    ),
    row(
      t('Turn on transcription'),
      ready ? t('Keeps the model loaded so dictation starts the instant you press the shortcut.') : t('Install the engine first.'),
      toggle(ready && config.transcribe_enabled, (on) => setTranscribeEnabled(on), t('Turn on transcription')),
    ),
    row(t('Model'), t('Bigger models are more accurate and slower. Downloaded the first time you use them.'), selectField(config.transcribe_model, modelsFor(config.transcribe_engine).map((model) => [model, model]), (model) => changeTranscribe({ transcribe_model: model }), DEFAULT_MODEL, t('Model'))),
    row(t('Run on'), t('Automatic uses the graphics card when it can, otherwise the processor.'), segmented(COMPUTES, config.transcribe_compute, (compute) => changeTranscribe({ transcribe_compute: compute }), t('Run on'))),
    row(t('Shortcut'), t('Hold it to dictate while held, or tap it twice to keep dictating until the next tap. Click to change it.'), shortcutField(config.transcribe_shortcut, (shortcut) => changeTranscribe({ transcribe_shortcut: shortcut }), t('Shortcut'))),
    row(
      t('Microphone'),
      t('Which microphone to record. The bars show what it hears right now.'),
      h('div', { class: 'tx-mic' }, ready ? micMeter() : null, selectField(config.transcribe_mic || '', micOptions, (mic) => changeTranscribe({ transcribe_mic: mic || null }).then(() => { micLevels = []; keepMeter(); }), t('Default microphone'), t('Microphone'))),
    ),
    row(
      t('Languages'),
      t('Pick one to force it, or two to dictate in either. Pick none to detect it on its own.'),
      langChips(languagesOf(config.transcribe_language), (next) => changeTranscribe({ transcribe_language: next.join(',') })),
    ),
    row(
      t('Pill on the screen'),
      t('A small bar that shows dictation and stays on top. Drag it anywhere; double-click it to start or stop.'),
      toggle(config.transcribe_pill, (on) => changeTranscribe({ transcribe_pill: on }), t('Pill on the screen')),
    ),
    h(
      'div',
      { class: 'settings-heading with-text notes-heading' },
      h('h2', null, t('History')),
      h('p', null, t('Every transcription you have made, newest first. Stays on this computer.')),
    ),
    transcribeHistory(),
    txHistory.length ? h('button', { class: 'button', type: 'button', onclick: clearTranscribeHistory }, t('Clear history')) : null,
  );
}

function routinesMovedSection() {
  return h(
    'section',
    { class: 'settings-section' },
    h('div', { class: 'settings-heading with-text' }, h('h2', null, t('Routines')), h('p', null, t('Routines are now Bots. Your routines became bots with the same schedule, and each bot can also chat, remember and ask before it acts.'))),
    h('div', { class: 'routine-bar' }, h('button', { class: 'button primary', type: 'button', onclick: () => openBots() }, t('Open Bots'))),
  );
}

const SECTIONS = { Appearance: appearanceSection, Agents: agentsSection, Profiles: profilesSection, Alerts: alertsSection, Transcription: transcribeSection, Routines: routinesMovedSection, Phone: phoneSection, Updates: updatesSection };

export function pickSection(name) {
  shownSection = name;
}

function showSection(name) {
  if (name === shownSection) return;
  shownSection = name;
  const host = $('settings-view');
  render();
  host.scrollTop = 0;
  if (!reducedMotion()) rise(host.querySelector('.settings-section'), motion('--motion-base'));
}

function nav() {
  return h(
    'nav',
    { class: 'settings-nav' },
    h('h1', { class: 'settings-title' }, t('Settings')),
    ...Object.keys(SECTIONS).map((name) => h('button', { class: 'settings-nav-item', type: 'button', 'aria-current': String(name === shownSection), onclick: () => showSection(name) }, t(name))),
    h('div', { class: 'settings-saved' }, h('span', null, t('Saved to')), h('span', { class: 'settings-path' }, current.path.replace(/([\\/])/g, '$1\u200b'))),
  );
}

export function showProfiles(force = false) {
  if (shownSection !== 'Profiles' || (!force && profilesSignature() === shownProfiles)) return;
  render();
}

function render() {
  const host = $('settings-view');
  if (!current || dragging) return;
  shownProfiles = profilesSignature();
  const scroll = host.scrollTop;
  const onSlider = host.contains(document.activeElement) && document.activeElement.matches('.volume-slider');
  host.replaceChildren(h('div', { class: 'settings' }, nav(), h('div', { class: 'settings-content' }, SECTIONS[shownSection]())));
  host.scrollTop = scroll;
  for (const group of host.querySelectorAll('.segmented')) slideThumb(group);
  paintVolume();
  paintMeter();
  if (onSlider) host.querySelector('.volume-slider')?.focus();
}

async function load() {
  current = await invoke('settings');
  acked = current;
  renderSound();
}

export function initSound() {
  renderSound();
  $('sound').addEventListener('click', flipSound);
  window.__TAURI__?.event?.listen('transcribe', (event) => {
    if (shownSection === 'Transcription' && (event.payload || {}).text !== undefined) loadTranscribe();
  });
  window.__TAURI__?.event?.listen('settings-changed', () => {
    if (dragging) return;
    load().then(render).catch((err) => toast(t('Could not read the settings: {error}', { error: err }), 'error'));
  });
  window.__TAURI__?.event?.listen('transcribe-meter', (event) => {
    const level = (event.payload || {}).level;
    if (!meterTimer || typeof level !== 'number') return;
    micLevels = pushLevel(micLevels, level);
    paintMeter();
  });
  initPopover();
  load().catch((err) => toast(t('Could not read the settings: {error}', { error: err }), 'error'));
}

export async function renderSettings() {
  try {
    await load();
    render();
    recheck();
  } catch (err) {
    toast(t('Could not read the settings: {error}', { error: err }), 'error');
  }
}
