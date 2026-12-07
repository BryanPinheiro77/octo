import { t } from './i18n.js';

// Mirrors orkai::transcribe. The UI test pins these to the Rust constants.
export const ENGINES = [
  ['faster-whisper', 'Faster Whisper'],
  ['whisper-cpp', 'whisper.cpp'],
];

export const MODELS = ['tiny', 'base', 'small', 'medium', 'large-v3', 'large-v3-turbo'];

export const COMPUTES = [
  ['auto', t('Automatic')],
  ['gpu', t('Graphics card')],
  ['cpu', t('Processor')],
];

export const SHORTCUTS = ['<ctrl>+<shift>+space', '<ctrl>+<shift>+d', '<ctrl>+<alt>+space', '<ctrl>+<alt>+d'];

const TOKENS = { '<ctrl>': 'Ctrl', '<shift>': 'Shift', '<alt>': 'Alt', '<cmd>': 'Cmd' };

export function shortcutLabel(shortcut) {
  return shortcut
    .split('+')
    .map((part) => TOKENS[part] || part.replace(/^./, (first) => first.toUpperCase()))
    .join(' + ');
}
