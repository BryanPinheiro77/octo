import { t } from './i18n.js';

// Mirrors orkai::transcribe. The UI test pins the engines, computes and the
// Faster Whisper model list to the Rust constants.
export const ENGINES = [
  ['faster-whisper', 'Faster Whisper'],
  ['whisper-cpp', 'whisper.cpp'],
];

// The models each engine offers, smallest and fastest first. Faster Whisper
// matches the core's list; whisper.cpp names its own ggml sizes.
export const MODELS = {
  'faster-whisper': ['tiny', 'base', 'small', 'medium', 'large-v3', 'large-v3-turbo'],
  'whisper-cpp': ['tiny', 'base', 'small', 'medium', 'large-v3-turbo'],
};

export const DEFAULT_MODEL = 'base';

export function modelsFor(engine) {
  return MODELS[engine] || MODELS['faster-whisper'];
}

export const COMPUTES = [
  ['auto', t('Automatic')],
  ['gpu', t('Graphics card')],
  ['cpu', t('Processor')],
];

// A short, common set for the language multi-select. Each name is written in
// its own language, so it reads the same whatever the app language is. Whisper
// knows many more; leaving all of these off lets it detect the language.
export const LANGS = [
  ['en', 'English'],
  ['pt', 'Português'],
  ['es', 'Español'],
  ['fr', 'Français'],
  ['de', 'Deutsch'],
  ['it', 'Italiano'],
  ['nl', 'Nederlands'],
  ['ru', 'Русский'],
  ['zh', '中文'],
  ['ja', '日本語'],
  ['ko', '한국어'],
  ['hi', 'हिन्दी'],
  ['ar', 'العربية'],
];

const BLUETOOTH_DRIVER = /@System32\\drivers\\[^;]*;%1\s*([^%]*)%0\s*;/i;

// The microphone choices: the default first, then each device once. Windows
// lists a microphone once per audio driver under the same name, and Bluetooth
// headsets carry a driver string with a line break in it. The value stays the
// exact name the sidecar matches; only the label is tidied.
export function micChoices(mics, defaultLabel) {
  const seen = new Set(['']);
  const choices = [['', defaultLabel]];
  for (const mic of mics || []) {
    if (!mic || typeof mic.name !== 'string' || seen.has(mic.name)) continue;
    seen.add(mic.name);
    const label = mic.name.replace(BLUETOOTH_DRIVER, '$1 ').replace(/\s+/g, ' ').trim();
    choices.push([mic.name, label || mic.name]);
  }
  return choices;
}

export const BARS = 5;

// Keep the latest microphone levels, newest last, one per bar, so the bars
// scroll like a small waveform. Each level is clamped to 0..1.
export function pushLevel(levels, level) {
  const value = Number.isFinite(level) ? Math.min(1, Math.max(0, level)) : 0;
  return [...levels, value].slice(-BARS);
}

// The height of each bar as a fraction of the pill, never flat so silence
// still shows the bars.
export function barHeights(levels) {
  const padded = [...Array(Math.max(0, BARS - levels.length)).fill(0), ...levels];
  return padded.map((level) => Math.round((0.18 + level * 0.82) * 100) / 100);
}

const MAC = /Mac|iPhone|iPad/.test(globalThis.navigator?.platform || globalThis.navigator?.userAgent || '');

export const MODIFIERS = ['<ctrl>', '<alt>', '<shift>', '<cmd>'];

const MODIFIER_KEYS = { Control: '<ctrl>', Alt: '<alt>', AltGraph: '<alt>', Shift: '<shift>', Meta: '<cmd>', OS: '<cmd>' };

const NAMED = {
  Space: '<space>',
  Enter: '<enter>',
  Tab: '<tab>',
  Backspace: '<backspace>',
  Escape: '<esc>',
  ArrowUp: '<up>',
  ArrowDown: '<down>',
  ArrowLeft: '<left>',
  ArrowRight: '<right>',
};

// One pressed key as the token pynput reads: "<ctrl>", "<f9>", "<space>",
// "d", "5". Letters and digits come from the physical key, so Shift+1 is
// still "1". Null for a key the hotkey listener cannot name.
export function tokenOf(event) {
  if (MODIFIER_KEYS[event.key]) return MODIFIER_KEYS[event.key];
  if (NAMED[event.key]) return NAMED[event.key];
  if (event.code === 'Space' || event.key === ' ') return '<space>';
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(event.key)) return `<${event.key.toLowerCase()}>`;
  const code = /^(?:Key([A-Z])|Digit([0-9]))$/.exec(event.code || '');
  if (code) return (code[1] || code[2]).toLowerCase();
  if (typeof event.key === 'string' && event.key.length === 1 && event.key !== ' ') return event.key.toLowerCase();
  return null;
}

const FUNCTION_KEY = /^<f([1-9]|1[0-9]|2[0-4])>$/;

// The chord for a set of keys pressed together, modifiers first, or null
// when it would not make a safe global shortcut: one key alone only when it is
// a modifier or a function key, otherwise at least one of Ctrl, Alt, Shift or
// Win/Cmd and at most one other key.
export function chordOf(tokens) {
  const unique = [...new Set(tokens)];
  const mods = MODIFIERS.filter((mod) => unique.includes(mod));
  const keys = unique.filter((token) => !MODIFIERS.includes(token));
  if (unique.length === 1) return mods.length || FUNCTION_KEY.test(keys[0]) ? unique[0] : null;
  if (!mods.length || keys.length > 1) return null;
  return [...mods, ...keys].join('+');
}

const CAPS = { '<ctrl>': 'Ctrl', '<alt>': MAC ? 'Option' : 'Alt', '<shift>': 'Shift', '<cmd>': MAC ? 'Cmd' : 'Win', '<space>': 'Space', '<enter>': 'Enter', '<tab>': 'Tab', '<backspace>': 'Backspace', '<esc>': 'Esc', '<up>': '↑', '<down>': '↓', '<left>': '←', '<right>': '→' };

// The label on each keycap of a chord, in order: "<ctrl>+<cmd>" gives
// ["Ctrl", "Win"] on Windows.
export function keycaps(shortcut) {
  if (!shortcut) return [];
  return shortcut.split('+').map((part) => CAPS[part] || CAPS[`<${part}>`] || part.replace(/^<([a-z0-9]+)>$/, '$1').toUpperCase());
}

export function shortcutLabel(shortcut) {
  return shortcut ? keycaps(shortcut).join(' + ') : t('Not set');
}
