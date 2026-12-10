import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { runInNewContext } from 'node:vm';
import { COLUMNS, USAGE_ALERT, USAGE_WARN, column, duration, elapsed, glyph, kindColor, kindHex, label, usageColor } from '../js/format.js';
import { MOODS, moodOf } from '../js/kai.js';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const rust = (file) => readFileSync(join(REPO, file), 'utf8');
const NOW = 1_760_000_000_000;

function agent(overrides) {
  return {
    id: 1,
    session: 'default',
    name: 'physics-merge',
    kind: 'claude',
    state: 'idle',
    starting: false,
    activity: '',
    startedAt: NOW - 60_000,
    stateSince: NOW - 30_000,
    turnStarted: null,
    lastTurn: null,
    ...overrides,
  };
}

test('duration reproduces the duration_short cases of the Rust TUI', () => {
  const cases = [...rust('src/tui/format.rs').matchAll(/assert_eq!\(duration_short\(([\d_ *]+)\), "([^"]+)"\)/g)];
  assert.ok(cases.length >= 5, 'Rust cases not found');
  for (const [, ms, expected] of cases) {
    const value = ms.replaceAll('_', '').split('*').reduce((product, factor) => product * Number(factor.trim()), 1);
    assert.equal(duration(value), expected, ms);
  }
});

test('usage turns yellow and red at the same percentages as the TUI', () => {
  const theme = rust('src/tui/theme.rs');
  assert.equal(USAGE_WARN, Number(theme.match(/USAGE_WARN_PERCENT: f64 = ([\d.]+)/)[1]));
  assert.equal(USAGE_ALERT, Number(theme.match(/USAGE_ALERT_PERCENT: f64 = ([\d.]+)/)[1]));
  assert.equal(usageColor(USAGE_WARN - 0.1), 'var(--color-done)');
  assert.equal(usageColor(USAGE_WARN), 'var(--color-waiting)');
  assert.equal(usageColor(USAGE_ALERT), 'var(--color-lost)');
});

test('every agent kind keeps the color it has in the TUI', () => {
  const theme = rust('src/tui/theme.rs');
  const names = { claude: 'CLAUDE', codex: 'CODEX', kilo: 'KILO', opencode: 'OPENCODE', antigravity: 'ANTIGRAVITY', grok: 'GROK', qwen: 'QWEN', kimi: 'KIMI', pi: 'PI', cursor: 'CURSOR', kiro: 'KIRO', terminal: 'TERMINAL' };
  for (const [kind, constant] of Object.entries(names)) {
    const [, r, g, b] = theme.match(new RegExp(`pub const ${constant}: Color = Color::Rgb\\((\\d+), (\\d+), (\\d+)\\)`));
    const hex = `#${[r, g, b].map((part) => Number(part).toString(16).padStart(2, '0')).join('')}`;
    assert.equal(kindHex(kind), hex, kind);
    assert.equal(kindColor(kind), `var(--kind-${kind})`, kind);
  }
  const all = rust('src/model.rs').match(/pub const ALL: \[AgentKind; \d+\] = \[([\s\S]*?)\];/)[1].match(/AgentKind::\w+/g).map((name) => name.slice(11).toLowerCase());
  assert.deepEqual(Object.keys(names), all, 'every kind the core knows has its color');
});

test('the dark theme keeps the colors of the TUI and the light theme redefines every one', async () => {
  const { BASE16 } = await import('../js/palette.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const [dark, light] = [css.split(':root {')[1].split('}')[0], css.split(':root[data-theme="light"] {')[1].split('}')[0]];
  const kinds = ['claude', 'codex', 'kilo', 'opencode', 'antigravity', 'grok', 'qwen', 'kimi', 'pi', 'cursor', 'kiro', 'terminal'];
  for (const kind of kinds) {
    assert.ok(dark.includes(`--kind-${kind}: ${kindHex(kind)};`), kind);
    assert.ok(light.includes(`--kind-${kind}:`), kind);
  }
  BASE16.forEach((color, index) => {
    assert.ok(dark.includes(`--ansi-${index}: ${color};`), `ansi ${index}`);
    assert.ok(light.includes(`--ansi-${index}:`), `ansi ${index}`);
  });
  for (const token of ['--color-bg', '--color-text', '--term-bg', '--term-fg']) assert.ok(light.includes(`${token}:`), token);
});

const grayTheme = () => readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8').split(':root[data-theme="gray"] {')[1].split('}')[0];
const grayTokens = () => Object.fromEntries([...grayTheme().matchAll(/(--[\w-]+): (#[0-9a-f]{6});/g)].map(([, name, color]) => [name, color]));

function contrast(first, second) {
  const luminance = (color) => {
    const [r, g, b] = [1, 3, 5].map((at) => Number.parseInt(color.slice(at, at + 2), 16) / 255).map((value) => (value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const [high, low] = [luminance(first), luminance(second)].sort((a, b) => b - a);
  return (high + 0.05) / (low + 0.05);
}

test('the gray theme is dark, on neutral grays with no tint, and keeps the brand colors of the dark theme', () => {
  const tokens = grayTokens();
  assert.match(grayTheme(), /color-scheme: dark;/);
  assert.equal(tokens['--color-bg'], '#282828');
  assert.equal(tokens['--term-bg'], '#1e1e1e');
  assert.equal(Object.keys(tokens).length, 21, 'every other token is inherited from the dark theme');
  for (const brand of ['--color-accent', '--color-accent-ink', '--color-waiting', '--color-waiting-ink', '--color-done', '--color-link', '--kind-claude', '--ansi-2', '--ansi-15']) assert.ok(!(brand in tokens), brand);
  for (const [name, color] of Object.entries(tokens)) {
    if (name === '--color-lost' || name === '--ansi-1') continue;
    assert.ok(color.slice(1, 3) === color.slice(3, 5) && color.slice(3, 5) === color.slice(5, 7), `${name} ${color} has a tint`);
  }
});

test('the red of the gray theme stays readable on its background and its surface', () => {
  const tokens = grayTokens();
  assert.ok(contrast(tokens['--color-lost'], tokens['--color-bg']) >= 4.5, 'on the background');
  assert.ok(contrast(tokens['--color-lost'], tokens['--color-surface']) >= 4.5, 'on the surface');
  assert.ok(contrast('#f04e5c', tokens['--color-surface']) < 4.5, 'the red of the dark theme is the reason gray has its own');
});

test('the theme picker offers octo, gray, light, old and system, and only those reach the page', async (context) => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  const offered = [...settings.match(/const THEMES = \[([\s\S]*?)\];/)[1].matchAll(/\['(\w+)', t\('(\w+)'\)\]/g)].map(([, value, text]) => [value, text]);
  assert.deepEqual(offered, [['octo', 'Octo'], ['gray', 'Gray'], ['light', 'Light'], ['old', 'Old'], ['system', 'System']]);
  const stored = new Map();
  let systemIsLight = false;
  const inline = new Map();
  globalThis.window = {
    localStorage: { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value), removeItem: (key) => stored.delete(key) },
    matchMedia: () => ({ matches: systemIsLight }),
  };
  globalThis.document = { documentElement: { dataset: {}, toggleAttribute: () => false, style: { setProperty: (name, value) => inline.set(name, value), removeProperty: (name) => inline.delete(name) } } };
  context.after(() => {
    delete globalThis.window;
    delete globalThis.document;
  });
  const { applyTheme, themeChoice } = await import('../js/settings.js');
  const applied = (choice, light = false) => {
    if (choice === null) stored.delete('orkai.theme');
    else stored.set('orkai.theme', choice);
    systemIsLight = light;
    applyTheme();
    return document.documentElement.dataset.theme;
  };
  assert.equal(applied('gray'), 'gray');
  assert.equal(themeChoice(), 'gray');
  assert.equal(applied('gray', true), 'gray', 'gray does not follow the system');
  assert.equal(applied(null), 'octo', 'nothing stored is the Octo theme');
  assert.equal(applied('light'), 'light');
  assert.equal(applied('old', true), 'old', 'the look of older versions is one click away');
  assert.equal(applied('system', false), 'octo', 'the system resolves to Octo');
  assert.equal(applied('system', true), 'light', 'the system resolves to light');
  assert.equal(applied('sepia'), 'octo', 'an unknown choice falls back to Octo');
  assert.equal(applied('dark'), 'octo', 'the dark theme of older versions was never stored by name, so the name means nothing');
  const theme = readFileSync(join(REPO, 'desktop/ui/js/theme.js'), 'utf8');
  assert.match(theme, /const THEME_KEY = 'orkai\.theme';/, 'the choice of older versions keeps working');
  const { THEME_CHOICES } = await import('../js/theme.js');
  assert.deepEqual(THEME_CHOICES, offered.map(([value]) => value), 'the island paints the same themes the picker offers');
  const { accentChoice } = await import('../js/settings.js');
  assert.equal(accentChoice(), null, 'no accent chosen is the aqua of the theme');
  applied(null);
  assert.equal(inline.size, 0, 'the stylesheet paints the default accent');
  stored.set('octo.accent', '#FF8A4C');
  applied('gray');
  assert.equal(accentChoice(), '#ff8a4c');
  assert.equal(inline.get('--color-accent'), '#ff8a4c', 'the chosen accent paints over any theme');
  assert.equal(inline.get('--color-accent-ink'), '#0b0c0d', 'the text on a bright accent is dark');
  assert.ok(inline.has('--color-link'), 'links follow the accent');
  applied('old');
  assert.equal(inline.size, 0, 'the Old theme keeps its pink whatever accent was chosen');
  assert.equal(accentChoice(), '#ff8a4c', 'and the choice is still there for the other themes');
  stored.set('octo.accent', 'not a color');
  applied(null);
  assert.equal(inline.size, 0, 'a broken value is ignored');
});

test('the accent math keeps a color readable and a hue change vivid', async () => {
  const { ACCENT_DEFAULT, ACCENT_PRESETS, accentInk, accentLink, hexToRgb, hueOf, normalizeHex, rgbToHex, withHue } = await import('../js/accent.js');
  assert.equal(ACCENT_DEFAULT, '#35fddc');
  assert.equal(ACCENT_PRESETS[0], ACCENT_DEFAULT, 'the first preset is the color of the brand');
  assert.equal(normalizeHex('35FDDC'), '#35fddc');
  assert.equal(normalizeHex(' #AbC '), '#aabbcc');
  assert.equal(normalizeHex('#12345'), null);
  assert.equal(normalizeHex(null), null);
  assert.deepEqual(hexToRgb('#35fddc'), [53, 253, 220]);
  assert.equal(rgbToHex([53, 253, 220]), '#35fddc');
  assert.equal(rgbToHex([300, -4, 'x']), '#ff0000', 'channels typed by hand are clamped');
  assert.equal(accentInk('#35fddc'), '#0b0c0d');
  assert.equal(accentInk('#2f3cc8'), '#ffffff', 'a dark accent gets white text');
  for (const preset of ACCENT_PRESETS) assert.ok(contrast(preset, accentInk(preset)) >= 4.5, `${preset} with its ink`);
  assert.ok(contrast(accentLink('#35fddc', false), '#000000') > contrast('#35fddc', '#000000'), 'a link is lighter than the accent on a dark theme');
  assert.ok(contrast(accentLink('#35fddc', true), '#ffffff') > contrast('#35fddc', '#ffffff'), 'and darker on the light theme');
  const moved = withHue('#35fddc', 20);
  assert.ok(Math.abs(hueOf(moved) - 20) <= 2, `hue ${hueOf(moved)}`);
  assert.ok(Math.abs(hueOf(withHue('#808080', 200)) - 200) <= 2, 'a gray gains enough saturation to show its hue');
});

test('the gray theme has its name in Portuguese', async () => {
  const { translate } = await import('../js/i18n.js');
  assert.equal(translate('pt-BR', 'Gray'), 'Cinza');
  assert.equal(translate('en', 'Gray'), 'Gray');
});

test('the agent screen is only the terminal and its panel, with no message box or hint bar under it', () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  const agentView = html.slice(html.indexOf('<section id="agent-view"'), html.indexOf('</section>', html.indexOf('<section id="agent-view"')));
  assert.doesNotMatch(agentView, /id="queue"|id="tab-status"/, 'no queue box and no hint bar');
  const source = readFileSync(join(REPO, 'desktop/ui/js/agent.js'), 'utf8');
  assert.doesNotMatch(source, /renderStatus|renderQueue|drag to select/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.doesNotMatch(css, /\.tab-status|\.queue-form/, 'their styles went with them');
});

test('scrollbars stay invisible but scrolling still works', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /::-webkit-scrollbar \{ width: 0; height: 0;/, 'no visible scrollbar gutter');
  assert.match(css, /::-webkit-scrollbar-button \{ display: none;/, 'no arrow buttons');
  assert.doesNotMatch(css, /scrollbar-(?:width|color)\s*:/, 'the standard properties make Chromium drop the custom scrollbar');
  assert.doesNotMatch(css, /\.column-body \{[^}]*scrollbar-gutter: stable;/, 'no reserved gutter without a visible bar');
});

test('agents are labelled like the CLI labels them', () => {
  const model = rust('src/model.rs');
  for (const [, kind, text] of model.matchAll(/AgentKind::(\w+) => "([a-z]+)",/g)) {
    assert.equal(label(kind.toLowerCase()), text, kind);
  }
});

test('every agent state lands in exactly one board column', () => {
  const states = [...rust('src/model.rs').matchAll(/AgentState::(\w+) => "([a-z]+)"/g)].map(([, , text]) => text);
  assert.ok(states.length >= 6, 'Rust states not found');
  const keys = COLUMNS.map((def) => def.key);
  for (const state of states) assert.ok(keys.includes(column(agent({ state }))), state);
  assert.equal(column(agent({ state: 'paused' })), 'needs');
  assert.equal(column(agent({ state: 'working' })), 'working');
  assert.equal(column(agent({ state: 'done' })), 'done');
  assert.equal(column(agent({ state: 'lost' })), 'idle');
  assert.equal(column(agent({ state: 'exited' })), 'idle');
  assert.equal(column(agent({ state: 'paused', starting: true })), 'working', 'an agent still starting is busy');
});

function leavesWorkingAndComesBack(published) {
  const columns = published.map(([state, starting = false]) => column(agent({ state, starting })));
  const left = columns.findIndex((name, index) => index > 0 && columns[index - 1] === 'working' && !['working', 'needs'].includes(name));
  return left >= 0 && columns.slice(left).includes('working');
}

test('a launch never goes from Working to another column and back to Working', () => {
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['idle'], ['working'], ['done']]), true, 'the flicker this rule exists for');
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['lost'], ['idle', true], ['working'], ['done']]), true, 'a slow start shown as lost');
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['working'], ['done'], ['working'], ['done']]), true, 'a spinner read as a whole turn');
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['working'], ['done']]), false);
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['working'], ['paused'], ['working'], ['done']]), false, 'asking you something is not leaving the launch');
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['idle']]), false, 'without a task it rests in Idle');
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['working'], ['idle']]), false, 'a launch that never starts working gets out');
  assert.equal(leavesWorkingAndComesBack([['idle', true], ['exited']]), false, 'a crash gets out');
});

test('the column the core tests assert over is the one the board computes', () => {
  const source = rust('tests/pwa_e2e.rs').match(/fn column\(starting: bool, state: AgentState\)[\s\S]*?\n}\n/)[0];
  assert.match(source, /if starting \{\s*return "working";/);
  assert.equal(column(agent({ state: 'idle', starting: true })), 'working');
  const arms = [...source.matchAll(/((?:AgentState::\w+(?: \| )?)+) => "(\w+)"/g)];
  const mapped = arms.flatMap(([, states, name]) => states.split(' | ').map((state) => [state.slice('AgentState::'.length).toLowerCase(), name]));
  assert.equal(mapped.length, 6, 'every state of the core');
  for (const [state, name] of mapped) assert.equal(column(agent({ state })), name, state);
});

test('glyphs match the symbols of the TUI', () => {
  assert.equal(glyph(agent({ state: 'paused' }), 0).text, '‖');
  assert.equal(glyph(agent({ state: 'done' }), 0).text, '✓');
  assert.equal(glyph(agent({ state: 'lost' }), 0).text, '↻');
  assert.equal(glyph(agent({ state: 'exited' }), 0).text, '✗');
  assert.equal(glyph(agent({ state: 'working', kind: 'terminal' }), 0).text, '$');
  assert.ok(glyph(agent({ state: 'working' }), 3).spin);
});

test('a waiting agent counts the time since it started waiting, a terminal its lifetime', () => {
  assert.equal(elapsed(agent({ state: 'paused' }), NOW).text, '30s');
  assert.equal(elapsed(agent({ state: 'working', turnStarted: NOW - 5_000 }), NOW).text, '5s');
  assert.equal(elapsed(agent({ state: 'working', kind: 'terminal' }), NOW).text, '1m00s');
  assert.equal(elapsed(agent({ state: 'exited' }), NOW), null);
});

test('Kai shows the most urgent state among every agent', () => {
  assert.equal(moodOf([]), 'idle');
  assert.equal(moodOf([agent({ state: 'idle' })]), 'idle');
  assert.equal(moodOf([agent({ state: 'lost' }), agent({ state: 'done' })]), 'done');
  assert.equal(moodOf([agent({ state: 'done' }), agent({ state: 'working' })]), 'working');
  assert.equal(moodOf([agent({ state: 'working' }), agent({ state: 'paused' })]), 'needs');
  assert.equal(moodOf([agent({ state: 'lost' })]), 'lost');
  assert.equal(moodOf([agent({ state: 'paused', starting: true })]), 'working');
  for (const mood of ['idle', 'working', 'needs', 'done', 'lost']) assert.ok(MOODS.includes(mood));
});

test('the Kai on the phone picks its state the same way as the one on the desktop', () => {
  const phoneMoodOf = createRequire(import.meta.url)(join(REPO, 'src/pwa/web/model.js')).moodOf;
  assert.match(readFileSync(join(REPO, 'src/pwa/web/app.js'), 'utf8'), /const moodOf = M\.moodOf;/, 'the app uses the mood of the model');
  const states = ['idle', 'working', 'paused', 'done', 'lost', 'exited'];
  for (const first of states) {
    for (const second of states) {
      for (const starting of [false, true]) {
        const list = [agent({ state: first, starting }), agent({ state: second })];
        assert.equal(phoneMoodOf(list), moodOf(list), `${first}${starting ? ' starting' : ''} + ${second}`);
      }
    }
  }
  assert.equal(phoneMoodOf([]), moodOf([]));
  const css = readFileSync(join(REPO, 'src/pwa/web/style.css'), 'utf8');
  for (const mood of MOODS) assert.ok(css.includes(`url("/kai/${mood}.svg")`), mood);
});

test('every mood of Kai has its animation in the stylesheet', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  for (const mood of MOODS) assert.ok(css.includes(`.kai[data-mood="${mood}"]`), mood);
  assert.ok(css.includes('prefers-reduced-motion'), 'motion can be turned off');
});

test('Kai only animates what the compositor runs on its own, so it stays at 60 fps', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const frames = [...css.matchAll(/@keyframes (kai-[\w-]+) \{(.*)\}\s*$/gm)];
  assert.ok(frames.length >= 2, 'Kai keyframes not found');
  for (const [, name, body] of frames) {
    const properties = [...body.matchAll(/([a-z-]+)\s*:/g)].map((match) => match[1]);
    for (const property of properties) assert.ok(['transform', 'opacity'].includes(property), `${name} animates ${property}`);
  }
  const animated = [...css.matchAll(/^([^{}@]*\.kai[^{}]*)\{[^}]*animation:\s*kai-/gm)].map((match) => match[1]);
  assert.ok(animated.length >= 6, 'Kai animations not found');
  for (const selector of animated) {
    for (const part of selector.split(',')) assert.ok(/\.kai-[\w-]+\s*$/.test(part.trim()), `animated inside an svg: ${part.trim()}`);
  }
});

test('every state of the pixel Kai plays its own strip at the pace of the design', async () => {
  const { SLEEP } = await import('../js/kai.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const pace = { idle: '3.6s', working: '0.56s', needs: '0.9s', done: '1.2s', lost: '1.6s', [SLEEP]: '4s' };
  for (const mood of [...MOODS, SLEEP]) {
    const strip = readFileSync(join(REPO, `desktop/ui/kai/${mood}.svg`), 'utf8');
    const width = Number(strip.match(/^<svg [^>]*viewBox="0 0 (\d+) 48"/)[1]);
    const count = width / 48;
    assert.ok(Number.isInteger(count) && count >= 4, `${mood} has ${count} frames`);
    assert.equal(strip.match(/<svg x="/g).length, count, `${mood} frames`);
    assert.ok(strip.includes('shape-rendering="crispEdges"'), `${mood} keeps the pixels sharp`);
    assert.doesNotMatch(strip, /<(script|image|use)\b|href=/, `${mood} draws only shapes`);
    const rule = css.match(new RegExp(`\\.kai\\[data-mood="${mood}"\\] \\.kai-strip \\{([^}]*)\\}`));
    assert.ok(rule, `no strip rule for ${mood}`);
    assert.ok(rule[1].includes(`width: ${count * 100}%`), `${mood} strip width`);
    assert.ok(rule[1].includes(`var(--kai-${mood}, url("kai/${mood}.svg"))`), `${mood} strip image, recolored by the accent when set`);
    assert.ok(rule[1].includes(`kai-strip-${count} ${pace[mood]} steps(${count}, jump-none)`), `${mood} pace`);
    assert.equal(rule[1].includes('infinite'), mood !== 'done', `${mood} loops unless it is the celebration`);
    const shift = ((count - 1) / count) * 100;
    assert.ok(css.includes(`@keyframes kai-strip-${count} { from { transform: translateX(0); } to { transform: translateX(-${shift}%); } }`), `kai-strip-${count} ends on the last frame`);
  }
  assert.match(css, /\.kai\[data-mood="done"\] \.kai-strip \{[^}]*forwards/, 'the celebration stays on its last frame');
  for (const box of ['brand-mascot', 'kai-sleeping']) {
    const [, width, height] = css.match(new RegExp(`\\.${box} \\{[^}]*width: (\\d+)px; height: (\\d+)px`));
    assert.equal(width, height, box);
    assert.equal(Number(width) % 48, 0, `${box} shows whole pixels of the 48 x 48 art`);
  }
  assert.match(css, /\.brand-mascot \{[^}]*width: 96px/, 'the sidebar Kai is twice the art, as asked');
});

test('the colored git diff becomes colored runs without escape codes', async () => {
  const { sgrRuns, BASE16 } = await import('../js/palette.js');
  assert.deepEqual(sgrRuns('plain line'), [{ text: 'plain line', color: null, bold: false, dim: false }]);
  const added = sgrRuns('\x1b[32m+ added\x1b[m');
  assert.deepEqual(added, [{ text: '+ added', color: 'var(--ansi-2)', bold: false, dim: false }]);
  const header = sgrRuns('\x1b[1mdiff --git a/x b/x\x1b[m');
  assert.equal(header[0].bold, true);
  assert.equal(header.map((run) => run.text).join(''), 'diff --git a/x b/x');
  assert.equal(sgrRuns('\x1b[38;5;196mred\x1b[39m')[0].color, 'rgb(255,0,0)');
  assert.equal(sgrRuns('\x1b[38;2;1;2;3mrgb')[0].color, 'rgb(1,2,3)');
  assert.equal(sgrRuns('a\x1b[Kb').map((run) => run.text).join(''), 'ab', 'other escapes are dropped');
  const style = { color: null, bold: false, dim: false };
  sgrRuns('\x1b[31mstarts red', style);
  assert.equal(sgrRuns('and keeps going', style)[0].color, 'var(--ansi-1)', 'a color carries over to the next line');
});

test('alt N opens the agent waiting the longest, then the ones that are done', async () => {
  const { state } = await import('../js/state.js');
  const { nextAttention } = await import('../js/agent.js');
  state.overview = {
    agents: [
      agent({ id: 1, state: 'done', stateSince: NOW - 90_000 }),
      agent({ id: 2, state: 'paused', stateSince: NOW - 10_000 }),
      agent({ id: 3, state: 'paused', stateSince: NOW - 60_000 }),
      agent({ id: 4, state: 'working', stateSince: NOW - 99_000 }),
    ],
  };
  assert.equal(nextAttention(null).id, 3);
  assert.equal(nextAttention(3).id, 2, 'the agent already open is skipped');
  state.overview.agents = state.overview.agents.filter((a) => a.state !== 'paused');
  assert.equal(nextAttention(null).id, 1);
  state.overview.agents = [agent({ id: 5, state: 'idle' })];
  assert.equal(nextAttention(null), null);
});

test('the list groups agents by project in the order the core sends them', async () => {
  const { groupByProject } = await import('../js/format.js');
  const groups = groupByProject([
    agent({ id: 1, project: 'studio/game', color: '#baa6ff' }),
    agent({ id: 2, project: 'acme/web', color: '#8ce2d6' }),
    agent({ id: 3, project: 'studio/game', color: '#baa6ff' }),
  ]);
  assert.deepEqual(
    groups.map((group) => [group.project, group.color, group.agents.map((member) => member.id)]),
    [
      ['studio/game', '#baa6ff', [1, 3]],
      ['acme/web', '#8ce2d6', [2]],
    ],
  );
  assert.deepEqual(groupByProject([]), []);
});

test('the filter of a session narrows every view and a vanished project leaves nothing to show', async () => {
  const { state, visible, currentFilter, setFilter, inSession } = await import('../js/state.js');
  const { emptyFilter, parseFilter, showsNoMatch } = await import('../js/filter.js');
  state.session = 'default';
  state.overview = {
    agents: [
      agent({ id: 1, project: 'acme/web' }),
      agent({ id: 2, project: 'studio/game' }),
      agent({ id: 3, project: 'acme/web' }),
      agent({ id: 4, project: 'lab/infra', session: 'weekend' }),
    ],
  };
  assert.deepEqual(visible().map((a) => a.id), [1, 2, 3]);
  setFilter(parseFilter('project:acme/web'));
  assert.deepEqual(currentFilter().project, ['acme/web']);
  assert.deepEqual(visible().map((a) => a.id), [1, 3]);
  state.overview.agents = state.overview.agents.filter((a) => a.project !== 'acme/web');
  assert.deepEqual(visible().map((a) => a.id), []);
  assert.ok(showsNoMatch(currentFilter(), inSession().length, visible().length));
  setFilter(emptyFilter());
  assert.deepEqual(visible().map((a) => a.id), [2]);
  assert.equal(state.filters.default, undefined);
});

test('every sort puts the agents in its order and keeps the core order for ties', async () => {
  const { sortAgents, SORTS, DEFAULT_SORT } = await import('../js/format.js');
  const ids = (list) => list.map((item) => item.id);
  const list = [
    agent({ id: 1, name: 'beta', state: 'paused', stateSince: NOW - 60_000, changes: { files: 1, insertions: 5, deletions: 5 } }),
    agent({ id: 2, name: 'Alpha', state: 'working', stateSince: NOW - 5_000, changes: { files: 2, insertions: 100, deletions: 1 } }),
    agent({ id: 3, name: 'alpha 10', state: 'paused', stateSince: NOW - 900_000 }),
    agent({ id: 4, name: 'alpha 2', state: 'idle', stateSince: NOW - 20_000, changes: { files: 1, insertions: 10, deletions: 0 } }),
    agent({ id: 5, name: 'gamma', state: 'paused', stateSince: null, startedAt: null }),
    agent({ id: 6, name: 'delta', state: 'paused', starting: true, stateSince: NOW - 1_000_000 }),
  ];
  assert.deepEqual(SORTS, ['manual', 'waiting', 'activity', 'lines', 'name', 'usage']);
  assert.equal(DEFAULT_SORT, 'manual');
  assert.equal(sortAgents(list, 'manual'), list, 'manual leaves the list as it came');
  assert.equal(sortAgents(list, 'junk'), list, 'an unknown sort is manual');
  assert.deepEqual(ids(sortAgents(list, 'waiting')), [3, 1, 5, 2, 4, 6], 'the longest wait first, an unknown wait last of the waiting, the others by last activity');
  assert.deepEqual(ids(sortAgents(list, 'activity')), [2, 4, 1, 3, 6, 5], 'a missing time is the oldest');
  assert.deepEqual(ids(sortAgents(list, 'lines')), [2, 1, 4, 3, 5, 6], 'no changes count as zero and ties keep the core order');
  assert.deepEqual(ids(sortAgents(list, 'name')), [2, 4, 3, 1, 6, 5], 'case apart, numbers by value');
  assert.deepEqual(ids(list), [1, 2, 3, 4, 5, 6], 'the list of the core is left as it was');
});

test('the sort of a session is remembered, defaults to manual and orders what every view shows', async () => {
  const { state, visible, currentSort, setSort } = await import('../js/state.js');
  state.session = 'default';
  state.overview = { agents: [agent({ id: 1, name: 'b', stateSince: NOW - 10_000 }), agent({ id: 2, name: 'a', stateSince: NOW - 20_000 })] };
  assert.equal(currentSort(), 'manual');
  assert.deepEqual(visible().map((a) => a.id), [1, 2]);
  setSort('name');
  assert.equal(currentSort(), 'name');
  assert.deepEqual(visible().map((a) => a.id), [2, 1]);
  state.sorts.default = 'junk';
  assert.equal(currentSort(), 'manual', 'a saved value that is no sort is manual');
  setSort('manual');
  assert.equal(state.sorts.default, undefined);
  const filterbar = readFileSync(join(REPO, 'desktop/ui/js/filterbar.js'), 'utf8');
  assert.match(filterbar, /setSort\(value\);\n\s*change\(\);/, 'picking a sort redraws the views');
  assert.match(filterbar, /openMenu\(\$\('sort-by'\), SORTS\.map\(sortItem\), false\)/, 'the sort opens a menu like the other controls');
  const grid = readFileSync(join(REPO, 'desktop/ui/js/grid.js'), 'utf8');
  assert.match(grid, /currentSort\(\) === DEFAULT_SORT \?/, 'the grid keeps its own order only in manual');
  const drag = readFileSync(join(REPO, 'desktop/ui/js/drag.js'), 'utf8');
  assert.doesNotMatch(drag, /currentSort|sortAgents/, 'the sidebar order the drag edits is not a sort');
});

test('the project the board used to remember becomes a project filter', async () => {
  const { migrateProjects, parseFilter } = await import('../js/filter.js');
  const migrated = migrateProjects({ weekend: 'is:done' }, { default: 'acme/web', weekend: 'lab/infra', broken: 4 });
  assert.deepEqual(parseFilter(migrated.default).project, ['acme/web']);
  assert.equal(migrated.weekend, 'is:done', 'a filter already saved wins');
  assert.ok(!Object.hasOwn(migrated, 'broken'));
});

test('the filter syntax is parsed back into the same filter', async () => {
  const { emptyFilter, formatFilter, parseFilter } = await import('../js/filter.js');
  const filter = parseFilter('fix is:waiting agent:codex project:octo device:"Work PC" has:worktree "login bug" is:needs is:nope agent:');
  assert.deepEqual(filter, { words: ['fix', 'login bug', 'is:nope'], is: ['waiting'], agent: ['codex'], project: ['octo'], device: ['Work PC'], has: ['worktree'], tests: [], usage: [], race: [], text: [] });
  const text = formatFilter(filter);
  assert.equal(text, 'is:waiting agent:codex project:octo device:"Work PC" has:worktree fix "login bug" is:nope');
  assert.deepEqual(parseFilter(text), filter);
  assert.equal(formatFilter(emptyFilter()), '');
  assert.deepEqual(parseFilter(''), emptyFilter());
  assert.deepEqual(parseFilter(null), emptyFilter());
  assert.deepEqual(parseFilter('IS:Done AGENT:Claude').is, ['done']);
});

test('the filter keeps the agents that match every word and every facet', async () => {
  const { filterAgents, parseFilter, toggleFacet, emptyFilter } = await import('../js/filter.js');
  const list = [
    agent({ id: 1, name: 'login-fix', kind: 'codex', state: 'paused', project: 'acme/web', branch: 'orkai/login-fix', device: 'Work PC' }),
    agent({ id: 2, name: 'docs', kind: 'claude', state: 'working', project: 'acme/web', session: 'weekend' }),
    agent({ id: 3, name: 'engine', kind: 'claude', state: 'done', project: 'studio/game' }),
    agent({ id: 4, name: 'shell', kind: 'terminal', state: 'idle', project: 'studio/game', device: 'Laptop' }),
    agent({ id: 5, name: 'boot', kind: 'antigravity', state: 'idle', starting: true, project: 'lab/infra' }),
  ];
  const ids = (text) => filterAgents(list, parseFilter(text)).map((a) => a.id);
  assert.deepEqual(ids(''), [1, 2, 3, 4, 5]);
  assert.deepEqual(ids('is:waiting'), [1]);
  assert.deepEqual(ids('is:working'), [2, 5], 'a starting agent counts as working like on the board');
  assert.deepEqual(ids('is:waiting is:done'), [1, 3], 'values of one facet add up');
  assert.deepEqual(ids('agent:claude project:studio/game'), [3]);
  assert.deepEqual(ids('agent:agy'), [5]);
  assert.deepEqual(ids('project:web'), [1, 2], 'the last part of the project name is enough');
  assert.deepEqual(ids('device:work pc'), [], 'two words are two filters');
  assert.deepEqual(ids('device:"work pc"'), [1]);
  assert.deepEqual(ids('has:worktree'), [1]);
  assert.deepEqual(ids('weekend'), [2], 'the session name is searched');
  assert.deepEqual(ids('GAME shell'), [4], 'every word has to match, in the name, session or project');
  assert.deepEqual(ids('nothing'), []);
  assert.equal(filterAgents(list, emptyFilter()), list, 'no filter keeps the same list');
  assert.deepEqual(toggleFacet(emptyFilter(), 'is', 'idle').is, ['idle']);
  assert.deepEqual(toggleFacet(toggleFacet(emptyFilter(), 'is', 'idle'), 'is', 'idle').is, []);
});

test('each chip counts the agents that match the other filters plus that chip', async () => {
  const { facetCounts, facetOptions, parseFilter } = await import('../js/filter.js');
  const list = [
    agent({ id: 1, kind: 'codex', state: 'paused', project: 'acme/web', branch: 'b' }),
    agent({ id: 2, kind: 'claude', state: 'working', project: 'acme/web' }),
    agent({ id: 3, kind: 'claude', state: 'paused', project: 'studio/game' }),
    agent({ id: 4, kind: 'claude', state: 'done', project: 'studio/game', device: 'Laptop' }),
  ];
  assert.deepEqual(facetOptions(list), { agent: ['codex', 'claude'], project: ['acme/web', 'studio/game'], device: ['Laptop'] });
  const all = facetCounts(list, parseFilter(''));
  assert.deepEqual(all.is, { waiting: 2, working: 1, done: 1 });
  assert.deepEqual(all.agent, { codex: 1, claude: 3 });
  assert.deepEqual(all.has, { worktree: 1 });
  const some = facetCounts(list, parseFilter('is:waiting agent:claude'));
  assert.deepEqual(some.is, { waiting: 1, working: 1, done: 1 }, 'the state counts only look at the agent filter');
  assert.deepEqual(some.agent, { codex: 1, claude: 1 }, 'the agent counts only look at the state filter');
  assert.deepEqual(some.project, { 'studio/game': 1 }, 'a facet without selection counts under both');
  const words = facetCounts(list, parseFilter('game'));
  assert.deepEqual(words.is, { waiting: 1, done: 1 });
  assert.deepEqual(words.project, { 'studio/game': 2 });
});

test('the filters only Octo has are parsed, formatted and matched', async () => {
  const { facetCounts, filterAgents, formatFilter, parseFilter } = await import('../js/filter.js');
  const filter = parseFilter('has:diff tests:fail usage:>80 race:open usage:>5% usage:>101% usage:<3 tests:pass');
  assert.deepEqual(filter.has, ['diff']);
  assert.deepEqual(filter.tests, ['fail']);
  assert.deepEqual(filter.usage, ['>80%', '>5%']);
  assert.deepEqual(filter.race, ['open']);
  assert.deepEqual(filter.words, ['usage:>101%', 'usage:<3', 'tests:pass']);
  assert.deepEqual(parseFilter(formatFilter(filter)), filter);
  assert.equal(formatFilter(parseFilter('usage:>80')), 'usage:>80%');
  const list = [
    agent({ id: 1, kind: 'claude', branch: 'b', changes: { files: 2, insertions: 5, deletions: 1 }, test: 'failed', race: 9 }),
    agent({ id: 2, kind: 'codex', branch: 'c', changes: { files: 0, insertions: 0, deletions: 0 }, test: 'passed', race: 9 }),
    agent({ id: 3, kind: 'qwen', race: 4 }),
    agent({ id: 4, kind: 'claude', test: 'failed' }),
  ];
  const usage = [
    { kind: 'claude', windows: [{ label: '5h', used: 30 }, { label: 'week', used: 85 }] },
    { kind: 'codex', windows: [{ label: '5h', used: 80 }] },
    { kind: 'cursor', windows: [] },
  ];
  const ids = (text) => filterAgents(list, parseFilter(text), usage).map((a) => a.id);
  assert.deepEqual(ids('has:diff'), [1]);
  assert.deepEqual(ids('tests:fail'), [1, 4]);
  assert.deepEqual(ids('usage:>80'), [1, 4], 'the highest window counts and a kind without usage never matches');
  assert.deepEqual(ids('usage:>79%'), [1, 2, 4]);
  assert.deepEqual(ids('usage:>80 usage:>10'), [1, 2, 4], 'two thresholds are alternatives');
  assert.deepEqual(ids('race:open'), [1, 2], 'a lone racer is not waiting for a pick');
  assert.deepEqual(ids('tests:fail race:open'), [1]);
  assert.deepEqual(filterAgents(list, parseFilter('usage:>1')), [], 'without usage numbers nothing matches');
  const all = facetCounts(list, parseFilter(''), usage);
  assert.deepEqual([all.has, all.tests, all.usage, all.race], [{ worktree: 2, diff: 1 }, { fail: 2 }, { '>80%': 2 }, { open: 2 }]);
  const some = facetCounts(list, parseFilter('usage:>10% agent:claude'), usage);
  assert.deepEqual(some.usage, { '>80%': 2, '>10%': 2 });
  assert.deepEqual(some.tests, { fail: 2 });
  assert.deepEqual(facetCounts(list, parseFilter(''), []).usage, {});
});

test('usage:80 is read as usage:>80%, and a race counts every session and needs a worktree', async () => {
  const { facetCounts, filterAgents, formatFilter, moreCount, parseFilter } = await import('../js/filter.js');
  assert.deepEqual(parseFilter('usage:80').usage, ['>80%']);
  assert.deepEqual(parseFilter('usage:80% usage:>80').usage, ['>80%']);
  assert.equal(formatFilter(parseFilter('usage:80')), 'usage:>80%');
  assert.deepEqual(parseFilter('usage:101 usage:<3').words, ['usage:101', 'usage:<3']);
  const here = [agent({ id: 1, session: 'a', branch: 'x', race: 5 }), agent({ id: 2, session: 'a', race: 6, branch: 'y' })];
  const other = [agent({ id: 3, session: 'b', branch: 'z', race: 5 }), agent({ id: 4, session: 'b', race: 6 })];
  const everyone = [...here, ...other];
  const race = parseFilter('race:open');
  assert.deepEqual(filterAgents(here, race).map((a) => a.id), [], 'alone in the session it is not a race');
  assert.deepEqual(filterAgents(here, race, [], everyone).map((a) => a.id), [1], 'a racer in another session keeps it open, and one without a worktree does not');
  assert.deepEqual(facetCounts(here, parseFilter(''), [], everyone).race, { open: 1 });
  const menu = parseFilter('is:waiting has:diff project:octo agent:codex tests:fail usage:80 race:open free');
  assert.equal(moreCount(menu), 6, 'the state chips and free words are not inside the Filters menu');
  assert.equal(moreCount(parseFilter('is:done game')), 0);
});

test('each view keeps its own empty-state node and the filter bar counts once per render', async () => {
  const filterbar = readFileSync(join(REPO, 'desktop/ui/js/filterbar.js'), 'utf8');
  assert.match(filterbar, /export function noMatches\(view\)/);
  assert.equal((filterbar.match(/facetCounts\(/g) || []).length, 2, 'one count for the menu and one for the bar');
  for (const view of ['board', 'list', 'grid']) {
    assert.match(readFileSync(join(REPO, `desktop/ui/js/${view}.js`), 'utf8'), new RegExp(`noMatches\\('${view}'\\)`), view);
  }
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'usage':[\s\S]*?if \(state\.active === null\) renderFilterBar\(\);/, 'the Plan chip appears when the numbers arrive');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.filterbar \{[^}]*flex-wrap: nowrap/, 'the bar is one line');
  assert.match(css, /\.filter-chips \{[^}]*flex-wrap: nowrap[^}]*overflow-x: auto/, 'the chips scroll instead of wrapping');
  const { PT } = await import('../js/i18n.js');
  assert.ok(Object.hasOwn(PT, 'Filters'));
});

test('the filter bar keeps every control on screen at narrow widths and the menu stays inside the window', () => {
  const filterbar = readFileSync(join(REPO, 'desktop/ui/js/filterbar.js'), 'utf8');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const dialogs = readFileSync(join(REPO, 'desktop/ui/js/dialogs.js'), 'utf8');
  assert.equal((filterbar.match(/= entries\(list, filter, counts, options\)/g) || []).length, 1, 'the bar computes the entries once');
  assert.match(css, /\.filterbar \{[^}]*container: filterbar \/ inline-size/, 'the bar answers to its own width');
  assert.match(css, /@container filterbar \(max-width: 900px\) \{[\s\S]*?\.filter-sort-text, \.filter-clear-text, \.focus-toggle-text \{ display: none; \}/, 'the sort label, the clear text and the focus text give way');
  assert.match(css, /@container filterbar \(max-width: 560px\) \{[\s\S]*?\.filter-more-text \{ display: none; \}[\s\S]*?\.filter-chips \{ min-width: \d+px; \}/, 'the chips keep a floor');
  assert.match(css, /\.filter-chips\.fade-end \{[^}]*mask-image/, 'a fade hints that the chips scroll');
  assert.match(filterbar, /classList\.toggle\('fade-end', room > 1 && chips\.scrollLeft < room - 1\)/);
  assert.match(filterbar, /ICON_CLOSE/);
  assert.match(css, /\.menu \{[^}]*overflow-y: auto/, 'a long menu scrolls');
  assert.match(dialogs, /menu\.style\.maxHeight = `\$\{Math\.max\(MENU_MIN_HEIGHT, room\) \/ frame\.scale\}px`;/, 'the menu is bounded to the room under or over its anchor');
});

test('the empty state shows only when a filter hides every agent of a session that has some', async () => {
  const { emptyFilter, parseFilter, showsNoMatch } = await import('../js/filter.js');
  assert.ok(showsNoMatch(parseFilter('is:done'), 3, 0));
  assert.ok(!showsNoMatch(parseFilter('is:done'), 3, 1));
  assert.ok(!showsNoMatch(emptyFilter(), 0, 0), 'a session without agents has its own empty state');
  assert.ok(!showsNoMatch(emptyFilter(), 3, 0));
});

test('the filter bar has a shortcut, texts in both languages and no second project filter', async () => {
  const { PT } = await import('../js/i18n.js');
  for (const text of ['No agents match these filters', 'Filter agents', 'Clear filters', 'Clear']) assert.ok(Object.hasOwn(PT, text), text);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /plain && key === 'k'\) focusFilterBar\(\)/);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.ok(!html.includes('id="project"'));
  assert.ok(html.includes('id="filterbar"'));
});

test('the grid asks for the screens of the running agents, as many as the core answers', async () => {
  const { MAX_PEEK_AGENTS, peekRequest } = await import('../js/grid.js');
  const { MAX_PREVIEW_ROWS } = await import('../js/format.js');
  const actions = rust('src/pwa/actions.rs');
  assert.ok(actions.includes(`MAX_PEEK_AGENTS: usize = ${MAX_PEEK_AGENTS};`), 'same agent limit as the core');
  assert.equal(MAX_PREVIEW_ROWS, Number(actions.match(/MAX_PEEK_ROWS: u16 = (\d+);/)[1]), 'same row limit as the core');
  const list = [
    agent({ id: 1, state: 'working' }),
    agent({ id: 2, state: 'exited' }),
    agent({ id: 3, state: 'lost' }),
    agent({ id: 4, state: 'idle', starting: true }),
    agent({ id: 5, state: 'paused' }),
  ];
  assert.deepEqual(peekRequest(list, 18), { type: 'peek', agents: [1, 5], rows: 18 });
  assert.equal(peekRequest(list.slice(1, 4), 18), null, 'nothing running, nothing to ask');
  const many = Array.from({ length: MAX_PEEK_AGENTS + 6 }, (_, index) => agent({ id: index + 1, state: 'idle' }));
  assert.equal(peekRequest(many, 18).agents.length, MAX_PEEK_AGENTS);
});

test('the grid shows as many agents per screen as the user picks, each with as many lines as fit', async () => {
  const { DEFAULT_GRID_SIZE, GRID_SIZES, MAX_PREVIEW_ROWS, gridShape, previewRows } = await import('../js/format.js');
  assert.deepEqual(GRID_SIZES, ['4', '6', '8', '10', '12', 'all']);
  assert.ok(GRID_SIZES.includes(DEFAULT_GRID_SIZE));
  for (const size of GRID_SIZES.filter((size) => size !== 'all')) {
    const { cols, rows } = gridShape(size);
    assert.equal(cols * rows, Number(size), size);
    assert.ok(cols >= rows, `${size} is laid out wider than tall`);
  }
  assert.equal(gridShape('all'), null, 'all lets the tiles flow');
  assert.equal(gridShape('7'), null);
  assert.equal(previewRows(300, 15), 20);
  assert.equal(previewRows(9000, 15), MAX_PREVIEW_ROWS, 'never more than the core sends');
  assert.equal(previewRows(4, 15), 1);
  assert.equal(previewRows(0, 15), MAX_PREVIEW_ROWS, 'before the first layout it asks for the most');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  const picker = [...html.match(/<div id="grid-size"[\s\S]*?<\/div>/)[0].matchAll(/data-size="([^"]+)"/g)].map((match) => match[1]);
  assert.deepEqual(picker, GRID_SIZES);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.grid \{[^}]*grid-template-columns: repeat\(var\(--grid-cols\)/);
  assert.match(css, /\.grid \{[^}]*grid-auto-rows: calc\(/, 'the picked rows fill the height of the screen');
  assert.doesNotMatch(css, /\.tile-foot/, 'a tile is the terminal with a single line on top');
});

test('grid tiles sit edge to edge and only the title bar carries the status color', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const grid = readFileSync(join(REPO, 'desktop/ui/js/grid.js'), 'utf8');
  assert.match(css, /\.grid \{[^}]*--grid-gap: 1px;/, 'a hairline between tiles instead of a margin');
  assert.doesNotMatch(css.match(/\n\.tile \{[^}]*\}/)[0], /border-radius|border:/, 'a tile is no longer a framed card');
  assert.match(css, /\.tile \{ --tile-tone: var\(--color-text-muted\);/, 'idle and stopped agents stay gray');
  assert.match(css, /\.tile\[data-column="working"\] \{ --tile-tone: var\(--color-working\); \}/, 'a working agent takes the accent');
  assert.match(css, /\.tile\[data-column="needs"\] \{ --tile-tone: var\(--color-waiting\); \}/, 'yellow is only for an agent that needs the user');
  assert.match(css, /:root \{[^}]*--color-working: var\(--color-accent\);/);
  assert.match(css.split(':root[data-theme="old"] {')[1].split('}')[0], /--color-working: var\(--color-waiting\);/, 'the Old theme keeps working agents yellow');
  assert.match(css, /\.tile\[data-column="done"\] \{ --tile-tone: var\(--color-done\); \}/);
  assert.match(css, /\.tile-head \{[^}]*background: color-mix\(in srgb, var\(--tile-tone\)/);
  assert.match(css, /\.tile-name \{[^}]*color: var\(--tile-tone\)/);
  assert.match(css, /\.tile\.live \{[^}]*outline: 1px solid var\(--color-accent\); outline-offset: -1px;/, 'the live ring stays visible on the edge of the grid');
  assert.match(grid, /dataset: \{ agent: String\(agent\.id\), column: column\(agent\) \}/);
  assert.match(grid, /function tileSignature[\s\S]*?agent\.state, agent\.starting/, 'a new status rebuilds the tile with its color');
});

test('arguments typed in the settings become the list the config keeps', async () => {
  const { joinArgs, splitArgs } = await import('../js/format.js');
  assert.deepEqual(splitArgs('--model opus'), ['--model', 'opus']);
  assert.deepEqual(splitArgs('  -c   curl -s -d "$ORKAI_MESSAGE" ntfy.sh/my-topic '), ['-c', 'curl', '-s', '-d', '$ORKAI_MESSAGE', 'ntfy.sh/my-topic']);
  assert.deepEqual(splitArgs(`--title 'two words' ""`), ['--title', 'two words', '']);
  assert.deepEqual(splitArgs(''), []);
  for (const args of [['--model', 'opus'], ['-c', 'echo "hi there"'], ['a b', ''], []]) {
    assert.deepEqual(splitArgs(joinArgs(args)).length, args.length, JSON.stringify(args));
  }
  assert.equal(joinArgs(['-m', 'opencode/big-pickle']), '-m opencode/big-pickle');
  assert.equal(joinArgs(['--title', 'two words']), '--title "two words"');
});

test('the help says the same in English and in Portuguese, and English comes first', async () => {
  const { HELP } = await import('../js/help.js');
  const { LANGUAGES, language } = await import('../js/i18n.js');
  assert.equal(LANGUAGES[0].code, 'en');
  assert.equal(language(), 'en', 'English unless the person picks Portuguese');
  const [en, pt] = [HELP.en, HELP['pt-BR']];
  assert.equal(pt.steps.length, en.steps.length);
  assert.equal(pt.legend.length, en.legend.length);
  assert.deepEqual(pt.legend.map(([mark]) => mark), en.legend.map(([mark]) => mark));
  assert.equal(pt.groups.length, en.groups.length);
  const translated = { '!command': '!comando', 'ctrl click': 'ctrl clique', drag: 'arrastar', 'drag a tab': 'arrastar uma aba', 'right click a tab': 'clique direito na aba' };
  en.groups.forEach(([, rows], index) => {
    const keys = pt.groups[index][1].map(([key]) => key);
    assert.deepEqual(keys, rows.map(([key]) => translated[key] || key));
  });
});

test('the chips of the task box show only the agent and the folder, and still name themselves to a screen reader', async () => {
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.doesNotMatch(composer, /class: 'key'/, 'no label next to the value');
  assert.doesNotMatch(composer, /t\('(who|where)'\)/);
  assert.match(composer, /\$\('who'\)\.setAttribute\('aria-label', `\$\{t\('Who runs the task'\)\}: \$\{label\(who\)\}`\);\n\s*\$\('who'\)\.title = t\('Who runs the task'\);/);
  assert.match(composer, /\$\('where'\)\.setAttribute\('aria-label', `\$\{t\('Where the task runs'\)\}: \$\{currentWhere\(\)\}`\);\n\s*\$\('where'\)\.title = currentWhere\(\);/);
  assert.doesNotMatch(readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8'), /\.chip \.key/);
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['Who runs the task'], 'Quem roda a tarefa');
  assert.equal(PT['Where the task runs'], 'Onde a tarefa roda');
  for (const gone of ['who', 'where']) assert.ok(!Object.hasOwn(PT, gone), `${gone} is no longer a text of the app`);
});

test('the help and the settings no longer point at the who and where labels of the task box', async () => {
  const help = readFileSync(join(REPO, 'desktop/ui/js/help.js'), 'utf8');
  assert.doesNotMatch(help, /key\('(who|where|quem|onde)'\)/);
  assert.ok(help.includes("['Click the folder below the task or press ', key('ctrl L'), '. Each session remembers its own folder.']"));
  assert.ok(help.includes("['Clique na pasta abaixo da tarefa ou aperte ', key('ctrl L'), '. Cada sessão lembra a própria pasta.']"));
  assert.match(readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8'), /\.help-key \{[^}]*white-space: nowrap;/, 'the longer step never breaks ctrl L across two lines');
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.doesNotMatch(settings, /mono\(t\('who'\)\)/);
  const { PT } = await import('../js/i18n.js');
  const sentence = 'The program Octo runs for each agent and the extra arguments it passes. Only installed agents can be picked in the task box.';
  assert.ok(settings.includes(`t('${sentence}')`));
  assert.equal(PT[sentence], 'O programa que o Octo roda para cada agente e os argumentos extras que ele passa. Só os agentes instalados podem ser escolhidos na caixa de tarefa.');
  assert.ok(!Object.hasOwn(PT, 'The program Octo runs for each agent and the extra arguments it passes. Only installed agents show up in'));
});

test('the desktop accent is the aqua of Octo, and the pink of Kai lives on in the Old theme', () => {
  const pink = '#e85eb6';
  assert.match(readFileSync(join(REPO, 'desktop/ui/kai/idle.svg'), 'utf8').toLowerCase(), new RegExp(pink));
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const theme = (name) => css.split(name ? `:root[data-theme="${name}"] {` : ':root {')[1].split('}')[0];
  assert.match(theme(null), /--color-accent: #35fddc;/);
  assert.match(theme(null), /--color-accent-ink: #04201c;/);
  assert.match(theme(null), /--color-bg: #000000;/);
  assert.match(theme('light'), /--color-accent: #12b8a0;/, 'the aqua is darker where the background is white');
  assert.doesNotMatch(theme('gray'), /--color-accent/, 'gray takes the accent of Octo');
  assert.match(theme('old'), new RegExp(`--color-accent: ${pink};`));
  assert.match(theme('old'), /--color-bg: #0e0e13;/, 'the Old theme is the dark theme of the versions before');
  assert.equal(css.match(/--color-accent: #[0-9a-f]{6};/g).length, 3);
  assert.match(readFileSync(join(REPO, 'desktop/ui/octo-mark.svg'), 'utf8').toLowerCase(), /#35fddc/);
  assert.match(readFileSync(join(REPO, 'src/pwa/web/style.css'), 'utf8'), new RegExp(`--color-accent: ${pink};`));
  assert.match(readFileSync(join(REPO, 'site/assets/site.css'), 'utf8'), new RegExp(`--pink: ${pink};`));
  assert.match(rust('src/tui/theme.rs'), /ACCENT: Color = Color::Rgb\(232, 94, 182\);/);
  for (const file of ['desktop/ui/styles.css', 'src/pwa/web/style.css', 'site/assets/site.css', 'site/index.html']) {
    assert.doesNotMatch(readFileSync(join(REPO, file), 'utf8'), /ff5f87/i, file);
  }
});

test('a long line of the help wraps inside its column instead of running over the next one', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const rule = (selector) => css.split(`\n${selector} {`)[1].split('}')[0];
  assert.doesNotMatch(rule('.help-row-text'), /white-space: nowrap/);
  assert.match(rule('.help-row'), /min-height: 30px/);
  assert.doesNotMatch(rule('.help-row'), /[^-]height: 30px/);
});

test('the changes and the test of an agent stay on one line in the list', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const rule = css.split('\n.cell-worktree { display: flex;')[1].split('}')[0];
  assert.match(rule, /white-space: nowrap/);
  const longest = '12 files +1204 −333 ✓ test'.length;
  const monoWidth = 7.2;
  const gaps = 3 * 7;
  assert.ok(Number(rule.match(/ width: (\d+)px/)[1]) >= longest * monoWidth - 3 * monoWidth + gaps, 'room for four digit counts');
});

test('the time on a card and on a tile takes the color of the state of the agent', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  for (const selector of ['.card-time', '.tile-time']) {
    assert.doesNotMatch(css.split(`\n${selector} {`)[1].split('}')[0], /[^-]color:/, selector);
  }
  assert.equal(elapsed(agent({ state: 'paused', lastTurn: 1 }), NOW).tone, 't-yellow');
  assert.equal(elapsed(agent({ state: 'idle', lastTurn: 1 }), NOW).tone, 't-muted');
  assert.equal(elapsed(agent({ state: 'idle', kind: 'terminal' }), NOW).tone, 't-muted');
});

test('the small buttons keep the font of the buttons inside the monospaced foot of a card', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css.split('\n.card-foot {')[1].split('}')[0], /font-family: var\(--font-mono\)/);
  assert.match(css.split('\n.button.tiny {')[1].split('}')[0], /font-family: var\(--font-sans\)/);
});

test('an agent that starts waiting or finishes raises one alert, like in the TUI', async () => {
  const { ALERT_REPEAT_MS, detectAlerts } = await import('../js/alerts.js');
  const app = rust('src/tui/app.rs');
  assert.ok(app.includes(`const ALERT_REPEAT_MS: u64 = ${ALERT_REPEAT_MS.toLocaleString('en').replaceAll(',', '_')};`), 'same repeat window as the TUI');
  const last = new Map();
  const first = detectAlerts(new Map(), [agent({ id: 1, state: 'working' })], null, NOW, last);
  assert.deepEqual(first.alerts, [], 'nothing to compare with yet');
  const agents = [
    agent({ id: 1, state: 'paused' }),
    agent({ id: 2, state: 'done' }),
    agent({ id: 3, state: 'done', kind: 'terminal' }),
    agent({ id: 4, state: 'done' }),
    agent({ id: 5, state: 'done' }),
  ];
  const before = new Map([[1, 'working'], [2, 'working'], [3, 'working'], [4, 'working'], [5, 'done']]);
  const { alerts, states } = detectAlerts(before, agents, 4, NOW, last);
  assert.deepEqual(alerts.map((alert) => [alert.id, alert.state]), [[1, 'paused'], [2, 'done']], 'terminals, the open agent and agents already done stay quiet');
  assert.equal(states.get(5), 'done');
  const again = detectAlerts(new Map([[1, 'working']]), [agent({ id: 1, state: 'paused' })], null, NOW + 1000, last);
  assert.deepEqual(again.alerts, [], 'the same alert is not repeated right away');
  const later = detectAlerts(new Map([[1, 'working']]), [agent({ id: 1, state: 'paused' })], null, NOW + ALERT_REPEAT_MS, last);
  assert.equal(later.alerts.length, 1);
});

test('the window title counts who waits and who finished, like the terminal title of the TUI', async () => {
  const { windowTitle } = await import('../js/alerts.js');
  assert.equal(windowTitle([]), 'Octo');
  const agents = [
    agent({ id: 1, state: 'paused' }),
    agent({ id: 2, state: 'paused' }),
    agent({ id: 3, state: 'done' }),
    agent({ id: 4, state: 'done', kind: 'terminal' }),
    agent({ id: 5, state: 'working' }),
  ];
  assert.equal(windowTitle(agents), '‖2 ✔1 · Octo');
  assert.equal(windowTitle([agent({ state: 'done' })]), '✔1 · Octo');
});

test('the pairing code is drawn from the modules the core encodes', async () => {
  const { qrPath } = await import('../js/pair.js');
  assert.equal(qrPath(['110', '001']), 'M0 0h2v1h-2zM2 1h1v1h-1z');
  assert.equal(qrPath(['000']), '');
});

test('the pairing status and the waiting line follow the bridge', async () => {
  const { phoneStatus, waiting } = await import('../js/pair.js');
  assert.equal(phoneStatus({ enabled: false }), 'off');
  assert.equal(phoneStatus({ enabled: true, phase: 'ready', phones: 2 }), 'connected');
  assert.equal(phoneStatus({ enabled: true, phase: 'ready', phones: 0 }), 'ready');
  assert.equal(phoneStatus({ enabled: true, phase: 'failed' }), 'failed');
  assert.equal(phoneStatus({ enabled: true, phase: 'connecting' }), 'pending');
  assert.match(waiting({ phase: null }).text, /Starting/);
  assert.match(waiting({ phase: 'installing' }).text, /cloudflared/);
  assert.equal(waiting({ phase: 'connecting', tunnel: 'tailscale' }).text, 'Opening the tailscale tunnel…');
  assert.equal(waiting({ phase: 'failed', error: 'no network' }).text, 'no network · retrying');
});

test('the pairing dialog names connected devices and their connection age', async () => {
  const { describeDevice, connectedFor, phoneStatus } = await import('../js/pair.js');
  assert.deepEqual(describeDevice({ agent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_2 like Mac OS X) AppleWebKit/605.1.15 Version/17.0 Mobile Safari/604.1' }),
    { name: 'iPhone', os: 'iOS 17.2', browser: 'Safari 17' });
  assert.deepEqual(describeDevice({ agent: 'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 Chrome/120.0 Mobile Safari/537.36', model: 'Pixel 8', osVersion: '14.0' }),
    { name: 'Pixel 8', os: 'Android 14', browser: 'Chrome 120' });
  assert.deepEqual(describeDevice({ agent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/122.0' }),
    { name: 'Windows computer', os: 'Windows', browser: 'Chrome 122' });
  assert.equal(connectedFor(1000, 1000), 'just now');
  assert.equal(connectedFor(1000, 1000 + 61_000), '1 min');
  assert.equal(connectedFor(1000, 1000 + 3_661_000), '1 h 01 min');
  assert.equal(connectedFor(1000, 1000 + 90_061_000), '1 d 1 h');
  assert.equal(phoneStatus({ enabled: true, phase: 'ready', phones: 1 }), 'connected');
});

test('a phone tab that another tab of the same browser replaced waits for a tap instead of reconnecting', () => {
  const code = rust('src/pwa/server.rs').match(/pub const REPLACED: u16 = (\d+);/)[1];
  assert.match(rust('src/pwa/web/wire.js'), new RegExp(`const REPLACED = ${code};`), 'the phone knows the code the bridge closes with');
  const app = rust('src/pwa/web/app.js');
  const replaced = app.match(/if \(code === Wire\.REPLACED\) \{([\s\S]*?)\n {4}\}/)[1];
  assert.match(replaced, /setLink\('replaced'\);[\s\S]*showPair\('replaced'\);\s+return;/);
  assert.match(app, /replaced: \{[^}]*steps: false, form: false, retry: true/, 'it offers a tap, not the pairing steps');
  assert.doesNotMatch(replaced, /setTimeout|connect\(/, 'reconnecting would replace the other tab in turn, forever');
  assert.match(app, /\['unpaired', 'replaced'\]\.includes\(state\.link\)/, 'coming back to the tab or going online does not take the session back either');
});

test('the test line of an agent says what the TUI says about its last run', async () => {
  const { testLine } = await import('../js/agent.js');
  const base = { command: 'cargo test', startedAt: NOW - 50_000, finishedAt: NOW - 41_000, code: 0 };
  assert.deepEqual(testLine({ ...base, state: 'passed' }, NOW), { mark: '✓', tone: 't-green', text: 'Passed after the last turn · 41s ago' });
  assert.equal(testLine({ ...base, state: 'failed', code: 101 }, NOW).text, 'Failed (exit 101) after the last turn · 41s ago');
  assert.equal(testLine({ ...base, state: 'failed', code: null }, NOW).text, 'Failed after the last turn · 41s ago');
  assert.equal(testLine({ ...base, state: 'running', finishedAt: null }, NOW).tone, 't-yellow');
  assert.match(testLine({ ...base, state: 'untrusted' }, NOW).text, /trusted/);
});

test('paths under the home folder are shown from ~ like in the TUI', async () => {
  const { shortPath } = await import('../js/agent.js');
  const { state } = await import('../js/state.js');
  state.home = 'C:\\Users\\ana';
  assert.equal(shortPath('C:\\Users\\ana\\orkai\\worktrees\\3\\studio'), '~/orkai/worktrees/3/studio');
  assert.equal(shortPath('D:\\work\\app'), 'D:/work/app');
  state.home = '/home/ana';
  assert.equal(shortPath('/home/ana/dev/app'), '~/dev/app');
  state.home = null;
  assert.equal(shortPath('/srv/app'), '/srv/app');
});

test('the composer knows the same slash commands as the TUI, in the same order', async () => {
  const { COMMANDS } = await import('../js/commands.js');
  const complete = rust('src/tui/complete.rs');
  const list = complete.slice(complete.indexOf('pub const COMMANDS'), complete.indexOf('];', complete.indexOf('pub const COMMANDS')));
  const usages = [...list.matchAll(/"(\/[^"]+)"/g)].map((match) => match[1]);
  assert.ok(usages.length >= 20, 'TUI commands not found');
  const desktopOnly = ['/pr'];
  assert.deepEqual(COMMANDS.map(([usage]) => usage).filter((usage) => !desktopOnly.includes(usage)), usages);
});

test('tab fills the suggestion selected in the palette and the arrows move the selection', async () => {
  const { acceptedSuggestion, nextSuggestion } = await import('../js/commands.js');
  assert.equal(acceptedSuggestion('/where <folder>', 'command'), '/where ', 'a command that takes arguments leaves room for them');
  assert.equal(acceptedSuggestion('/quit', 'command'), '/quit');
  assert.equal(acceptedSuggestion('/maestri-chat', 'skill'), '/maestri-chat ', 'a skill always takes arguments');
  assert.equal(nextSuggestion(0, 1, 3), 1);
  assert.equal(nextSuggestion(2, 1, 3), 0, 'down from the last goes back to the first');
  assert.equal(nextSuggestion(0, -1, 3), 2, 'up from the first goes to the last');
  assert.equal(nextSuggestion(0, 1, 0), 0);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /if \(paletteItems\.length\) acceptSuggestion\(paletteItems\[paletteIndex\]\);\n\s*return true;/, 'tab takes the selected one, even when several match');
  assert.match(composer, /onclick: \(\) => acceptSuggestion\(item\)/, 'a click fills the same way');
  assert.match(composer, /class: `palette-item \$\{item\.kind\}\$\{index === paletteIndex \? ' active' : ''\}`/);
  assert.match(composer, /\(event\.key === 'ArrowDown' \|\| event\.key === 'ArrowUp'\) && !event\.ctrlKey && !\$\('palette'\)\.hidden/, 'ctrl+arrows still walk the history');
  assert.match(composer, /if \(word !== paletteWord\) \{\n\s*paletteWord = word;\n\s*paletteIndex = 0;/, 'typing more selects the first match again');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.palette-item:hover, \.palette-item\.active \{ background: var\(--color-border\); \}/);
});

test('a skill in the palette takes the color of the selected agent and a command keeps the text color', () => {
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /kind: 'skill', color: kindColor\(currentWho\(\)\) \}/);
  assert.match(composer, /h\('span', \{ class: 'palette-usage', style: item\.color && `color:\$\{item\.color\}` \}, item\.text\)/);
  assert.doesNotMatch(composer, /kind: 'command', color/);
  assert.match(composer, /setWho\(kinds\[[^\n]*\n\s*renderComposer\(\);\n\s*renderPalette\(\);/, 'shift+tab with the palette open repaints the skills');
  assert.match(composer, /setWho\(kind\);\n\s*closeMenu\(\);\n\s*renderComposer\(\);\n\s*renderPalette\(\);/, 'the who menu with the palette open repaints the skills');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.doesNotMatch(css, /\.palette-item\.skill/, 'the accent no longer paints a skill');
  assert.match(css, /\.palette-usage \{[^}]*color: var\(--color-text\); \}/);
});

test('a slash command is read with its argument, and agent names take the TUI aliases', async () => {
  const { parseCommand, parseKind } = await import('../js/commands.js');
  assert.deepEqual(parseCommand('/race cc,codex fix the login'), { name: 'race', word: 'race', arg: 'cc,codex fix the login' });
  assert.deepEqual(parseCommand('/cd ~/dev'), { name: 'where', word: 'cd', arg: '~/dev' });
  assert.equal(parseCommand('/rm').name, 'kill');
  assert.equal(parseCommand('fix the bug'), null);
  assert.equal(parseCommand('/review\nsecond line'), null, 'a task with several lines is a task');
  const model = rust('src/model.rs');
  for (const [, names, kind] of model.matchAll(/((?:"[a-z]+" \| )*"[a-z]+") => Some\(AgentKind::(\w+)\)/g)) {
    for (const alias of names.split(' | ').map((name) => name.replaceAll('"', ''))) {
      assert.equal(parseKind(alias), kind.toLowerCase(), alias);
    }
  }
});

test('a card sums up its worktree and its tests like the overview of the TUI', async () => {
  const { changeParts, subagentLine, testMark } = await import('../js/format.js');
  assert.equal(changeParts(null), null);
  assert.equal(changeParts({ files: 0, insertions: 0, deletions: 0 }), null, 'nothing changed yet shows the branch');
  assert.deepEqual(changeParts({ files: 4, insertions: 12, deletions: 3 }).map((part) => part.text), ['4 files', '+12', '−3']);
  assert.equal(changeParts({ files: 1, insertions: 2, deletions: 0 })[0].text, '1 file');
  assert.deepEqual(testMark('passed'), { text: '✓ test', tone: 't-green' });
  assert.equal(testMark('failed').tone, 't-red');
  assert.equal(testMark(null), null);
  assert.deepEqual(subagentLine({ role: 'Explore', description: 'Find callers', activity: 'Grep', startedAt: NOW - 12_000 }, NOW), { role: 'Explore', time: '12s', text: 'Find callers · Grep' });
});

test('a card on the board lists every subagent of its agent', () => {
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /const subagents = \(agent\.subagents \|\| \[\]\)\.map\(/);
});

test('the agent terminal reads the raw frames the holder bridge sends, in the same tags as the Rust side', async () => {
  const { ENDED, OUTPUT, SNAPSHOT, decodeFrame } = await import('../js/termwire.js');
  const source = rust('desktop/src/term.rs');
  for (const [name, value] of Object.entries({ OUTPUT, SNAPSHOT, ENDED })) assert.match(source, new RegExp(`pub const ${name}: u8 = ${value};`), name);
  const output = decodeFrame(new Uint8Array([OUTPUT, 0x68, 0x69]).buffer);
  assert.equal(output.kind, 'output');
  assert.deepEqual([...output.data], [0x68, 0x69]);
  const snapshot = decodeFrame([SNAPSHOT, 30, 0, 44, 1, 0x61]);
  assert.deepEqual({ ...snapshot, data: [...snapshot.data] }, { kind: 'snapshot', rows: 30, cols: 300, data: [0x61] });
  assert.deepEqual(decodeFrame(new Uint8Array([ENDED])), { kind: 'ended' });
  assert.equal(decodeFrame(new Uint8Array([SNAPSHOT, 1])), null, 'a cut snapshot is ignored');
  assert.equal(decodeFrame(new Uint8Array([])), null);
  assert.equal(decodeFrame('text'), null);
});

test('links the agent shows by their title survive in the snapshot and are found on screen', async () => {
  const { LINK_RECORD_OSC, findLinks, parseLinkRecord } = await import('../js/termwire.js');
  assert.match(rust('src/termlink.rs'), new RegExp(`pub const LINK_RECORD_OSC: &str = "${LINK_RECORD_OSC}";`));
  const encode = (text) => Buffer.from(text, 'utf8').toString('base64');
  const record = parseLinkRecord(`${encode('https://example.com/ünï')};${encode('the guide ✓')}`);
  assert.deepEqual(record, { url: 'https://example.com/ünï', text: 'the guide ✓' });
  assert.equal(parseLinkRecord('only-one-part'), null);
  assert.equal(parseLinkRecord('%%%;%%%'), null);
  assert.deepEqual(findLinks('read the guide ✓ and the guide ✓ again', [record]), [
    { start: 5, end: 16, url: 'https://example.com/ünï' },
    { start: 21, end: 32, url: 'https://example.com/ünï' },
  ]);
  assert.deepEqual(findLinks('nothing here', [record]), []);
});

test('keys in the agent terminal copy a selection, paste through the browser and reach the agent otherwise', async () => {
  const { keyRoute } = await import('../js/termwire.js');
  const key = (key, mods = {}) => ({ key, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });
  assert.equal(keyRoute(key('c', { ctrlKey: true }), true), 'copy');
  assert.equal(keyRoute(key('c', { ctrlKey: true }), false), 'terminal', 'without a selection ctrl+c interrupts the agent');
  assert.equal(keyRoute(key('C', { ctrlKey: true, shiftKey: true }), true), 'terminal');
  assert.equal(keyRoute(key('v', { ctrlKey: true }), false), 'paste');
  assert.equal(keyRoute(key('Insert', { shiftKey: true }), false), 'paste');
  assert.equal(keyRoute(key('a'), true), 'terminal');
  assert.equal(keyRoute(key('v', { ctrlKey: true }), false, true), 'terminal', 'on a Mac ctrl+v is a key of the agent, which reads the clipboard itself');
  assert.equal(keyRoute(key('Insert', { shiftKey: true }), false, true), 'paste');
});

test('ctrl plus and ctrl minus zoom the agent screen, ctrl zero goes back to the default, and a Mac uses cmd', async () => {
  const { keyRoute } = await import('../js/termwire.js');
  const key = (key, mods = {}) => ({ key, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });
  assert.equal(keyRoute(key('=', { ctrlKey: true }), false), 'zoom-in');
  assert.equal(keyRoute(key('+', { ctrlKey: true, shiftKey: true }), false), 'zoom-in', 'the plus of a keyboard needs shift');
  assert.equal(keyRoute(key('Add', { ctrlKey: true }), false), 'zoom-in', 'the keypad plus');
  assert.equal(keyRoute(key('-', { ctrlKey: true }), false), 'zoom-out');
  assert.equal(keyRoute(key('_', { ctrlKey: true, shiftKey: true }), false), 'zoom-out');
  assert.equal(keyRoute(key('Subtract', { ctrlKey: true }), false), 'zoom-out', 'the keypad minus');
  assert.equal(keyRoute(key('0', { ctrlKey: true }), false), 'zoom-reset');
  assert.equal(keyRoute(key('-'), false), 'terminal', 'a plain minus is typed to the agent');
  assert.equal(keyRoute(key('-', { ctrlKey: true, altKey: true }), false), 'terminal');
  assert.equal(keyRoute(key('=', { metaKey: true }), false, true), 'zoom-in', 'on a Mac it is cmd');
  assert.equal(keyRoute(key('=', { ctrlKey: true }), false, true), 'terminal', 'on a Mac ctrl stays a key of the agent');
  assert.equal(keyRoute(key('toString', { ctrlKey: true }), false), 'terminal', 'only the keys of the map zoom');
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  assert.match(terminal, /if \(this\.zoomable && route\.startsWith\('zoom-'\)\) \{/, 'with focus in the terminal, zoom changes the font');
  assert.match(terminal, /const ZOOM_MIN = 9;\nconst ZOOM_MAX = 24;/);
  assert.match(terminal, /storage\.set\(ZOOM_KEY, String\(next\)\);/, 'the size is kept for the next agent');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /new Terminal\(\$\('terminal'\), terminalHandlers\(appShortcut\), \{ zoomable: true \}\);/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /applyUiZoom\(zoom\)/, 'away from the terminal, the same keys zoom the whole window');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/uizoom.js'), 'utf8'), /--ui-zoom/, 'zoom fills the window instead of leaving a strip at the bottom');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /body \{[^}]*transform: scale\(var\(--ui-zoom\)\);/);
  assert.match(css, /\.app \{[^}]*height: 100%;/);
});

test('files dropped on an agent terminal are typed as paths the way a native terminal types them', async () => {
  const { pathsAsInput } = await import('../js/termwire.js');
  assert.equal(pathsAsInput(['C:\\work\\shot.png']), 'C:\\work\\shot.png ');
  assert.equal(pathsAsInput(['C:\\Users\\me\\My Pictures\\shot (1).png']), '"C:\\Users\\me\\My Pictures\\shot (1).png" ');
  assert.equal(pathsAsInput(['\\\\server\\share\\a b.pdf']), '"\\\\server\\share\\a b.pdf" ');
  assert.equal(pathsAsInput(['/home/me/shot.png']), '/home/me/shot.png ');
  assert.equal(pathsAsInput(["/Users/me/Screen Shot (1) it's $5.png"]), "/Users/me/Screen\\ Shot\\ \\(1\\)\\ it\\'s\\ \\$5.png ");
  assert.equal(pathsAsInput(['C:/a.txt', '/b c.txt']), 'C:/a.txt /b\\ c.txt ', 'every file of one drop goes in one line');
  assert.equal(pathsAsInput([]), '');
  assert.equal(pathsAsInput([null, '', 7]), '', 'what is not a path types nothing');
});

test('an image on the clipboard is found only when there is no text to paste', async () => {
  const { pastedImage } = await import('../js/termwire.js');
  const file = { name: 'image.png' };
  const clipboard = (text, items) => ({ getData: (type) => (type === 'text/plain' ? text : ''), items });
  const image = { kind: 'file', type: 'image/png', getAsFile: () => file };
  const html = { kind: 'string', type: 'text/html', getAsFile: () => null };
  const pdf = { kind: 'file', type: 'application/pdf', getAsFile: () => ({ name: 'a.pdf' }) };
  assert.equal(pastedImage(clipboard('', [html, image])), file);
  assert.equal(pastedImage(clipboard('some text', [image])), null, 'text is pasted as text, as in any terminal');
  assert.equal(pastedImage(clipboard('', [html, pdf])), null);
  assert.equal(pastedImage(clipboard('', [])), null);
  assert.equal(pastedImage(null), null);
});

test('an agent terminal takes dropped files and pasted images, and the task box leaves them to it', () => {
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  assert.match(terminal, /this\.screen\.addEventListener\('paste', \(event\) => this\.onPaste\(event\), true\);/, 'the image is taken before xterm reads the text');
  assert.match(terminal, /this\.handlers\.drops\(\(drop\) => this\.onDrop\(drop\)\);/);
  assert.match(terminal, /this\.host\.dataset\.status === 'live' && this\.host\.contains\(elementAt\(drop\.position\)\)/, 'only the terminal under the pointer takes the files');
  assert.match(terminal, /this\.xterm\.paste\(text\);/, 'paths go as a paste, bracketed when the agent asked for it');
  assert.match(terminal, /this\.handlers\.image\(new Uint8Array\(buffer\)\)/);
  assert.match(terminal, /if \(path && generation === this\.generation\) this\.typePaths\(\[path\]\);/, 'an image saved after the terminal moved on is not typed into another agent');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /invoke\('paste_image', bytes\)/, 'the image travels as raw bytes');
  assert.match(main, /image: pasteImage,\n\s+drops: onFileDrop,/);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /const mine = takesFiles\(\) && !onTerminal\(drop\);/);
  assert.match(composer, /if \(drop\.type === 'drop' && mine\) attach\(drop\.paths\);/);
  const dom = readFileSync(join(REPO, 'desktop/ui/js/dom.js'), 'utf8');
  assert.match(dom, /position\.x \/ window\.devicePixelRatio, position\.y \/ window\.devicePixelRatio/, 'the drop arrives in physical pixels');
  assert.match(rust('desktop/src/link.rs'), /\n\s+paste::paste_image,\n/, 'the window may save a pasted image');
  assert.match(rust('desktop/src/paste.rs'), /InvokeBody::Raw\(bytes\)/);
});

test('a pasted image that is refused says why in the language of the interface', async () => {
  const { translateHub } = await import('../js/i18n.js');
  const paste = rust('desktop/src/paste.rs');
  assert.match(paste, /"this is not an image that can be pasted"/);
  assert.match(paste, /"the image is larger than \{\} MB"/);
  assert.equal(translateHub('pt-BR', 'this is not an image that can be pasted'), 'isto não é uma imagem que possa ser colada');
  assert.equal(translateHub('pt-BR', 'the image is larger than 32 MB'), 'a imagem tem mais de 32 MB');
  assert.equal(translateHub('en', 'the image is larger than 32 MB'), 'the image is larger than 32 MB');
});

test('the agent terminal takes its colors from the theme tokens', async () => {
  const { terminalTheme } = await import('../js/termwire.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const dark = css.split(':root {')[1].split('}')[0];
  const read = (name) => dark.match(new RegExp(`${name}: (#[0-9a-f]{6});`))[1];
  const theme = terminalTheme(read);
  assert.equal(theme.background, read('--term-bg'));
  assert.equal(theme.foreground, read('--term-fg'));
  assert.equal(theme.red, read('--ansi-1'));
  assert.equal(theme.brightWhite, read('--ansi-15'));
  assert.match(theme.selectionBackground, /^#[0-9a-f]{8}$/);
  assert.equal(Object.keys(theme).filter((name) => /^(bright)?[A-Za-z]+$/.test(name) && !['background', 'foreground', 'cursor', 'cursorAccent', 'selectionBackground'].includes(name)).length, 16);
});

test('the real terminal ships inside the app, licensed, and loads before the interface', () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  const scripts = [...html.matchAll(/<script(?: type="module")? src="([^"]+)"><\/script>/g)].map((match) => match[1]);
  assert.deepEqual(scripts.slice(0, -1), ['vendor/xterm/xterm.js', 'vendor/xterm/addon-fit.js', 'vendor/xterm/addon-webgl.js', 'vendor/xterm/addon-web-links.js', 'vendor/xterm/addon-unicode11.js']);
  assert.equal(scripts.at(-1), 'js/main.js');
  assert.match(html, /<link rel="stylesheet" href="vendor\/xterm\/xterm.css">\s*<link rel="stylesheet" href="styles.css">/);
  for (const file of [...scripts, 'vendor/xterm/xterm.css', 'vendor/xterm/LICENSE']) assert.ok(existsSync(join(REPO, 'desktop/ui', file)), file);
  assert.match(readFileSync(join(REPO, 'desktop/ui/vendor/xterm/LICENSE'), 'utf8'), /@xterm\/xterm 5\.5\.0[\s\S]*MIT License/);
  const csp = JSON.parse(rust('desktop/tauri.conf.json')).app.security.csp;
  assert.match(csp, /script-src 'self'(;|$)/, 'the terminal scripts are local files, allowed by the CSP');
  assert.doesNotMatch(html, /class="terminal"/, 'xterm names its own root .terminal, so the frame uses another class');
});

test('every terminal names its session, so a late close never ends the terminal that replaced it', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  for (const command of ['term_input', 'term_resize', 'term_close']) assert.match(main, new RegExp(`invoke\\('${command}', \\{ session`), command);
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  assert.match(terminal, /this\.handlers\.close\(this\.session\)/);
  assert.match(terminal, /else this\.handlers\.close\(session\)|this\.handlers\.close\(session\);\n\s*return;/, 'a terminal closed while it was opening lets its new session go');
  assert.match(rust('desktop/src/term.rs'), /pub fn term_close\(console: State<'_, Console>, session: SessionId\)/);
});

test('a terminal lets go of its own session when it opens another and never of one it does not own', () => {
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  const open = terminal.slice(terminal.indexOf('async open('), terminal.indexOf('\n  }\n', terminal.indexOf('async open(')));
  assert.match(open, /const previous = this\.session;[\s\S]*?if \(previous !== null\) this\.handlers\.close\(previous\);/);
  assert.match(open, /this\.live\.hidden = true;/, 'the back to live button of the last screen does not stay');
  const console = rust('desktop/src/term.rs');
  assert.doesNotMatch(console, /close_current/, 'opening a terminal never ends the one another terminal holds');
  assert.match(console, /sessions: Sessions/);
  assert.match(rust('desktop/src/link.rs'), /PageLoadEvent::Started[\s\S]*?close_all\(\)/, 'a reloaded page lets go of the terminals it left open');
});

test('a terminal whose session ends before any screen arrives opens it again at once', () => {
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  assert.match(terminal, /if \(this\.received\) return;\n\s*this\.host\.dataset\.status = 'ended';\n\s*if \(this\.retry\) \{[\s\S]*?this\.unstick\(this\.generation\);/);
  assert.match(terminal, /unstick\(generation\) \{\n\s*if \(generation !== this\.generation \|\| this\.received\) return;\n\s*this\.open\(this\.agent, false, this\.line\)/, 'only once, and never over a screen it already shows');
  assert.equal(terminal.match(/this\.received = true;/g).length, 2, 'a snapshot or any output counts as a screen');
});

test('an agent terminal says it is connecting instead of staying black, retries once and redraws once shown', () => {
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(terminal, /dataset\.status = 'connecting'/);
  assert.match(css, /\[data-status="connecting"\] > \.term-status \{ display: grid; \}/);
  assert.match(terminal, /CONNECT_RETRY_MS = \d+/);
  assert.match(terminal, /unstick\(generation\)/);
  assert.match(terminal, /requestAnimationFrame\(\(\) => this\.redraw\(\)\)/, 'the first screen is drawn again on the next frame');
  assert.match(terminal, /visibilitychange/, 'a window shown again is redrawn');
  assert.match(terminal, /onContextLoss\(\(\) => \{[\s\S]*?this\.xterm\.refresh/, 'losing WebGL falls back and draws at once');
});

test('a grid tile runs its agent in place: a click makes it the live terminal and a tab opens only from its button', () => {
  const grid = readFileSync(join(REPO, 'desktop/ui/js/grid.js'), 'utf8');
  assert.match(grid, /onclick: \(\) => activate\(agent, handlers\)/);
  assert.equal(grid.match(/handlers\.open\(agent\)/g).length, 1, 'only the open-in-a-tab button opens the tab');
  assert.match(grid, /new Terminal\(live\.host, handlers\.term/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /event\.target\.closest\('\.xterm'\)\) return;/, 'keys typed into a terminal never reach the overview shortcuts');
  assert.match(main, /function gridShortcut[\s\S]*?event\.key === '\]'[\s\S]*?deactivateGrid\(\)/, 'ctrl+] lets go of the tile');
  for (const place of ['function openAgent', 'function openPage', 'function renderView']) {
    const body = main.slice(main.indexOf(place), main.indexOf('\n}\n', main.indexOf(place)));
    assert.match(body, /deactivateGrid\(\)/, `${place} lets the live tile go`);
  }
});

test('the idle column stops at once only the idle agents that are still running', async () => {
  const { idleRunning } = await import('../js/format.js');
  const list = [
    agent({ id: 1, state: 'idle' }),
    agent({ id: 2, state: 'exited' }),
    agent({ id: 3, state: 'lost' }),
    agent({ id: 4, state: 'working' }),
    agent({ id: 5, state: 'idle', starting: true }),
    agent({ id: 6, state: 'idle' }),
  ];
  assert.deepEqual(idleRunning(list).map((entry) => entry.id), [1, 6]);
  assert.deepEqual(idleRunning([]), []);
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /dataset: \{ action: 'stop-all' \}, onclick: stopIdle/);
  assert.match(board, /async function stopIdle\(\) \{[\s\S]*?const sure = await confirm\(\{[\s\S]*?danger: true[\s\S]*?for \(const agent of targets\) send\(\{ type: 'stop', agent: agent\.id \}\)/, 'it asks before stopping');
});

test('once stopped, the idle column removes every stopped agent at once, after asking', async () => {
  const { idleStopped } = await import('../js/format.js');
  const list = [
    agent({ id: 1, state: 'idle' }),
    agent({ id: 2, state: 'exited' }),
    agent({ id: 3, state: 'lost' }),
    agent({ id: 4, state: 'done' }),
    agent({ id: 5, state: 'exited', branch: 'orkai/fix' }),
    agent({ id: 6, state: 'paused' }),
  ];
  assert.deepEqual(idleStopped(list).map((entry) => entry.id), [2, 5], 'interrupted agents stay, they can still be recovered');
  assert.deepEqual(idleStopped([]), []);
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /dataset: \{ action: 'remove-all' \}, onclick: removeStopped/);
  assert.match(board, /removeAll\.hidden = idleStopped\(members\)\.length === 0/, 'it shows up only when something stopped');
  assert.match(board, /async function removeStopped\(\) \{[\s\S]*?const sure = await confirm\(\{[\s\S]*?danger: true[\s\S]*?for \(const agent of targets\) send\(\{ type: 'remove', agent: agent\.id \}\)/, 'it asks before removing');
});

test('an agent outside a worktree shows what is pending in its folder and commits it instead of merging', () => {
  const source = readFileSync(join(REPO, 'desktop/ui/js/agent.js'), 'utf8');
  assert.match(source, /if \(agent\.branch \|\| \(info && info\.changes\)\) parts\.push\(changesSection\(agent, info\)\)/, 'the core sends changes only for a folder inside git');
  assert.match(source, /export async function merge\(agent\) \{\n\s*if \(!agent\.branch\) return commit\(agent\);/, '/merge commits for an agent without a branch');
  assert.match(source, /async function commit\(agent\) \{[\s\S]*?const sure = await confirm\(\{[\s\S]*?if \(sure\) send\(\{ type: 'merge', agent: agent\.id \}\)/, 'it asks before committing');
  assert.match(source, /disabled: busy \|\| !files\.length, onclick: \(\) => commit\(agent\)/, 'a busy agent or a clean folder keeps Commit off');
  assert.match(source, /disabled: busy, onclick: \(\) => merge\(agent\) \}, t\('Merge'\)/, 'an agent in a worktree still merges its branch');
});

test('the agent panel lists the latest commits under its changes, like git log, marking the ones of its branch', () => {
  const source = readFileSync(join(REPO, 'desktop/ui/js/agent.js'), 'utf8');
  assert.match(source, /parts\.push\(changesSection\(agent, info\)\);\n\s*if \(info && info\.commits\) parts\.push\(commitsSection\(agent, info\.commits\)\);/, 'right under the changes, for a worktree or a plain folder');
  const section = source.slice(source.indexOf('function commitsSection'), source.indexOf('\n}\n', source.indexOf('function commitsSection')));
  assert.match(section, /commits\.map\(\(commit\) =>/, 'in the order the core reads them, newest first');
  assert.match(section, /commit\.onBranch \? 'on-branch' : ''/);
  assert.match(section, /agent\.branch && own \? t\('\{count\} on this branch', \{ count: own \}\) : null/);
  assert.match(section, /t\('\{time\} ago', \{ time: duration\(now\(\) - commit\.at\) \}\)/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.commit\.on-branch \.commit-hash \{ color: var\(--color-accent\); \}/);
  assert.match(css, /\.commit-subject \{[^}]*text-overflow: ellipsis;/);
  assert.match(rust('src/worktree.rs'), /pub const MAX_LOG_COMMITS: usize = \d+;/, 'the core reads a bounded log');
});

test('hovering a commit shows its files like VS Code and a click opens it on the web once it is on the remote', () => {
  const source = readFileSync(join(REPO, 'desktop/ui/js/agent.js'), 'utf8');
  const section = source.slice(source.indexOf('function commitsSection'), source.indexOf('\n}\n', source.indexOf('function commitsSection')));
  assert.match(section, /dataset: \{ commit: commit\.hash \},\n\s*onmouseenter: \(\) => showCommitTip\(agent, commit\),\n\s*onmouseleave: hideCommitTip,\n\s*onclick: \(\) => openCommit\(agent, commit\),/);
  assert.doesNotMatch(section, /title:/, 'no native tooltip covers the files');
  assert.match(source, /invoke\('commit_info', \{ agent: agent\.id, hash: commit\.hash \}\)/, 'the files are read only when a commit is hovered');
  assert.match(source, /if \(!commitInfo\.has\(key\)\)/, 'once per commit');
  assert.match(source, /commitInfo\.delete\(key\);/, 'a commit that could not be read is read again on the next hover');
  assert.match(source, /const url = loaded\.info && loaded\.info\.url;\n\s*if \(url\) invoke\('open_link', \{ url \}\)/, 'only a commit already on the remote opens');
  assert.match(source, /url \? t\('Click to open it on \{host\}', \{ host: new URL\(url\)\.host \}\) : t\('Not on the remote yet\.'\)/);
  assert.match(source, /`tip-status status-\$\{file\.status\.toLowerCase\(\)\}`/);
  assert.match(source, /file\.from \? `\$\{file\.from\} → \$\{file\.path\}` : file\.path/, 'a rename shows where the file came from');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div id="commit-tip" class="commit-tip" role="tooltip" hidden><\/div>/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.commit-tip\[hidden\] \{ display: none; \}/, 'the flex tooltip still hides');
  assert.match(css, /\.commit-tip \{[^}]*pointer-events: none;/, 'the tooltip never steals the hover of the row under it');
  for (const status of ['a', 'm', 'd']) assert.match(css, new RegExp(`\\.tip-status\\.status-${status} \\{ color: var\\(--color-`), status);
  assert.match(css, /\.commit\.linked \{ cursor: pointer; \}/);
  const link = rust('desktop/src/link.rs');
  assert.match(link, /#\[tauri::command\(async\)\]\nfn commit_info\(/, 'git runs off the main thread');
  assert.match(link, /generate_handler!\[[\s\S]*?commit_info,/);
  assert.match(rust('src/worktree.rs'), /pub const MAX_COMMIT_FILES: usize = \d+;/, 'a huge commit lists a bounded number of files');
});

test('a Mac keeps its own traffic lights and Octo draws window controls only where the system draws none', () => {
  const TRAFFIC_LIGHTS_WIDTH = 60;
  const LIGHT_CENTER_BELOW_Y = { tahoe: -2.5, beforeTahoe: 1.5 };
  const [base] = JSON.parse(rust('desktop/tauri.conf.json')).app.windows;
  const macWindows = JSON.parse(rust('desktop/tauri.macos.conf.json')).app.windows;
  assert.equal(macWindows.length, 1);
  const { decorations, titleBarStyle, hiddenTitle, create, ...macRest } = macWindows[0];
  const { decorations: baseDecorations, ...baseRest } = base;
  assert.equal(baseDecorations, false, 'Windows and Linux get the controls Octo draws');
  assert.deepEqual({ decorations, titleBarStyle, hiddenTitle }, { decorations: true, titleBarStyle: 'Overlay', hiddenTitle: true });
  assert.equal(create, false, 'the app creates the Mac window itself to place the traffic lights for the running macOS');
  assert.deepEqual(macRest, baseRest, 'the macOS file replaces the whole window list, so it repeats every other setting');
  const window = rust('desktop/src/window.rs');
  const constant = (name) => Number(window.match(new RegExp(`const ${name}: f64 = ([\\d.]+);`))[1]);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const inset = Number(css.match(/:root\[data-window-controls="native"\] \.titlebar \{ padding-left: (\d+)px; \}/)[1]);
  assert.ok(inset >= constant('TRAFFIC_LIGHTS_X') + TRAFFIC_LIGHTS_WIDTH, 'the tabs start after the traffic lights');
  const height = Number(css.match(/\.titlebar \{[^}]*\bheight: (\d+)px;/)[1]);
  const border = Number(css.match(/\.titlebar::after \{[^}]*\bheight: (\d+)px;/)[1]);
  const middle = (height - border) / 2;
  assert.equal(constant('TRAFFIC_LIGHTS_Y') + LIGHT_CENTER_BELOW_Y.tahoe, middle, 'centered beside the tabs on macOS 26 and later');
  assert.equal(constant('TRAFFIC_LIGHTS_Y_BEFORE_TAHOE') + LIGHT_CENTER_BELOW_Y.beforeTahoe, middle, 'centered beside the tabs before macOS 26');
  assert.match(rust('desktop/src/link.rs'), /#\[cfg\(target_os = "macos"\)\]\n\s*crate::window::open\(app\)\?;/);
  assert.match(css, /\.window-controls \{ display: none;/, 'no Windows controls flash on a Mac before the answer comes');
  assert.match(css, /:root\[data-window-controls="app"\] \.window-controls \{ display: flex; \}/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /win\.isDecorated\(\)\.catch\(\(\) => false\)\.then\(\(native\) => \{\n\s*document\.documentElement\.dataset\.windowControls = native \? 'native' : 'app';/);
  assert.ok(JSON.parse(rust('desktop/capabilities/default.json')).permissions.includes('core:default'), 'core:default lets the window ask whether the system decorates it');
});

test('the title bar always keeps a strip to drag the window by, before the window buttons or after the traffic lights', () => {
  const MIN_DRAG_PX = 80;
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<button id="tabs-menu"[^>]*><\/button>\s*<div class="titlebar-drag" data-tauri-drag-region><\/div>\s*<div class="window-controls">/, 'an empty element, since a bare drag region only drags from itself');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.ok(Number(css.match(/--titlebar-drag: (\d+)px;/)[1]) >= MIN_DRAG_PX);
  assert.match(css, /\.titlebar-drag \{ flex: 1 0 var\(--titlebar-drag\); align-self: stretch; \}/, 'it never shrinks, so the tabs give way to it however many are open');
  assert.match(css, /\.tabs \{[^}]*flex: 0 1 auto;[^}]*min-width: 0;/);
  assert.match(css, /:root\[data-window-controls="native"\] \.titlebar-drag \{ order: -1; flex-grow: 0; \}/, 'on a Mac it sits right after the traffic lights');
});

test('every text the app shows has a Portuguese version', async () => {
  const { PT } = await import('../js/i18n.js');
  const ui = join(REPO, 'desktop/ui');
  const sources = readdirSync(join(ui, 'js')).filter((file) => file.endsWith('.js')).map((file) => readFileSync(join(ui, 'js', file), 'utf8'));
  const keys = new Set();
  for (const source of sources) {
    assert.doesNotMatch(source, /\bt\(\s*`/, 'a translated text is a literal, never a template');
    for (const [, key] of source.matchAll(/\bt\(\s*'((?:[^'\\]|\\.)*)'/g)) keys.add(key);
    for (const [, key] of source.matchAll(/\bt\(\s*"((?:[^"\\]|\\.)*)"/g)) keys.add(key);
  }
  const html = readFileSync(join(ui, 'index.html'), 'utf8');
  for (const [, key] of html.matchAll(/data-i18n(?:-placeholder|-title|-label)?="([^"]*)"/g)) keys.add(key.replaceAll('&amp;', '&'));
  assert.ok(keys.size > 200, `only ${keys.size} texts found`);
  for (const key of keys) assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  const shown = [
    ...['Appearance', 'Agents', 'Profiles', 'Alerts', 'Routines', 'Phone', 'Updates'],
    ...['running', 'passed', 'failed', 'untrusted'],
    ...[...rust('src/tui/render.rs').matchAll(/USAGE_(?:WEEKLY|MONTHLY)_LABEL: &str = "([^"]+)"/g)].map((match) => match[1]),
    ...[...rust('src/usage.rs').matchAll(/Problem::\w+ => "([^"]+)"/g)].map((match) => match[1]),
    ...[...rust('src/settings.rs').match(/SHELL_RULE: &str = if cfg!\(windows\) \{ "([^"]+)" \} else \{ "([^"]+)" \}/).slice(1)],
    rust('desktop/src/updates.rs').match(/TRANSLOCATED: &str =\s*"([^"]+)"/)[1],
  ];
  for (const text of shown) assert.ok(Object.hasOwn(PT, text), `no Portuguese for the backend text: ${text}`);
});

test('a Portuguese text keeps every placeholder of the English one', async () => {
  const { PT, translate } = await import('../js/i18n.js');
  const names = (text) => [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
  for (const [en, pt] of Object.entries(PT)) {
    assert.deepEqual(names(pt), names(en), en);
    assert.notEqual(pt.trim(), '', en);
  }
  assert.equal(translate('pt-BR', 'Stop {name}?', { name: 'kai-1' }), 'Parar kai-1?');
  assert.equal(translate('en', 'Stop {name}?', { name: 'kai-1' }), 'Stop kai-1?');
  assert.equal(translate('pt-BR', 'Nothing translated here'), 'Nothing translated here');
  assert.equal(translate('pt-BR', 'Done {time} ago', {}), 'Terminou há {time}');
});

test('every notice the hub sends reads in Portuguese and stays as is in English', async () => {
  const { translateHub } = await import('../js/i18n.js');
  const sources = ['src/pwa/actions.rs', 'src/pwa/server.rs'].map(rust).join('\n');
  const notices = [...sources.matchAll(/notice\([^;]*?Tone::\w+,\s*(?:format!\()?"((?:[^"\\]|\\.)*)"/g)].map((match) => match[1].replace(/\{[^}]*\}/g, 'alpha'));
  assert.ok(notices.length >= 40, `only ${notices.length} notices found`);
  const outcomes = ['alpha had nothing new for main', 'alpha merged into main', 'exited with code 1', 'exited', 'failed: boom'];
  for (const text of [...notices, ...outcomes]) {
    assert.notEqual(translateHub('pt-BR', text), text, `no Portuguese for the notice: ${text}`);
    assert.equal(translateHub('en', text), text);
  }
  assert.equal(translateHub('pt-BR', 'starting claude fix-login in a new worktree with permissions bypassed…'), 'iniciando claude fix-login num worktree novo sem pedir permissões…');
  assert.equal(translateHub('pt-BR', 'starting terminal npm-dev…'), 'iniciando terminal npm-dev…');
  assert.equal(translateHub('pt-BR', 'session work is now home'), 'a sessão work agora se chama home');
  assert.equal(translateHub('pt-BR', 'fix-login is now login'), 'fix-login agora se chama login');
  assert.equal(translateHub('pt-BR', 'exited with code 3'), 'encerrado com código 3');
  assert.equal(translateHub('pt-BR', 'C:/work/gone.pdf is not a file that can be attached'), 'C:/work/gone.pdf não é um arquivo que possa ser anexado');
  assert.equal(translateHub('pt-BR', 'a task takes up to 20 attached files'), 'uma tarefa aceita até 20 arquivos anexados');
  assert.equal(translateHub('pt-BR', 'old continues in #5, which uses the same folder; merge from #5 instead'), 'old continua em #5, que usa a mesma pasta; faça o merge a partir de #5');
  assert.equal(translateHub('pt-BR', 'old already continues in #5'), 'old já continua em #5');
  assert.equal(translateHub('pt-BR', 'the worktree of old was kept, #5 still uses it'), 'o worktree de old foi mantido, #5 ainda o usa');
  assert.equal(translateHub('pt-BR', 'a text the hub never sends'), 'a text the hub never sends');
});

test('Portuguese is chosen once, kept, and reopens the page where it was picked', () => {
  const i18n = readFileSync(join(REPO, 'desktop/ui/js/i18n.js'), 'utf8');
  assert.match(i18n, /storage\.set\(LANGUAGE_KEY, code === 'en' \? null : code\)/, 'English is the default and is not stored');
  assert.match(i18n, /window\.location\.reload\(\)/);
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /setLanguage\(code, 'settings'\)/, 'settings has the language picker');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /applyStatic\(\);\n\s*pageAfterReload = pageToReopen\(\);/);
  assert.match(main, /invoke\('alert', \{ alerts: alerts\.map\(facts\), language: language\(\), remote: Boolean\(REMOTE\) \}\)/, 'desktop notifications follow the language and say when the agents belong to another computer');
  assert.match(main, /toast\(hubText\(message\.text\), message\.tone\)/);
});

test('an update that cannot install says why in the language of the app', async () => {
  const { translate } = await import('../js/i18n.js');
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /t\('Could not check for updates: \{error\}', \{ error: t\(String\(err\)\) \}\)/);
  const translocated = rust('desktop/src/updates.rs').match(/TRANSLOCATED: &str =\s*"([^"]+)"/)[1];
  assert.match(translate('pt-BR', translocated), /Arraste o Octo para Aplicativos/);
  assert.equal(translate('pt-BR', 'error sending request'), 'error sending request', 'any other error reaches the toast as is');
});

test('the Octo of the Microsoft Store says the Store updates it and offers no check of its own', async () => {
  const { PT } = await import('../js/i18n.js');
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  const sentence = 'The Microsoft Store installs the updates. Running agents are never stopped.';
  assert.match(settings, /current\.storeUpdates\n\s*\? row\(`Octo \$\{state\.version \|\| ''\}`\.trim\(\), t\('The Microsoft Store installs the updates\. Running agents are never stopped\.'\), null\)/, 'no Check now and no restart button');
  assert.equal(PT[sentence], 'A Microsoft Store instala as atualizações. Os agentes rodando nunca são parados.');
  assert.match(rust('desktop/src/settings.rs'), /store_updates: updates::from_store\(\)/, 'the window learns it from the package the app runs in');
});

test('a right click never opens the menu of the webview, with its inspect, save as and print', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /document\.addEventListener\('contextmenu', \(event\) => event\.preventDefault\(\)\);/);
  assert.doesNotMatch(rust('desktop/Cargo.toml'), /devtools/, 'a release build never turns the inspector on');
  const windows = ['desktop/tauri.conf.json', 'desktop/tauri.macos.conf.json'].flatMap((file) => JSON.parse(rust(file)).app.windows);
  assert.ok(windows.every((window) => window.devtools !== true), 'no window turns the inspector on');
});

test('the settings button shows a gear, not the sun of the light theme', async () => {
  const { ICON_SETTINGS } = await import('../js/icons.js');
  assert.match(ICON_SETTINGS, /class="lai lai-settings"/, 'the animated gear of lucide');
  assert.match(ICON_SETTINGS, /<circle cx="12" cy="12" r="3"\/>/, 'a gear has a hub, a sun has rays');
  assert.doesNotMatch(ICON_SETTINGS, /<line /, 'no loose rays, like the ones of a sun');
});

test('when the session on screen is gone the app moves to one that exists, even if default was deleted', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /selectSession\(names\.includes\(state\.overview\.session\) \? state\.overview\.session : names\[0\] \|\| null\);/);
  assert.doesNotMatch(rust('src/store.rs'), /default session cannot be deleted/);
});

test('plan usage lists the providers of the running agents first, and the island folds to two', async () => {
  const { USAGE_FOLDED, usageOrder, usageShown } = await import('../js/format.js');
  const entry = (kind, overrides) => ({ kind, windows: [{ label: '5h', used: 10, resetsAt: null }], credits: null, problem: null, ...overrides });
  const entries = [entry('claude'), entry('codex', { windows: [], problem: 'login expired' }), entry('kilo', { windows: [], credits: 3 }), entry('opencode'), entry('grok')];
  assert.deepEqual(usageOrder(entries, ['opencode', 'codex', 'terminal']).map((item) => item.kind), ['opencode', 'codex', 'claude', 'kilo', 'grok']);
  const idle = usageOrder(entries, []);
  assert.deepEqual(idle.map((item) => item.kind), ['claude', 'kilo', 'opencode', 'grok', 'codex'], 'nothing measured goes last, the rest keep the hub order');
  assert.deepEqual(entries.map((item) => item.kind), ['claude', 'codex', 'kilo', 'opencode', 'grok'], 'ordering leaves the hub list alone');
  assert.equal(USAGE_FOLDED, 2);
  assert.deepEqual(usageShown(idle, false), idle.slice(0, 2));
  assert.equal(usageShown(idle, true), idle);
  assert.deepEqual(usageShown(idle.slice(0, 1), false), idle.slice(0, 1));
  assert.deepEqual(usageShown([], false), []);
});

test('plan usage stays opened or folded as it was left, folded to only the rings of every provider', async () => {
  const { state, toggleUsage } = await import('../js/state.js');
  const before = state.usageOpen;
  toggleUsage();
  assert.equal(state.usageOpen, !before);
  toggleUsage();
  assert.equal(state.usageOpen, before);
  const source = readFileSync(join(REPO, 'desktop/ui/js/state.js'), 'utf8');
  assert.match(source, /usageOpen: storage\.get\(USAGE_KEY\) === 'open'/);
  assert.match(source, /storage\.set\(USAGE_KEY, state\.usageOpen \? 'open' : null\)/, 'folded is the default and is not stored');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.doesNotMatch(sidebar, /USAGE_FOLDED|usageShown/, 'the sidebar never shows only the first two cards');
  assert.match(sidebar, /const toggle = h\(\n\s*'button',/, 'the arrow is always there, so the rings open into the cards');
  assert.match(sidebar, /keep\(usageFrame, 'head', String\(state\.usageOpen\), usageHead\)/, 'the arrow survives the tick that redraws the sidebar every second');
  assert.match(sidebar, /: keep\(usageFrame, 'folded', '', \(\) => h\('div', \{ class: 'usage-folded' \}\)\);/);
  assert.match(sidebar, /\? entries\.map\(\(entry\) => keep\(usageCards, entry\.kind, JSON\.stringify\(entry\), \(\) => usageCard\(entry\)\)\)\n\s*: entries\.map\(\(entry\) => planRing\(usageChips, entry\)\)\);/, 'opened shows every card, folded one ring per provider');
  assert.match(sidebar, /function planRing\(rings, entry\) \{\n\s*const ring = keep\(rings, entry\.kind, JSON\.stringify\(entry\), \(\) => hoverFlyout\(usageRing\(entry\), \(\) => usageFlyout\(entry\.kind\)\)\);/, 'hovering a folded ring opens the same card as the collapsed sidebar');
  assert.match(sidebar, /const usageChips = new Map\(\);/, 'its own rings, since a node lives in one place only');
  assert.match(sidebar, /keep\(usageCards, entry\.kind, JSON\.stringify\(entry\)/, 'a card is rebuilt only when its numbers change');
  assert.match(sidebar, /node\.textContent = t\('resets in \{time\}'/, 'the reset countdown moves without rebuilding the card');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.usage \{[^}]*flex-shrink: 0/, 'folded usage never gets squeezed by a long session list');
  assert.match(css, /\.usage\.open \{ flex-shrink: 1; min-height: 0; \}/, 'opened usage grows upward and stops at the sessions');
  assert.match(css, /\.usage-list \{[^}]*overflow-y: auto/);
  assert.match(css, /\.usage-folded \{ display: flex; flex-wrap: wrap; gap: 6px; \}/, 'many providers wrap to a new line');
  assert.match(css, /\.usage-folded \.usage-ring \{ width: 32px; height: 32px; \}/, 'the size of the footer icons below');
  assert.match(css, /\.usage-folded \.ring \{ width: 100%; height: 100%; \}/);
  assert.match(css, /\.usage\.unfolding \.usage-card \{ animation/, 'every card slides in on opening');
});

test('every provider with plan usage has its icon in the real colors of its brand', async () => {
  const { PROVIDER_ICONS } = await import('../js/icons.js');
  const providers = rust('src/usage.rs').match(/pub const PROVIDERS: \[AgentKind; \d+\] = \[([\s\S]*?)\];/)[1].match(/AgentKind::\w+/g).map((name) => name.slice(11).toLowerCase());
  assert.ok(providers.length >= 7, 'Rust providers not found');
  for (const provider of providers) assert.ok(Object.hasOwn(PROVIDER_ICONS, provider), `${provider} has its icon`);
  for (const [kind, icon] of Object.entries(PROVIDER_ICONS)) {
    assert.match(icon, /^<svg width="(14|22)" height="\1" viewBox="0 0 24 24"[^>]*aria-hidden="true">[\s\S]+<\/svg>$/, kind);
    assert.doesNotMatch(icon, /<title|<script|href=|url\(http/i, kind);
  }
  const brand = { claude: '#D97757', codex: '#3941FF', kilo: '#F8F676', antigravity: '#3186FF', kimi: '#1783FF', qwen: '#082dff' };
  for (const [kind, color] of Object.entries(brand)) assert.ok(PROVIDER_ICONS[kind].includes(`"${color}"`), `${kind} keeps ${color}`);
  for (const kind of ['grok', 'opencode']) assert.match(PROVIDER_ICONS[kind], /^<svg [^>]*fill="currentColor"/, `${kind} is black or white, like its logo`);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.usage-icon \{[^}]*overflow: hidden;[^}]*color: var\(--color-text\); background: var\(--color-surface-raised\); \}/, 'a neutral tile, so no brand gets tinted');
  assert.ok(existsSync(join(REPO, 'desktop/ui/vendor/lobehub-icons/LICENSE')), 'the icon set keeps its MIT notice');
});

test('a line of the sidebar shows the provider of its agent, with a mark for those without an icon', async () => {
  const { PROVIDER_ICONS, providerIcon } = await import('../js/icons.js');
  const { kindMark } = await import('../js/format.js');
  for (const kind of Object.keys(PROVIDER_ICONS)) assert.match(providerIcon(kind), /^<svg /, kind);
  for (const kind of ['terminal', 'not-a-kind', 'constructor']) assert.equal(providerIcon(kind), null, kind);
  assert.equal(kindMark('terminal'), '$');
  assert.equal(kindMark('qwen'), 'Q');
  assert.equal(kindMark('pi'), 'P');
  assert.equal(kindMark('cursor'), 'C');
  assert.equal(kindMark('kiro'), 'K');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /icon \? svg\(icon\) : h\('span', \{ class: 'summary-mark', style: `color:\$\{kindColor\(kind\)\}` \}, kindMark\(kind\)\)/);
  assert.match(sidebar, /summaryIcon\(agent\.kind\)/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.summary-icon \{[^}]*width: 12px; height: 12px; flex-shrink: 0;/, 'every line keeps the text in the same column');
  assert.match(css, /\.summary-text \{ flex: 1; min-width: 0;[^}]*text-overflow: ellipsis;/, 'the name gives way first');
  assert.match(css, /\.summary-model \{ flex-shrink: 0; max-width: \d+px;[^}]*text-overflow: ellipsis;/, 'the model keeps its place up to a limit');
  assert.match(css, /\.session-list \{[^}]*container-type: inline-size;/);
  assert.match(css, /@container \(max-width: \d+px\) \{ \.summary-model \{ display: none; \} \}/, 'a narrow sidebar leaves the model to the tooltip');
});

test('every copy of a provider icon gets its own ids, so hiding one never blanks another', async () => {
  const { PROVIDER_ICONS, providerIcon } = await import('../js/icons.js');
  const idsOf = (icon) => [...icon.matchAll(/\bid="([^"]+)"/g)].map((match) => match[1]);
  const refsOf = (icon) => [...icon.matchAll(/url\(#([^)]+)\)/g)].map((match) => match[1]);
  for (const kind of ['codex', 'antigravity']) {
    assert.ok(idsOf(PROVIDER_ICONS[kind]).length > 0, kind);
    const [first, second] = [providerIcon(kind), providerIcon(kind)];
    assert.equal(idsOf(first).filter((id) => idsOf(second).includes(id)).length, 0, `${kind} repeats no id`);
    for (const icon of [first, second]) {
      for (const ref of refsOf(icon)) assert.ok(idsOf(icon).includes(ref), `${kind} points inside itself: ${ref}`);
    }
    const sameLook = (icon) => icon.replace(/\b(id="|url\(#)[^")]+/g, '$1');
    assert.equal(sameLook(first), sameLook(PROVIDER_ICONS[kind]), `${kind} looks the same`);
  }
  assert.equal(providerIcon('claude'), PROVIDER_ICONS.claude, 'an icon without ids stays as it is');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.doesNotMatch(sidebar, /PROVIDER_ICONS/, 'the sidebar never repeats an id');
});

test('a model becomes a short name by one rule and the tooltip keeps the full id', async () => {
  const { agentTip, agentsTip, shortModel } = await import('../js/format.js');
  const cases = {
    'claude-opus-5-5': 'opus',
    'claude-sonnet-4-5-20250929': 'sonnet',
    'claude-3-5-haiku-20241022': 'haiku',
    'anthropic/claude-sonnet-4-5': 'sonnet',
    'us.anthropic.claude-opus-4-1-20250805-v1:0': 'opus',
    opus: 'opus',
    'sonnet[1m]': 'sonnet',
    'gpt-5': 'gpt-5',
    'gpt-5-codex': 'gpt-5',
    'gpt-5.1-codex-max': 'gpt-5.1',
    'opencode/big-pickle': 'big-pickle',
    'qwen3-coder-plus': 'qwen3-coder',
    o3: 'o3',
  };
  for (const [id, short] of Object.entries(cases)) assert.equal(shortModel(id), short, id);
  for (const missing of [undefined, null, '']) assert.equal(shortModel(missing), '', 'no model, no text');

  const claude = agent({ name: 'one', kind: 'claude', model: 'claude-opus-5-5' });
  const codex = agent({ name: 'two', kind: 'codex', model: 'gpt-5.1-codex-max' });
  const qwen = agent({ name: 'three', kind: 'qwen' });
  const shell = agent({ name: 'four', kind: 'terminal', model: null });
  const agy = agent({ name: 'five', kind: 'antigravity' });
  assert.equal(agentTip(claude), 'one · claude · claude-opus-5-5');
  assert.equal(agentTip(qwen), 'three · qwen', 'a missing model is left out');
  assert.equal(agentTip(agy), 'five · agy');
  assert.equal(agentsTip([claude, codex, qwen, shell]), 'one · claude · claude-opus-5-5\ntwo · codex · gpt-5.1-codex-max\nthree · qwen\nfour · terminal');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /title: agentTip\(agent\)/, 'each line has the name, provider and model of its own agent in its tooltip');
  assert.match(sidebar, /model \? h\('span', \{ class: 'summary-model' \}, model\) : null/, 'no element for a missing model');
});

test('the options button tints like the most severe option that is on, so bypass is never silently on', async () => {
  const { optionsTone } = await import('../js/format.js');
  assert.equal(optionsTone({ worktree: false, remote: false, bypass: false }), 'neutral');
  assert.equal(optionsTone({ worktree: true, remote: false, bypass: false }), 'default');
  assert.equal(optionsTone({ worktree: false, remote: true, bypass: false }), 'caution');
  assert.equal(optionsTone({ worktree: true, remote: true, bypass: false }), 'caution');
  assert.equal(optionsTone({ worktree: false, remote: false, bypass: true }), 'danger');
  assert.equal(optionsTone({ worktree: true, remote: true, bypass: true }), 'danger');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.toggle\[aria-pressed="true"\] \{ color: var\(--color-link\); border-color: color-mix\(in srgb, var\(--color-link\) 50%, transparent\); background: color-mix\(in srgb, var\(--color-link\) 10%, transparent\); \}/);
  assert.match(css, /\.toggle\.caution\[aria-pressed="true"\] \{ color: var\(--color-waiting\);/);
  assert.match(css, /\.toggle\.danger\[aria-pressed="true"\] \{ color: var\(--color-lost\);/);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /button\.classList\.toggle\('caution', tone === 'caution'\);\n\s*button\.classList\.toggle\('danger', tone === 'danger'\);\n\s*button\.setAttribute\('aria-pressed', String\(tone !== 'neutral'\)\);/);
  assert.match(composer, /remote: state\.remote, bypass: state\.bypass/, 'remote control shows whichever agent is selected');
  assert.match(composer, /button\.title = name;\n\s*button\.setAttribute\('aria-label', name\);/);
  assert.match(composer, /`\$\{t\('Task options'\)\} · \$\{active\.join\(', '\)\}`/, 'the name lists what is on');
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['Task options'], 'Opções da tarefa');
});

test('files attached to a task are kept once each, up to the limit of the core, and sent with the launch', async () => {
  const { MAX_ATTACHMENTS, fileName, withAttachments } = await import('../js/format.js');
  const actions = rust('src/pwa/actions.rs');
  assert.equal(MAX_ATTACHMENTS, Number(actions.match(/pub const MAX_ATTACHMENTS: usize = (\d+);/)[1]));
  assert.deepEqual(withAttachments(['C:/a.png'], ['C:/b.pdf', 'C:/a.png', '', null, 'C:/b.pdf']), ['C:/a.png', 'C:/b.pdf']);
  const many = Array.from({ length: MAX_ATTACHMENTS + 5 }, (_, index) => `/tmp/file-${index}.txt`);
  assert.deepEqual(withAttachments(['/tmp/first.txt'], many), ['/tmp/first.txt', ...many.slice(0, MAX_ATTACHMENTS - 1)], 'the first ones stay');
  const current = ['C:/a.png'];
  withAttachments(current, ['C:/b.pdf']);
  assert.deepEqual(current, ['C:/a.png'], 'the list given is not changed');
  assert.equal(fileName('C:\\Users\\me\\shot one.png'), 'shot one.png');
  assert.equal(fileName('/home/me/notes.pdf'), 'notes.pdf');
  assert.equal(fileName('/home/me/folder/'), 'folder');
  assert.equal(fileName('notes.pdf'), 'notes.pdf');
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /attachments: ai \? state\.attachments : \[\],/, 'a terminal gets no files');
  assert.match(composer, /if \(ai\) state\.attachments = \[\];/, 'the files go with one task only');
  assert.match(composer, /kind !== 'terminal' && !text && !state\.attachments\.length/, 'files alone are a task');
  assert.match(composer, /invoke\('pick_files'\)/);
  assert.match(composer, /onFileDrop\(onDrop\);/, 'files dropped on the window are attached too');
  assert.match(rust('desktop/src/link.rs'), /\n\s+pick_files,\n/, 'the window may ask for the file dialog');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div id="attachments" class="attachments" hidden><\/div>/);
  assert.match(html, /<button id="attach" class="toggle options-button" type="button" aria-pressed="false"><\/button>/);
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['Attach files'], 'Anexar arquivos');
  assert.equal(PT['Remove {name}'], 'Remover {name}');
});

test('the three options left the row of the task box for a small button right after the folder', async () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.doesNotMatch(html, /id="(worktree|remote|bypass)"/);
  const row = html.split('<div class="composer-options">')[1].split('</form>')[0];
  const ids = [...row.matchAll(/<button id="(\w+)"/g)].map((match) => match[1]);
  assert.deepEqual(ids, ['profile', 'who', 'model', 'effort', 'where', 'options', 'attach', 'launch']);
  assert.match(html, /<button id="options" class="toggle options-button" type="button" aria-haspopup="menu" aria-expanded="false" aria-pressed="false"><\/button>/);
  const { ICON_OPTIONS } = await import('../js/icons.js');
  assert.equal(ICON_OPTIONS.match(/<line /g).length, 3, 'three horizontal bars');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.options-button \{ width: 30px; padding: 0; justify-content: center; flex-shrink: 0; \}/);
});

test('the options open above their button as rows of checkboxes with a small switch in the tone of each one', () => {
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  const order = [...composer.split('const TASK_OPTIONS = [')[1].split('];')[0].matchAll(/name: t\('([^']+)'\), icon: (\w+), tone: 'var\((--color-\w+)\)'/g)].map((match) => match.slice(1));
  assert.deepEqual(order, [
    ['Worktree', 'ICON_BRANCH', '--color-link'],
    ['Remote Control', 'ICON_REMOTE', '--color-waiting'],
    ['Bypass', 'ICON_SHIELD', '--color-lost'],
  ]);
  for (const title of ['Each new AI agent runs in its own git worktree', 'New Claude agents start with Remote Control', 'New AI agents run tools, commands and edits without asking']) assert.ok(composer.split('const TASK_OPTIONS = [')[1].split('];')[0].includes(title), title);
  assert.match(composer, /role: 'menuitemcheckbox'/);
  assert.match(composer, /h\('span', \{ class: 'switch', 'aria-hidden': 'true' \}, h\('span', \{ class: 'switch-knob' \}\)\)/);
  assert.match(composer, /row\.setAttribute\('aria-checked', on\);\n\s*row\.querySelector\('\.switch'\)\.setAttribute\('aria-checked', on\);/);
  assert.match(composer, /openMenu\(\$\('options'\), optionRows, true, optionsClosed\)/);
  assert.match(composer, /\$\('options'\)\.setAttribute\('aria-expanded', 'true'\)/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.option-item \{ font-family: var\(--font-sans\); font-size: var\(--text-sm\); font-weight: 500; color: var\(--color-text-muted\); \}/, 'unlike the mono menu of agents, and muted while off');
  assert.match(css, /\.option-item\[aria-checked="true"\] \{ color: var\(--tone\); \}/);
  assert.match(css, /\.option-item \.switch\[aria-checked="true"\] \{ background: var\(--tone\); \}/);
  assert.ok(css.indexOf('.option-item .switch-knob') > css.indexOf('.switch[aria-checked="true"]:active .switch-knob'), 'the small switch comes after the rules it overrides');
});

test('flipping an option keeps the menu open: the rows change in place, so no click lands on a detached node', () => {
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  const flip = composer.slice(composer.indexOf('function flipOption'), composer.indexOf('function optionRow'));
  assert.doesNotMatch(flip, /closeMenu|openMenu|replaceChildren/);
  const rows = composer.slice(composer.indexOf('function renderOptionRows'), composer.indexOf('function optionsClosed'));
  assert.doesNotMatch(rows, /replaceChildren|openMenu/, 'an overview arriving mid-click must not swap the row under the mouse');
  assert.match(composer.split('export function renderComposer')[1], /renderOptionRows\(\);\n\}/, 'any change of state refreshes an open menu');
  assert.match(composer, /if \(!\$\('menu'\)\.contains\(event\.target\)\) closeMenu\(\);/);
  assert.match(composer, /\$\('options'\)\.addEventListener\('click', \(event\) => \{\n\s*event\.stopPropagation\(\);\n\s*if \(!menuShown\(\)\) openOptionsMenu\(event\);\n\s*else closeMenu\(\);/);
});

test('a menu tells who opened it when it goes away, by closing or by giving way to another menu', () => {
  const dialogs = readFileSync(join(REPO, 'desktop/ui/js/dialogs.js'), 'utf8');
  assert.match(dialogs, /export function openMenu\(anchor, items, above, onClose = null\) \{\n\s*const menu = \$\('menu'\);\n\s*menuEnded\(\);\n\s*menuOnClose = onClose;/);
  assert.match(dialogs, /if \(menu\.hidden \|\| menuClosing !== null\) return;\n\s*menuEnded\(\);/);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  const closed = composer.slice(composer.indexOf('function optionsClosed'), composer.indexOf('function openOptionsMenu'));
  assert.match(closed, /optionRows = null;/);
  assert.match(closed, /\$\('options'\)\.setAttribute\('aria-expanded', 'false'\)/);
  assert.match(closed, /\$\('task'\)\.focus\(\)/);
  assert.match(closed, /focused === document\.body \|\| focused === \$\('options'\) \|\| \$\('menu'\)\.contains\(focused\)/, 'a click on another field keeps its focus');
});

test('ctrl T flips the worktree through the state, not through a button that left the page', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /else if \(plain && key === 't'\) toggleWorktree\(\);/);
  assert.match(main, /import \{ initComposer, renderComposer, renderPalette, setCommandRunner, toggleWorktree \} from '\.\/composer\.js';/);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /export function toggleWorktree\(\) \{\n\s*setWorktree\(!worktreeOn\(\)\);\n\s*renderComposer\(\);\n\}/);
  const ui = join(REPO, 'desktop/ui/js');
  for (const file of readdirSync(ui)) assert.doesNotMatch(readFileSync(join(ui, file), 'utf8'), /\$\('(worktree|remote|bypass)'\)|#(worktree|remote|bypass)\b/, file);
});

test('the phone button shows a phone and a green outline while a phone is connected', async () => {
  const { phoneConnected } = await import('../js/pair.js');
  assert.equal(phoneConnected({ enabled: true, phase: 'ready', phones: 1 }), true);
  assert.equal(phoneConnected({ enabled: true, phase: 'ready', phones: 0 }), false, 'paired but not open on the phone');
  assert.equal(phoneConnected({ enabled: false, phase: 'ready', phones: 1 }), false, 'turned off');
  assert.equal(phoneConnected({ enabled: true, phase: 'connecting', phones: 1 }), false, 'the tunnel is down');
  assert.equal(phoneConnected({ enabled: true, phase: null, phones: 0 }), false);
  const { ICON_PAIR } = await import('../js/icons.js');
  assert.match(ICON_PAIR, /<rect x="6" y="2" width="12" height="20" rx="2" ry="2"\/>/, 'a phone, not a QR code');
  const pair = readFileSync(join(REPO, 'desktop/ui/js/pair.js'), 'utf8');
  assert.match(pair, /\$\('pair'\)\.classList\.toggle\('connected', phoneConnected\(pairing\)\)/);
  assert.match(pair, /function render\(pairing\) \{\n\s*markPhone\(pairing\);/, 'the open pairing dialog keeps the outline fresh too');
  assert.match(pair, /setInterval\(check, PHONE_POLL_MS\)/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /watchPhone\(\);/);
  assert.match(rust('desktop/src/pair.rs'), /#\[tauri::command\(async\)\]\npub fn pairing\(/, 'polled from the sidebar, so it stays off the window thread');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.phone-status\.connected \{[^}]*box-shadow: inset 0 0 0 1px color-mix\(in srgb, var\(--color-done\) 70%, transparent\); \}/, 'an inset outline, so the footer does not move');
});

test('the phone button is a mini icon to the right of settings, and its status stays on the icon', async () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  const footer = html.match(/<footer class="sidebar-footer">([\s\S]*?)<\/footer>/)[1];
  assert.deepEqual([...footer.matchAll(/<button id="([\w-]+)" class="footer-icon[ "]/g)].map((match) => match[1]), ['open-help', 'open-settings', 'pair', 'sound', 'whats-new', 'sidebar-toggle']);
  assert.match(footer, /<button id="pair"[^>]*aria-label="Pair phone"[^>]*><\/button>/, 'no text child, and a name before the first status arrives');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /\$\('pair'\)\.replaceChildren\(svg\(ICON_PAIR\)\);/, 'the icon alone');
  const pair = readFileSync(join(REPO, 'desktop/ui/js/pair.js'), 'utf8');
  assert.doesNotMatch(pair, /phone-text|ICON_CHEVRON_RIGHT/, 'no text and no chevron come back with the status');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.phone-status\.connected \{ color: var\(--color-done\); background: color-mix\(in srgb, var\(--color-done\) 7%, transparent\);/);
  assert.match(css, /\.phone-status\[data-state="failed"\] \{ box-shadow: inset 0 0 0 1px var\(--color-lost\); \}/);
  assert.doesNotMatch(css, /\.footer-pair|\.phone-text/, 'the big card is gone');
  assert.match(css, /\.sidebar-footer \{ display: flex; align-items: center;/, 'one row, nothing wraps');

  const { renderPhoneStatus } = await import('../js/pair.js');
  const button = { dataset: {}, title: '', attributes: {}, setAttribute(name, value) { this.attributes[name] = value; } };
  globalThis.document = { getElementById: () => button };
  try {
    const iphone = { agent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) Version/18.1 Mobile/15E148 Safari/604.1' };
    const cases = [
      [{ enabled: false, phones: 0 }, 'off', 'Pair phone · Phone access is off'],
      [{ enabled: true, phase: 'connecting', phones: 0 }, 'pending', 'Pair phone · Starting…'],
      [{ enabled: true, phase: 'ready', phones: 0 }, 'ready', 'Pair phone · Waiting for a phone'],
      [{ enabled: true, phase: 'failed', phones: 0 }, 'failed', 'Pair phone · Pairing needs attention'],
      [{ enabled: true, phase: 'ready', phones: 1, devices: [iphone] }, 'connected', 'iPhone · Live · end-to-end encrypted'],
      [{ enabled: true, phase: 'ready', phones: 2, devices: [iphone, iphone] }, 'connected', '2 connected · Live · end-to-end encrypted'],
    ];
    for (const [pairing, status, words] of cases) {
      renderPhoneStatus(pairing);
      assert.equal(button.dataset.state, status);
      assert.equal(button.attributes['aria-label'], words);
      assert.equal(button.title, `${words} (ctrl P)`, 'the tooltip names the shortcut too');
    }
  } finally {
    delete globalThis.document;
  }
});

test('each agent keeps its own model, and a model its agent no longer lists falls back to the default', async () => {
  const { chosenModel } = await import('../js/format.js');
  const opus = { id: 'claude-opus-5-5', name: 'Opus 5.5', description: 'For complex work' };
  assert.equal(chosenModel([opus], 'claude-opus-5-5'), opus);
  assert.equal(chosenModel([opus], 'claude-opus-4-1'), null);
  assert.equal(chosenModel([opus], null), null);
  assert.equal(chosenModel(undefined, 'claude-opus-5-5'), null);

  const { state, currentModel, modelsOf, setModel, setWho } = await import('../js/state.js');
  const before = { overview: state.overview, who: state.who, model: { ...state.model }, models: state.models };
  try {
    state.overview = { kinds: ['claude', 'codex', 'terminal'] };
    state.models = { claude: { list: [opus], at: 1 }, codex: { list: [{ id: 'gpt-6-luna', name: 'GPT-6-Luna', description: '' }], at: 1 } };
    setWho('claude');
    assert.equal(currentModel(), null, 'nothing chosen means the default of the agent');
    setModel('claude', 'claude-opus-5-5');
    assert.equal(currentModel(), opus);
    setWho('codex');
    assert.equal(currentModel(), null, 'the model of Claude never goes to Codex');
    setModel('codex', 'gpt-6-luna');
    assert.equal(currentModel().id, 'gpt-6-luna');
    setWho('claude');
    assert.equal(currentModel(), opus, 'switching back finds the model chosen for Claude');
    setModel('claude', null);
    assert.equal(currentModel(), null);
    assert.deepEqual(modelsOf('terminal'), []);
  } finally {
    setModel('claude', before.model.claude || null);
    setModel('codex', before.model.codex || null);
    Object.assign(state, { overview: before.overview, who: before.who, models: before.models });
  }

  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /model: ai \? currentModel\(\)\?\.id \|\| null : null/, 'a terminal or a !command never gets a model');
  assert.match(composer, /send\(\{ type: 'models', kind \}\)/);
  assert.match(composer, /button\.hidden = kind === 'terminal' \|\| modelsOf\(kind\)\.length === 0;/, 'no selector when the agent lists no models');
  const commands = readFileSync(join(REPO, 'desktop/ui/js/commands.js'), 'utf8');
  assert.match(commands, /type: 'skill'[^}]*model: currentModel\(\)\?\.id \|\| null/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'models':\n\s*state\.models\[message\.kind\] = \{ list: message\.models, at: Date\.now\(\) \};\n\s*renderComposer\(\);/);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<button id="who"[^>]*><\/button>\n\s*<button id="model" class="chip"[^>]*hidden><\/button>/, 'the model sits right of the agent');
});

function zoomedLayer(scale, origin = { x: 0, y: 0 }) {
  const probes = [];
  const layer = {
    append(probe) {
      probes.push(probe);
      probe.getBoundingClientRect = () => ({ left: origin.x, top: origin.y, width: 100 * scale, height: 100 * scale });
      probe.remove = () => probes.splice(probes.indexOf(probe), 1);
    },
  };
  return { layer, probes };
}

test('a floating element lands where the screen shows its anchor at any zoom, inside a dialog too', async () => {
  const { floating } = await import('../js/dom.js');
  const created = [];
  globalThis.document = { createElement: () => created[created.push({ style: {} }) - 1], body: null };
  globalThis.window = { innerWidth: 1200, innerHeight: 800 };
  try {
    for (const [scale, origin] of [[1, { x: 0, y: 0 }], [1.25, { x: 0, y: 0 }], [0.8, { x: 0, y: 0 }], [0.96, { x: 300, y: 120 }]]) {
      const { layer, probes } = zoomedLayer(scale, origin);
      const node = { parentElement: layer, offsetWidth: 200, offsetHeight: 40, style: {} };
      const spot = floating(node);
      assert.equal(spot.width, 200 * scale, 'the size it takes on screen');
      assert.equal(spot.height, 40 * scale);
      assert.deepEqual(spot.view, { width: 1200, height: 800 });
      spot.moveTo(origin.x + 500, origin.y + 250);
      assert.equal(parseFloat(node.style.left) * scale + origin.x, origin.x + 500, `left at zoom ${scale}`);
      assert.equal(parseFloat(node.style.top) * scale + origin.y, origin.y + 250, `top at zoom ${scale}`);
      assert.equal(probes.length, 0, 'the measuring box never stays on the page');
    }
  } finally {
    delete globalThis.document;
    delete globalThis.window;
  }
  const placers = {
    'desktop/ui/js/motion.js': /function placeTip\(tip, target\) \{[\s\S]*?\n\}/,
    'desktop/ui/js/agent.js': /function placeCommitTip\(tip, hash\) \{[\s\S]*?\n\}/,
    'desktop/ui/js/sidebar.js': /function paintFlyout\(\) \{[\s\S]*?\n\}/,
    'desktop/ui/js/dialogs.js': /export function openMenu\([\s\S]*?\n\}/,
    'desktop/ui/js/settings.js': /function placePopover\(\) \{[\s\S]*?\n\}/,
  };
  for (const [file, pattern] of Object.entries(placers)) {
    const body = readFileSync(join(REPO, file), 'utf8').match(pattern)[0];
    assert.match(body, /floating\(/, `${file} places through floating()`);
    assert.doesNotMatch(body, /style\.(left|top) =|window\.inner(Width|Height)|\.offset(Width|Height) (?!\?)/, `${file} never mixes screen and unzoomed pixels`);
  }
});

test('the effort choices come from the chosen model, and each agent keeps its own effort', async () => {
  const { chosenEffort, effortChoices } = await import('../js/format.js');
  const low = { id: 'low', name: 'Low', description: '' };
  const max = { id: 'max', name: 'Max', description: '' };
  const ultra = { id: 'ultra', name: 'Ultra', description: 'Maximum reasoning with delegation' };
  const sol = { id: 'gpt-6.2-sol', name: 'GPT-6.2-Sol', efforts: [low, max, ultra], defaultEffort: 'low' };
  const luna = { id: 'gpt-6-luna', name: 'GPT-6-Luna', efforts: [low, max], defaultEffort: 'low' };
  const old = { id: 'gpt-old', name: 'Old' };
  assert.deepEqual(effortChoices([sol, luna], sol), [low, max, ultra], 'a chosen model offers its own levels');
  assert.deepEqual(effortChoices([sol, luna], null), [low, max], 'the default model offers only the levels every model has');
  assert.deepEqual(effortChoices([sol, old], null), []);
  assert.deepEqual(effortChoices([sol, luna], old), [], 'a model sent without levels has none');
  assert.deepEqual(effortChoices(undefined, null), []);
  assert.equal(chosenEffort([low, max], 'max'), max);
  assert.equal(chosenEffort([low, max], 'ultra'), null, 'a level the model does not offer falls back to the default');
  assert.equal(chosenEffort([low], null), null);

  const { state, currentEffort, effortsOf, setEffort, setModel, setWho } = await import('../js/state.js');
  const before = { overview: state.overview, who: state.who, model: { ...state.model }, effort: { ...state.effort }, models: state.models };
  try {
    state.overview = { kinds: ['claude', 'codex', 'terminal'] };
    state.models = { codex: { list: [sol, luna], at: 1 }, claude: { list: [{ id: 'claude-opus-5-5', name: 'Opus 5.5', efforts: [low, max] }], at: 1 } };
    setWho('codex');
    setModel('codex', null);
    assert.equal(currentEffort(), null, 'nothing chosen means the default of the agent');
    assert.deepEqual(effortsOf('codex'), [low, max]);
    setModel('codex', 'gpt-6.2-sol');
    setEffort('codex', 'ultra');
    assert.equal(currentEffort(), ultra);
    setModel('codex', 'gpt-6-luna');
    assert.equal(currentEffort(), null, 'a model without that level starts with its default');
    setWho('claude');
    assert.equal(currentEffort(), null, 'the effort of Codex never goes to Claude');
    setEffort('claude', 'max');
    assert.equal(currentEffort(), max);
    assert.deepEqual(effortsOf('terminal'), []);
  } finally {
    for (const kind of ['claude', 'codex']) {
      setModel(kind, before.model[kind] || null);
      setEffort(kind, before.effort[kind] || null);
    }
    Object.assign(state, { overview: before.overview, who: before.who, models: before.models });
  }

  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /effort: ai \? currentEffort\(\)\?\.id \|\| null : null/, 'a terminal or a !command never gets an effort');
  assert.match(composer, /button\.hidden = kind === 'terminal' \|\| effortsOf\(kind\)\.length === 0;/, 'no selector when the model lists no levels');
  const commands = readFileSync(join(REPO, 'desktop/ui/js/commands.js'), 'utf8');
  assert.match(commands, /type: 'skill'[^}]*effort: currentEffort\(\)\?\.id \|\| null/);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<button id="model" class="chip"[^>]*hidden><\/button>\n\s*<button id="effort" class="chip"[^>]*hidden><\/button>/, 'the effort sits right of the model');
});

test('remote control is off until chosen and only for Claude', async () => {
  const { state, setRemote } = await import('../js/state.js');
  assert.equal(state.remote, false, 'off by default');
  setRemote(true);
  assert.equal(state.remote, true);
  setRemote(false);
  const source = readFileSync(join(REPO, 'desktop/ui/js/state.js'), 'utf8');
  assert.match(source, /remote: storage\.get\(REMOTE_KEY\) === 'on'/);
  assert.match(source, /storage\.set\(REMOTE_KEY, on \? 'on' : null\)/);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /remoteControl: state\.remote && kind === 'claude'/);
  const commands = readFileSync(join(REPO, 'desktop/ui/js/commands.js'), 'utf8');
  assert.match(commands, /type: 'race'[^}]*remoteControl: state\.remote/);
  assert.match(commands, /type: 'skill'[^}]*remoteControl: state\.remote/);
  const actions = rust('src/pwa/actions.rs');
  assert.match(actions, /remote_control: remote_control && kind == AgentKind::Claude,/);
  assert.match(actions, /let remote_control = remote_control && draft\.kind == AgentKind::Claude;/);
  assert.match(rust('src/launch.rs'), /if record\.remote_control \{\n\s*args\.push\("--remote-control"\.to_string\(\)\);/);
});

test('every control, overlay and view moves with the same motion tokens, and reduced motion turns it all off', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  for (const name of ['--ease-out', '--ease-in', '--ease-spring', '--motion-fast', '--motion-base', '--motion-slow']) assert.match(css, new RegExp(`${name}: `), name);
  const animated = css.match(/^\.button, \.toggle, \.chip, [^{]+\{/m)[0];
  for (const control of ['.button', '.toggle', '.chip', '.filter', '.segmented button', '.tab', '.session-row', '.menu-item', '.palette-item', '.card', '.tile', '.icon-button', '.footer-icon', '.field']) {
    assert.ok(animated.includes(`${control},`) || animated.includes(`${control} {`), `${control} has transitions`);
  }
  assert.match(css, /\.button:active:not\(:disabled\)[^{]*\{ transform: scale\(0\.96\)/, 'buttons sink when pressed');
  for (const overlay of [/\.menu:not\(\[hidden\]\) \{ animation: pop-in/, /\.menu\.closing \{ animation: pop-out/, /\.palette:not\(\[hidden\]\) \{[^}]*animation: pop-in/, /\.dialog\[open\] \{ animation: dialog-in/, /\.dialog\[open\]::backdrop \{ animation: fade-in/, /\.toast \{ animation: toast-in/, /\.toast\.leaving \{ animation: toast-out/, /\.tip\.shown \{ opacity: 1;/]) {
    assert.match(css, overlay);
  }
  assert.match(css, /\.overview:not\(\[hidden\]\), \.help:not\(\[hidden\]\), \.settings-view:not\(\[hidden\]\) \{ animation: view-in/);
  assert.match(css, /\.agent-view:not\(\[hidden\]\) \{ animation: fade-in/, 'the terminal only fades, so xterm never measures a moving box');
  assert.match(css, /\.card-tools \{[^}]*opacity: 0; visibility: hidden;/, 'hover tools fade instead of popping');
  assert.match(css, /\.switch\[aria-checked="true"\] \.switch-knob \{ transform: translateX\(16px\); \}/);
  assert.match(css, /@media \(prefers-reduced-motion: reduce\) \{\n\s*\*, \*::before, \*::after \{ animation-duration: 1ms !important;[^}]*transition-duration: 1ms !important;/);
});

test('menus close with an animation, toasts slide out, and tooltips replace the native title', () => {
  const dialogs = readFileSync(join(REPO, 'desktop/ui/js/dialogs.js'), 'utf8');
  assert.match(dialogs, /export function menuShown\(\) \{\n\s*return !\$\('menu'\)\.hidden && menuClosing === null;/);
  assert.match(dialogs, /menu\.classList\.add\('closing'\);\n\s*menuClosing = setTimeout/);
  assert.match(dialogs, /clearTimeout\(menuClosing\);\n\s*menuClosing = null;\n\s*menu\.classList\.remove\('closing'\);/, 'a menu opened while closing comes back');
  for (const file of ['composer.js', 'main.js']) {
    const source = readFileSync(join(REPO, 'desktop/ui/js', file), 'utf8');
    assert.doesNotMatch(source, /\$\('menu'\)\.hidden/, `${file} asks menuShown, so a click during the close reopens`);
  }
  const toast = readFileSync(join(REPO, 'desktop/ui/js/toast.js'), 'utf8');
  assert.match(toast, /node\.classList\.add\('leaving'\);\n\s*setTimeout\(\(\) => node\.remove\(\), motionMs\('--motion-base'\)\);/);
  const motion = readFileSync(join(REPO, 'desktop/ui/js/motion.js'), 'utf8');
  assert.match(motion, /node\.dataset\.tip = title;\n\s*node\.removeAttribute\('title'\);/, 'the native tooltip never shows on top');
  assert.match(motion, /target\.closest\('dialog\[open\]'\) \|\| document\.body/, 'tooltips inside a dialog stay above it');
  assert.match(motion, /return reducedMotion\(\) \? 0 :/);
  assert.doesNotMatch(motion.split('\nexport function reducedMotion')[0], /window\.|document\./, 'importing motion.js touches nothing until used');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initTooltips\(\);/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8'), /<div id="tip" class="tip" role="tooltip"><\/div>/);
});

test('board cards glide only when the columns change, and settings controls finish moving before the page redraws', () => {
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /const moved = shownLayout !== '' && layout !== shownLayout && shownSession === state\.session && !reducedMotion\(\);/, 'no measuring on every tick, on the first paint or on a session switch');
  assert.match(board, /if \(!was \|\| was\.column !== node\.closest\('\.column'\)\.dataset\.column\) rise\(node, options\);\n\s*else glide\(node, was\.box, options\);/);
  assert.match(board, /slideThumb\(\$\('views'\)\);\n\s*slideThumb\(\$\('grid-size'\)\);/);
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /choose\(event\.currentTarget, \(\) => onPick\(option\)\)/);
  assert.match(settings, /event\.currentTarget\.setAttribute\('aria-checked', String\(!on\)\);\n\s*settle\(\(\) => onFlip\(!on\)\);/);
  assert.match(settings, /for \(const group of host\.querySelectorAll\('\.segmented'\)\) slideThumb\(group\);/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.segmented\.sliding::before \{[^}]*transform: translateX\(var\(--thumb-x\)\);[^}]*\}/);
});

test('an open session in the sidebar lists every one of its agents, each followed by its running subagents', () => {
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /const lines = expanded \? agents\.flatMap\(\(agent\) => \[summaryLine\(agent, onOpen\), \.\.\.\(agent\.subagents \|\| \[\]\)\.map\(\(sub\) => subagentSummary\(sub, agent, onOpen\)\)\]\) : \[\];/, 'one line per agent, whatever its state, with no +N standing for the others');
  assert.doesNotMatch(sidebar, /summary-rest/, 'no agent is folded into a count');
  assert.match(sidebar, /const mark = glyph\(agent, state\.frame\);/, 'the same mark the board and the list give the agent');
  assert.match(sidebar, /\{ class: 'summary sub', title: \[line\.role, line\.text\]\.filter\(Boolean\)\.join\('\\n'\), onclick: \(\) => onOpen\(agent\) \}/, 'a subagent opens its agent and has no data-agent, so it never drags');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.summary\.sub \{ padding-left: 48px; \}/, 'a subagent sits under the name of its agent');
});

test('a right click on a session in the sidebar offers to rename or delete that session', () => {
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /oncontextmenu: \(event\) => sessionMenu\(event, session\.name\)/);
  assert.match(sidebar, /openMenu\(event\.currentTarget, \[menuItem\(t\('Rename'\), \(\) => renameSession\(name\)\), menuItem\(t\('Delete'\), \(\) => deleteSession\(name\)\)\], false\);/);
  assert.match(sidebar, /closeMenu\(\);\n\s*act\(\);/, 'the menu closes before the question opens');
  assert.match(sidebar, /oncontextmenu: \(event\) => agentMenu\(event, agent\)/, 'each agent gets the same kind of menu');
  assert.match(sidebar, /menuItem\(t\('Rename'\), \(\) => rename\(agent\)\)/);
  const commands = readFileSync(join(REPO, 'desktop/ui/js/commands.js'), 'utf8');
  assert.match(commands, /export async function renameSession\(name, arg\) \{[\s\S]*?value: name,[\s\S]*?if \(name === state\.session\) state\.pendingSession = to\.trim\(\);\n\s*send\(\{ type: 'renameSession', name, to \}\);/, 'renaming another session keeps the one on screen');
  assert.match(commands, /export async function deleteSession\(name\) \{[\s\S]*?send\(\{ type: 'deleteSession', name \}\)/);
  assert.match(commands, /case 'rename-session':\n\s*renameSession\(state\.session, arg\)/, 'the slash command still renames the session on screen');
  assert.match(commands, /case 'delete-session':\n\s*deleteSession\(arg \|\| state\.session\);/);
});

test('a code agent behind its release shows a card that updates it, and a dismissed version stays quiet', async () => {
  const { versionAtLeast } = await import('../js/format.js');
  assert.equal(versionAtLeast('1.5.0', '1.5.0'), true);
  assert.equal(versionAtLeast('1.10.0', '1.9.3'), true, 'parts compare as numbers');
  assert.equal(versionAtLeast('1.5.1', '1.5.3'), false);
  assert.equal(versionAtLeast('2.0.0', '1.99.99'), true);
  assert.equal(versionAtLeast(null, '1.0.0'), false, 'a version that cannot be read is no update');
  const { agentName, dismissedFor } = await import('../js/agentupdates.js');
  assert.equal(agentName('pi'), 'Pi');
  assert.equal(agentName('cursor'), 'Cursor');
  assert.equal(agentName('kiro'), 'Kiro');
  assert.equal(agentName('antigravity'), 'Antigravity', 'its name, not the agy command');
  assert.equal(dismissedFor({ pi: '1.5.0' }, { kind: 'pi', latest: '1.5.0' }), true);
  assert.equal(dismissedFor({ pi: '1.5.0' }, { kind: 'pi', latest: '1.6.0' }), false, 'a newer version asks again');
  assert.equal(dismissedFor({}, { kind: 'pi', latest: '1.5.0' }), false);
  const source = readFileSync(join(REPO, 'desktop/ui/js/agentupdates.js'), 'utf8');
  assert.match(source, /card\.agent = await invoke\('update_agent', \{ kind: card\.update\.kind, session: state\.session \}\);/, 'only the kind and the session leave the window');
  assert.match(source, /const version = await invoke\('agent_version', \{ kind: card\.update\.kind \}\)/, 'the version is read again once the terminal ends');
  assert.match(source, /if \(agent\) send\(\{ type: 'erase', agent: agent\.id \}\);/, 'a terminal that worked does not stay on the board, and does not go to the trash either');
  assert.match(source, /onclick: \(\) => close\(card, card\.phase === 'available'\)/, 'closing the offer remembers its version, closing a result does not');
  assert.match(source, /if \(card\.phase === 'failed' && findAgent\(card\.agent\)\) return h\('button'[^\n]*t\('Open terminal'\)\);/, 'a failed update points at its terminal');
  assert.match(source, /\$\('toasts'\)\.prepend\(card\.node\);/, 'above the passing toasts');
  assert.match(source, /card\.node\.replaceChildren\(\.\.\.parts\.filter\(Boolean\)\);/, 'a card without an action draws no "null"');
  const toast = readFileSync(join(REPO, 'desktop/ui/js/toast.js'), 'utf8');
  assert.match(toast, /const passing = \(\) => host\.querySelectorAll\('\.toast:not\(\.agent-update\)'\);\n\s*while \(passing\(\)\.length > LIMIT\) passing\(\)\[0\]\.remove\(\);/, 'a burst of toasts never pushes an update card away');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /connect\(onMessage, REMOTE\)[\s\S]*?\}\);\n\s*if \(!REMOTE\) checkAgentUpdates\(openAgent\);/, 'checked every time Octo opens, without holding up the first paint');
  assert.match(main, /watchInstalls\(message\.agents\);\n\s*watchAgentUpdates\(message\.agents\);/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.agent-update \{ position: relative; display: flex;[^}]*pointer-events: auto; \}/, 'the card takes clicks inside the toast column');
  const i18n = readFileSync(join(REPO, 'desktop/ui/js/i18n.js'), 'utf8');
  assert.match(i18n, /'\{name\} update available': 'Atualização de \{name\} disponível'/);
  assert.match(i18n, /Update: 'Atualizar'/);
});

test('the release notes come newest first, in English and Portuguese, one line for one line', async () => {
  const { NOTES, noteItems, notesUnseen } = await import('../js/notes.js');
  assert.ok(NOTES.length >= 2, 'there is a history to see');
  const versions = NOTES.map((note) => note.version.split('.').map(Number));
  for (let index = 1; index < versions.length; index++) {
    const [a, b] = [versions[index - 1], versions[index]];
    assert.ok(a[0] > b[0] || (a[0] === b[0] && (a[1] > b[1] || (a[1] === b[1] && a[2] > b[2]))), `${NOTES[index - 1].version} comes before ${NOTES[index].version}`);
  }
  for (const note of NOTES) {
    assert.match(note.version, /^\d+\.\d+\.\d+$/);
    assert.match(note.date, /^\d{4}-\d{2}-\d{2}$/);
    assert.ok(note.en.length > 0, note.version);
    assert.equal(note['pt-BR'].length, note.en.length, `every line of ${note.version} has its Portuguese`);
    for (const line of [...note.en, ...note['pt-BR']]) assert.ok(line.trim().length > 0 && !line.includes('\n'), note.version);
  }
  const version = rust('Cargo.toml').match(/^version = "([^"]+)"/m)[1];
  assert.equal(NOTES[0].version, version, 'a release says what is new in it');
  assert.deepEqual(noteItems(NOTES[0], 'pt-BR'), NOTES[0]['pt-BR']);
  assert.deepEqual(noteItems(NOTES[0], 'fr'), NOTES[0].en, 'a language without notes falls back to English');
  assert.equal(notesUnseen(null), true, 'the first time the dot shows');
  assert.equal(notesUnseen(NOTES[0].version), false, 'once read it goes away');
  assert.equal(notesUnseen(NOTES[1].version), true, 'and comes back with the next version');
  const notes = readFileSync(join(REPO, 'desktop/ui/js/notes.js'), 'utf8');
  assert.match(notes, /storage\.set\(SEEN_KEY, latest\.version\);\n\s*paintButton\(\);/, 'opening the notes marks them read');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /function openUpdates\(\) \{\n\s*pickSection\('Updates'\);\n\s*if \(state\.active === 'settings'\) renderSettings\(\);\n\s*else openPage\('settings'\);/, 'all the notes open on the Updates section, also when Settings is already open');
  assert.match(main, /initNotes\(openUpdates\);/);
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /h\('div', \{ class: 'notes' \}, NOTES\.map\(\(note\) => noteBlock\(note, note\.version === state\.version\)\)\),/, 'Updates lists every release, marking the one running');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<span class="volume-value">100%<\/span>\s*<\/div>\s*<button id="whats-new" class="footer-icon whats-new"[^>]*data-i18n-label="What's new"[^>]*><\/button>\s*<button id="sidebar-toggle"/, 'with the other icons of the sidebar, before the toggle');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.whats-new\.unseen::after \{[^}]*background: var\(--color-accent\);/, 'a pink dot while there are notes not read');
});

test('every icon of the sidebar footer fits in one row at the narrowest sidebar', async () => {
  const { SIDEBAR_MIN } = await import('../js/format.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  const icons = html.match(/<footer class="sidebar-footer">([\s\S]*?)<\/footer>/)[1].match(/<button /g).length;
  const size = Number(css.match(/\.footer-icon \{[^}]*width: (\d+)px;/)[1]);
  const gap = Number(css.match(/\.sidebar-footer \{[^}]*gap: (\d+)px;/)[1]);
  const [, , sides] = css.match(/\.sidebar \{[^}]*padding: (\d+)px (\d+)px \d+px;/).map(Number);
  const border = Number(css.match(/\.sidebar \{[^}]*border-right: (\d+)px solid/)[1]);
  assert.ok(SIDEBAR_MIN - 2 * sides - border >= icons * size + (icons - 1) * gap, `${icons} icons need ${icons * size + (icons - 1) * gap}px`);
});

test('the sidebar is as wide as the user left it, within limits, on every screen', async () => {
  const { SIDEBAR_DEFAULT, SIDEBAR_MAX, SIDEBAR_MIN, sidebarWidth } = await import('../js/format.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.equal(SIDEBAR_DEFAULT, Number(css.match(/--sidebar: (\d+)px;/)[1]), 'the first paint has the same width');
  assert.equal(sidebarWidth(null), SIDEBAR_DEFAULT, 'nothing saved yet');
  assert.equal(sidebarWidth('not a number'), SIDEBAR_DEFAULT);
  assert.equal(sidebarWidth(''), SIDEBAR_DEFAULT);
  assert.equal(sidebarWidth('320'), 320);
  assert.equal(sidebarWidth(320.6), 321);
  assert.equal(sidebarWidth(0), SIDEBAR_MIN);
  assert.equal(sidebarWidth(9999), SIDEBAR_MAX);
  const windows = JSON.parse(rust('desktop/tauri.conf.json')).app.windows;
  assert.ok(windows.every((window) => window.minWidth - SIDEBAR_MAX >= 600), 'the widest sidebar still leaves room for the screen beside it');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<\/aside>\s*<div id="sidebar-resize"[^>]*role="separator"[^>]*tabindex="0"[^>]*><\/div>\s*<main class="main">/, 'beside the sidebar, outside of any one view');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /handle\.setPointerCapture\(event\.pointerId\)/, 'a drag over a terminal keeps resizing');
  assert.match(sidebar, /storage\.set\(key, width === fallback \? null : String\(width\)\)/);
  assert.match(sidebar, /handle\.addEventListener\('dblclick', \(\) => \{\n\s*apply\(fallback\);/);
  assert.match(sidebar, /event\.key !== 'ArrowLeft' && event\.key !== 'ArrowRight'/, 'it also works from the keyboard');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initSidebarWidth\(\);/);
});

test('the grid keeps its tiles in place until an agent asks for attention or finishes', async () => {
  const { arrangeGrid } = await import('../js/format.js');
  const working = (id) => agent({ id, state: 'working' });
  const first = arrangeGrid([], new Map(), [working(1), working(2), working(3)]);
  assert.deepEqual(first.order, [1, 2, 3], 'the first time takes the order it gets');
  const clicked = arrangeGrid(first.order, first.columns, [working(2), working(1), working(3)]);
  assert.deepEqual(clicked.order, [1, 2, 3], 'the hub moving the agent someone clicked or typed into moves nothing');
  const needs = arrangeGrid(clicked.order, clicked.columns, [working(1), working(2), agent({ id: 3, state: 'paused' })]);
  assert.deepEqual(needs.order, [3, 1, 2], 'an agent that starts waiting comes first');
  const done = arrangeGrid(needs.order, needs.columns, [working(1), agent({ id: 2, state: 'done' }), agent({ id: 3, state: 'paused' })]);
  assert.deepEqual(done.order, [2, 3, 1], 'so does one that finishes');
  const still = arrangeGrid(done.order, done.columns, [working(1), agent({ id: 2, state: 'done' }), agent({ id: 3, state: 'paused' })]);
  assert.deepEqual(still.order, [2, 3, 1], 'it moves once, on the change');
  const seen = arrangeGrid(still.order, still.columns, [working(1), agent({ id: 2, state: 'idle' }), working(3)]);
  assert.deepEqual(seen.order, [2, 3, 1], 'going back to work or being seen moves nothing');
  const reopened = arrangeGrid([2, 3, 1], new Map(), [agent({ id: 1, state: 'done' }), working(2), working(3)]);
  assert.deepEqual(reopened.order, [2, 3, 1], 'reopening the app raises nothing');
  const fresh = arrangeGrid(seen.order, seen.columns, [working(1), working(2), working(4)]);
  assert.deepEqual(fresh.order, [2, 1, 4], 'a removed agent closes its gap and a new one takes the free place at the end');
  const grid = readFileSync(join(REPO, 'desktop/ui/js/grid.js'), 'utf8');
  assert.match(grid, /const list = gridAgents\(\);/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /peekRequest\(gridAgents\(\), rowsOnScreen\(\)\)/, 'previews follow the tiles on screen');
});

test('a double click on the title of a session renames it from the board, the list and the grid', async () => {
  const { PT } = await import('../js/i18n.js');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /\$\('session-title'\)\.addEventListener\('dblclick', \(\) => state\.session && renameSession\(state\.session\)\);/, 'the same rename as the sidebar');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<header class="overview-head">[\s\S]*?<h1 id="session-title"[^>]*title="Double click to rename"[^>]*>[\s\S]*?<div id="board"/, 'one title above all three views');
  assert.equal(PT['Double click to rename'], 'Clique duplo para renomear');
});

test('a double click on the title of an agent or on its tab renames it, and only an agent tab does', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /\$\('agent-title'\)\.addEventListener\('dblclick', \(\) => watching\(\) && findAgent\(state\.active\) && rename\(findAgent\(state\.active\)\)\);/, 'the same rename as the button and ctrl E');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div id="agent-title" class="agent-title" title="Double click to rename" data-i18n-title="Double click to rename"><\/div>/, 'on the element that stays, since the title inside is redrawn every second');
  const tabs = readFileSync(join(REPO, 'desktop/ui/js/tabs.js'), 'utf8');
  assert.match(tabs, /import \{ rename \} from '\.\/agent\.js';/);
  assert.match(tabs, /ondblclick: findAgent\(id\) \? \(\) => rename\(findAgent\(id\)\) : null,/, 'the overview and the pages keep their names');
});

test('the panel of an agent is as wide as the user left it and never scrolls sideways', async () => {
  const { DETAILS_DEFAULT, DETAILS_MAX, DETAILS_MIN, detailsWidth } = await import('../js/format.js');
  const { PT } = await import('../js/i18n.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const rule = (selector) => css.split(`\n${selector} {`)[1].split('}')[0];
  assert.equal(DETAILS_DEFAULT, Number(css.match(/--details: (\d+)px;/)[1]), 'the first paint has the same width');
  assert.equal(detailsWidth(null), DETAILS_DEFAULT);
  assert.equal(detailsWidth('not a number'), DETAILS_DEFAULT);
  assert.equal(detailsWidth('320'), 320);
  assert.equal(detailsWidth(0), DETAILS_MIN);
  assert.equal(detailsWidth(9999), DETAILS_MAX);
  assert.match(rule('.details'), /width: var\(--details\)/);
  assert.match(rule('.details'), /max-width: 55%/, 'the terminal keeps its room on a small window');
  assert.match(rule('.details'), /overflow-x: hidden/);
  assert.match(rule('.subagent-meta'), /min-width: 0/, 'a long activity shrinks instead of pushing the panel');
  assert.match(rule('.subagent-meta'), /text-overflow: ellipsis/);
  assert.match(rule('.subagent-text'), /overflow-wrap: anywhere/, 'a long path wraps');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div id="terminal"[^>]*><\/div>\s*<\/div>\s*<div id="details-resize"[^>]*role="separator"[^>]*tabindex="0"[^>]*><\/div>\s*<aside id="details"/, 'between the terminal and the panel');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.equal(sidebar.match(/setPointerCapture/g).length, 1, 'both panels resize through the same code');
  assert.match(sidebar, /growKey: 'ArrowLeft'/, 'this panel grows to the left');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initDetailsWidth\(\);/);
  assert.equal(PT['Resize the agent panel'], 'Redimensionar o painel do agente');
});

test('an agent moves by dragging it onto a session of the sidebar, and a drag never opens it', async () => {
  const { canMove } = await import('../js/format.js');
  assert.equal(canMove(agent({ session: 'default' }), 'work'), true);
  assert.equal(canMove(agent({ session: 'work' }), 'work'), false, 'it is already there');
  assert.equal(canMove(agent({ session: 'default', starting: true }), 'work'), false, 'the launcher still holds its own copy of the record');
  assert.equal(canMove(agent({ session: 'default', state: 'exited' }), 'work'), true, 'a stopped agent moves too');
  assert.equal(canMove(null, 'work'), false);
  assert.equal(canMove(agent({}), null), false);
  const drag = readFileSync(join(REPO, 'desktop/ui/js/drag.js'), 'utf8');
  assert.match(drag, /if \(session\) send\(\{ type: 'moveAgent', agent: agent\.id, session \}\);/);
  assert.match(drag, /#board \.card, #list-body \.row, #grid \.tile-head, #sessions \.summary/, 'a tile drags by its head: its screen is a terminal to select from');
  assert.match(drag, /closest\('\.session'\)\?\.querySelector\('\.session-row\[data-session\]'\)/, 'a drop counts anywhere on an expanded session, not only on its row');
  assert.doesNotMatch(drag, /addEventListener\('blur'/, 'the capture of the pointer says when a drag is lost');
  const sidebarCode = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebarCode, /dataset: \{ agent: String\(agent\.id\) \}/, 'an agent listed in the sidebar drags from there too');
  assert.match(sidebarCode, /\[agent\.id, agent\.name, agent\.state, agent\.starting, agent\.kind, agent\.model, \(agent\.subagents \|\| \[\]\)\.map\(\(sub\) => \[sub\.role, sub\.description, sub\.startedAt\]\)\]/, 'a line never keeps the id of another agent with the same name, nor an old provider or model');
  assert.match(drag, /\.xterm/, 'nothing drags out of a terminal');
  assert.match(drag, /addEventListener\('click', swallow, \{ capture: true, once: true \}\)/);
  assert.match(drag, /event\.key === 'Escape'/, 'a drag can be called off');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8'), /class: 'session-row', type: 'button', dataset: \{ session: session\.name \}/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initAgentDrag\(render\);/);
  assert.match(rust('src/pwa/actions.rs'), /PhoneMsg::MoveAgent \{ agent, session \} => move_agent\(hub, agent, &session, reply\)/);
});

test('the agents of a session keep the order the user drags them to in the sidebar, and only the sidebar follows it', async () => {
  const { inOrder, placeAgent } = await import('../js/format.js');
  const list = [1, 2, 3, 4].map((id) => agent({ id }));
  const ids = (agents) => agents.map((item) => item.id);
  assert.deepEqual(ids(inOrder(list, undefined)), [1, 2, 3, 4], 'nothing saved keeps the order the core sends');
  assert.deepEqual(ids(inOrder(list, 'junk')), [1, 2, 3, 4]);
  assert.deepEqual(ids(inOrder(list, [3, 1])), [3, 1, 2, 4], 'an agent never placed follows the placed ones, in the order of the core');
  assert.deepEqual(ids(inOrder(list, [9, 4, 2])), [4, 2, 1, 3], 'a removed agent leaves no gap');
  assert.deepEqual(ids(list), [1, 2, 3, 4], 'the list of the core is left as it was');
  assert.deepEqual(placeAgent([1, 2, 3, 4], 4, 0), [4, 1, 2, 3]);
  assert.deepEqual(placeAgent([1, 2, 3, 4], 1, 3), [2, 3, 4, 1]);
  assert.deepEqual(placeAgent([1, 2, 3, 4], 2, 99), [1, 3, 4, 2]);
  assert.deepEqual(placeAgent([1, 2, 3, 4], 2, -1), [2, 1, 3, 4]);
  const drag = readFileSync(join(REPO, 'desktop/ui/js/drag.js'), 'utf8');
  assert.match(drag, /const SIDEBAR_LINE = '#sessions \.summary\[data-agent\]';/);
  assert.match(drag, /sidebar: source\.matches\(SIDEBAR_LINE\)/, 'a card of the board, a row or a tile only moves between sessions');
  assert.match(drag, /if \(!session \|\| under\.closest\('\.session-row'\) \|\| session\.querySelector\('\.session-row\[data-session\]'\)\?\.dataset\.session !== moving\.agent\.session\) return null;/, 'only inside its own session, below its title');
  assert.match(drag, /line\.dataset\.agent !== String\(moving\.agent\.id\)/, 'a sidebar redrawn under the drag still leaves the agent out of its own count');
  assert.match(drag, /else if \(slot\) reorder\(agent, slot\.at\);/, 'another session under the pointer still moves the agent there');
  assert.match(drag, /orderSession\(agent\.session, next\);\n\s*reordered\(\);/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initAgentDrag\(render\);/, 'the new order shows as soon as the agent is dropped');
  const state = readFileSync(join(REPO, 'desktop/ui/js/state.js'), 'utf8');
  assert.match(state, /const ORDER_KEY = 'octo\.agentOrder';/);
  assert.match(state, /storage\.set\(ORDER_KEY, JSON\.stringify\(state\.order\)\);/, 'kept per device, like the tabs');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /function sessionItem\(session, onSelect, onOpen\) \{\n\s*const agents = sessionAgents\(session\.name\);/);
  assert.match(sidebar, /session\.agents, sessionAgents\(session\.name\)\.map\(agentSignature\)/, 'a new order redraws the sidebar');
  for (const file of ['board.js', 'list.js', 'grid.js']) assert.doesNotMatch(readFileSync(join(REPO, 'desktop/ui/js', file), 'utf8'), /sessionAgents/, file);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.summary\.drop-before \{ box-shadow: inset 0 2px 0 var\(--color-accent\); \}/, 'a line shows where the agent lands');
  assert.match(css, /\.summary\.drop-after \{ box-shadow: inset 0 -2px 0 var\(--color-accent\); \}/);
});

test('an agent on screen only stays silent while the window has the focus', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /detectAlerts\(alerting\.previous, agents, watching\(\) && document\.hasFocus\(\) \? state\.active : null,/, 'with the app in the background the person is not watching it');
});

test('the tools of a card take the click on the whole button, above the time that fades under them', async () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.card-tools \{ position: absolute; z-index: 1;/, 'a faded time is a stacking context that comes later in the card and would take the click');
  assert.doesNotMatch(css.match(/\.card-tools \{[^}]*\}/)[0], /transform/, 'the button never slides under the mouse as the card is entered');
  assert.match(css, /\.card:has\(\.card-tools:active\), \.row:has\(\.card-tools:active\), \.card-tools \.icon-button:active \{ transform: none; \}/, 'pressing never shrinks the button from under the mouse');
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /class: 'card-tools', onclick: \(event\) => event\.stopPropagation\(\)/, 'a near miss never opens the agent');
});

test('a kept node with a button held down survives a new signature until the button is let go', async () => {
  const { keep } = await import('../js/dom.js');
  let held = false;
  const built = [];
  const build = () => {
    const node = { querySelector: (selector) => (selector === 'button:active' && held ? {} : null) };
    built.push(node);
    return node;
  };
  const cache = new Map();
  const first = keep(cache, 1, 'a', build);
  assert.equal(keep(cache, 1, 'a', build), first);
  held = true;
  assert.equal(keep(cache, 1, 'b', build), first, 'the card under a pressed button is not swapped mid-click');
  held = false;
  assert.notEqual(keep(cache, 1, 'b', build), first, 'and it catches up once released');
  assert.equal(built.length, 2);
});

test('pinned tabs stay together on the left and a tab only moves inside its own group', async () => {
  const { arrangeTabs, moveTab, tabRange } = await import('../js/format.js');
  const pinned = new Set(['overview', 3]);
  assert.deepEqual(arrangeTabs([1, 'overview', 2, 3], pinned), ['overview', 3, 1, 2]);
  assert.deepEqual(arrangeTabs([1, 2], new Set()), [1, 2]);
  const tabs = ['overview', 3, 1, 2, 'settings'];
  assert.deepEqual(tabRange(tabs, pinned, 3), { low: 0, high: 1 });
  assert.deepEqual(tabRange(tabs, pinned, 2), { low: 2, high: 4 });
  assert.deepEqual(moveTab(tabs, pinned, 2, 4), ['overview', 3, 1, 'settings', 2]);
  assert.deepEqual(moveTab(tabs, pinned, 3, 0), [3, 'overview', 1, 2, 'settings']);
  assert.deepEqual(moveTab(tabs, pinned, 'settings', 0), ['overview', 3, 'settings', 1, 2], 'stops at the first free place');
  assert.deepEqual(moveTab(tabs, pinned, 'overview', 4), [3, 'overview', 1, 2, 'settings'], 'stops at the last pinned place');
  assert.equal(moveTab(tabs, pinned, 1, 2), tabs, 'no move, same list');
  assert.equal(moveTab(tabs, pinned, 99, 0), tabs, 'a tab that is not open');
});

test('pinning moves a tab to the end of the pinned group and unpinning to the start of the others', async () => {
  const { arrangeTabs } = await import('../js/format.js');
  assert.deepEqual(arrangeTabs(['overview', 1, 2, 3], new Set(['overview', 2])), ['overview', 2, 1, 3]);
  assert.deepEqual(arrangeTabs(['overview', 2, 1, 3], new Set([2])), [2, 'overview', 1, 3]);
});

test('closing the tab on screen goes to the overview, or to its neighbour when the overview was closed too', async () => {
  const { tabAfterClosing } = await import('../js/format.js');
  assert.equal(tabAfterClosing(['overview', 1, 2], 2), 'overview', 'as it always did');
  assert.equal(tabAfterClosing([1, 2, 3], 1), 2, 'the tab that took its place');
  assert.equal(tabAfterClosing([1, 2], 2), 2, 'the last one closed, so the one before it');
  assert.equal(tabAfterClosing([], 0), 'overview', 'nothing left: the overview comes back');
});

test('the tabs of older versions gain a pinned overview once, and a saved choice is respected', async (context) => {
  const stored = new Map();
  globalThis.window = { localStorage: { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value), removeItem: (key) => stored.delete(key) } };
  context.after(() => {
    delete globalThis.window;
  });
  stored.set('orkai.tabs', JSON.stringify([7, 'settings']));
  const upgraded = await import('../js/state.js?tabs=upgraded');
  assert.deepEqual(upgraded.state.tabs, ['octo', 'overview', 7, 'settings'], 'the Octo tab comes first, pinned next to the overview');
  assert.deepEqual([...upgraded.state.pinned], ['overview', 'octo']);
  assert.deepEqual(JSON.parse(stored.get('orkai.tabs')), ['octo', 'overview', 7, 'settings'], 'and is saved at once, so it is offered a single time');
  upgraded.pinTab('overview', false);
  upgraded.pinTab('octo', false);
  assert.deepEqual(JSON.parse(stored.get('octo.pinnedTabs')), []);
  const unpinned = await import('../js/state.js?tabs=unpinned');
  assert.deepEqual([...unpinned.state.pinned], [], 'the pin taken off stays off after a restart');
  stored.set('orkai.tabs', JSON.stringify([7, 'overview', 8]));
  stored.set('octo.pinnedTabs', JSON.stringify([8]));
  const saved = await import('../js/state.js?tabs=saved');
  assert.deepEqual(saved.state.tabs, [8, 7, 'overview'], 'pinned first whatever was stored');
  stored.set('orkai.tabs', JSON.stringify([7]));
  stored.set('octo.pinnedTabs', JSON.stringify([]));
  const closed = await import('../js/state.js?tabs=closed');
  assert.deepEqual(closed.state.tabs, [7], 'a closed overview stays closed');
});

test('the tabs keep their shortcuts, drag inside the strip and can be chosen from the menu', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /state\.tabs\.filter\(\(tab\) => tab !== OVERVIEW_TAB\)\[Number\(event\.key\) - 1\]/, 'alt 1 is still the first tab that is not the overview, ctrl ] is the overview');
  assert.match(main, /function showOverview\(\) \{\n\s*if \(!state\.tabs\.includes\(OVERVIEW_TAB\)\)/, 'every way back to the overview brings its tab back');
  const drag = readFileSync(join(REPO, 'desktop/ui/js/drag.js'), 'utf8');
  assert.match(drag, /const TAB_CONTROLS = '\.tab-close, \.tab-pin';/, 'the buttons of a tab never start a drag');
  assert.match(drag, /state\.tabs = tabMoving\.before;/, 'a drag called off puts the order back');
  const tabs = readFileSync(join(REPO, 'desktop/ui/js/tabs.js'), 'utf8');
  assert.match(tabs, /role: 'menuitemcheckbox', onclick: \(\) => setTabOpen\(id, !state\.tabs\.includes\(id\)\)/);
  assert.match(tabs, /oncontextmenu: \(event\) => tabMenu\(event, id\)/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.tab-rows \{[^}]*max-height: calc\(100vh - 72px\); overflow-y: auto;/, 'many agents scroll inside the menu');
});

test('both side panels collapse from a button at the bottom, and remember it', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(css, /\.details-toggle \{ position: absolute; right: 12px; bottom: 12px; z-index: 2; background: var\(--color-surface-raised\); border: 1px solid var\(--color-border\); \}/, 'the button has its own surface, so it is found over the terminal and the panel');
  assert.ok(!/:root\[data-details="collapsed"\] \.term-column/.test(css), 'a collapsed agent panel leaves no empty rail: the terminal takes the whole width');
  assert.match(css, /\.footer-icon \{[^}]*width: 32px; height: 32px;/);
  assert.match(css, /\.sidebar-footer \{[^}]*position: sticky; bottom: 0;/, 'a long list of sessions never pushes the button away');
  assert.match(html, /<aside id="details" class="details"><\/aside>\s*<button id="details-toggle"/, 'docked to the panel, outside it, so it is still there to expand it');
  assert.match(css, /:root\[data-details="collapsed"\] \.details, :root\[data-details="collapsed"\] \.details-resize \{ display: none; \}/);
  assert.match(css, /:root\[data-sidebar="collapsed"\] \.sidebar \{ width: 56px; \}/);
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /storage\.set\(key, collapsed \? 'on' : null\);/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initPanelToggles\(\(\) => \{\n\s*if \(watching\(\)\) terminal\.focus\(\);/, 'the keyboard goes back to the terminal');
});

test('both side panels slide closed and open instead of jumping, and reduced motion skips the slide', () => {
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  const toggle = sidebar.match(/button\.addEventListener\('click', \(\) => \{[\s\S]*?\n {2}\}\);/)[0];
  assert.ok(toggle.indexOf("motionMs('--motion-slow')") < toggle.indexOf('paint();'), 'reading the token flushes the style, so it happens before the new state or nothing would slide');
  assert.match(toggle, /document\.documentElement\.dataset\[name\] = collapsed \? 'closing' : 'opening';\n\s*settling = setTimeout\(paint, ms\);/);
  assert.match(toggle, /clearTimeout\(settling\);/, 'a click in the middle of a slide turns it around');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /:root\[data-sidebar="closing"\] \.sidebar, :root\[data-sidebar="opening"\] \.sidebar \{ overflow: hidden; transition: width var\(--motion-slow\) var\(--ease-out\); \}/);
  assert.match(css, /:root\[data-sidebar="closing"\] \.sidebar \{ width: 56px; \}/, 'the same width the collapsed sidebar has');
  assert.match(css, /:root\[data-sidebar="closing"\] \.sidebar > \*, :root\[data-sidebar="opening"\] \.sidebar > \* \{ width: calc\(var\(--sidebar\) - 24px\); \}/, 'the content keeps its width and is clipped instead of wrapping while it slides');
  assert.match(css, /:root\[data-details="closing"\] \.details \{ width: 0; padding-left: 0; padding-right: 0; border-left-width: 0; opacity: 0; transition: width var\(--motion-slow\)/, 'the padding of the panel closes with it');
  assert.match(css, /:root\[data-details="opening"\] \.details \{ animation: details-in var\(--motion-slow\) var\(--ease-out\); \}/, 'a panel that was not drawn can only grow through an animation');
  assert.match(css, /@keyframes details-in \{ from \{ width: 0; padding-left: 0; padding-right: 0; opacity: 0; \} \}/);
  const resizeMs = Number(readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8').match(/const RESIZE_MS = (\d+);/)[1]);
  assert.ok(resizeMs > 16, 'the terminal fits once, after the slide, not on every frame');
});

test('the bell shows off whenever no sound would play, and a click from off makes sound play', async () => {
  const { RESTORED_VOLUME, soundFlip, soundOn } = await import('../js/format.js');
  const on = { notify: true, notify_sound: true, notify_volume: 70 };
  assert.equal(soundOn(on), true);
  assert.equal(soundOn({ ...on, notify_sound: false }), false, 'the chime is off');
  assert.equal(soundOn({ ...on, notify: false }), false, 'every alert is off');
  assert.equal(soundOn({ ...on, notify: false, notify_sound: false }), false);
  assert.equal(soundOn({ ...on, notify_volume: 0 }), false, 'volume zero is silence');
  assert.deepEqual(soundFlip(on), { notify_sound: false }, 'off leaves the notifications and the volume alone');
  assert.deepEqual(soundFlip({ ...on, notify_sound: false }), on, 'the volume comes back as it was');
  assert.deepEqual(soundFlip({ ...on, notify: false }), on, 'alerts come back with the sound');
  assert.deepEqual(soundFlip({ ...on, notify: false, notify_sound: false }), on);
  assert.deepEqual(soundFlip({ ...on, notify_volume: 0 }), { ...on, notify_volume: RESTORED_VOLUME }, 'unmuting from zero makes a sound you can hear');
  const { ICON_BELL, ICON_BELL_OFF } = await import('../js/icons.js');
  assert.match(ICON_BELL_OFF, /m2 2 20 20/, 'the crossed bell');
  assert.doesNotMatch(ICON_BELL, /m2 2 20 20/);
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /button\.replaceChildren\(svg\(on \? ICON_BELL : ICON_BELL_OFF\)\);/);
  assert.match(settings, /button\.setAttribute\('aria-pressed', String\(on\)\);/);
  assert.match(settings, /button\.setAttribute\('aria-label', name\);\n\s+button\.title = name;/);
  assert.match(settings, /const name = on \? t\('Sound on'\) : t\('Sound off'\);/);
  const save = settings.match(/async function save\(changes\) \{[\s\S]*?\n\}/)[0];
  assert.ok(save.indexOf('renderSound();') < save.indexOf("invoke('save_settings'"), 'the bell answers before the disk does');
  assert.match(save, /toast\(String\(err\), 'error'\);\n\s+if \(turn === saves\) current = acked;/, 'a failed save goes back to what was saved');
  assert.match(settings, /function flipSound\(\) \{[\s\S]*?save\(soundFlip\(current\.config\)\);\n\s+render\(\);/, 'Settings follows the bell right away');
  assert.match(settings, /toggle\(config\.notify_sound, \(on\) => save\(\{ notify_sound: on \}\), t\('Octo chime'\)\)/, 'and the bell follows Settings through the same save');
  assert.match(settings, /toggle\(config\.notify, \(on\) => save\(\{ notify: on \}\), t\('Alerts'\)\)/);
  assert.match(settings, /onclick: playChimes \}, t\('Play'\)\)/, 'the preview stays');
  const settingsRust = rust('desktop/src/settings.rs');
  assert.doesNotMatch(settingsRust.match(/pub fn play_chime[\s\S]*?\n\}/)[0], /notify/, 'the preview plays whatever the bell says');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initSound\(\);/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.footer-icon\[aria-pressed="false"\] \{ color: var\(--color-text-faint\); \}\n\.footer-icon:hover \{ color: var\(--color-text\); \}/, 'faint when off, and hover still answers');
  const i18n = readFileSync(join(REPO, 'desktop/ui/js/i18n.js'), 'utf8');
  assert.match(i18n, /'Sound on': 'Som ligado'/);
  assert.match(i18n, /'Sound off': 'Som desligado'/);
  assert.doesNotMatch(settings, /Off uses the system bell/, 'the window has no system bell');
});

test('the volume lives in Settings and in a popover over the bell, and both stay in sync', async () => {
  const { RESTORED_VOLUME, soundOn, volumeChanges } = await import('../js/format.js');
  assert.ok(RESTORED_VOLUME > 0 && RESTORED_VOLUME <= 100);
  const off = { notify: false, notify_sound: false, notify_volume: 0 };
  assert.deepEqual(volumeChanges(off, 30), { notify: true, notify_sound: true, notify_volume: 30 }, 'moving up makes sound play again');
  assert.equal(soundOn({ ...off, ...volumeChanges(off, 30) }), true);
  assert.deepEqual(volumeChanges(off, 0), { notify_volume: 0 }, 'zero turns nothing else off');
  assert.equal(soundOn({ notify: true, notify_sound: true, ...volumeChanges(off, 0) }), false);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  const footer = html.match(/<footer class="sidebar-footer">([\s\S]*?)<\/footer>/)[1];
  assert.match(footer, /<button id="sound"[^>]*><\/button>\s*<div id="sound-popover" class="sound-popover" role="group" aria-label="Alert volume"[^>]*hidden>\s*<input id="sound-volume" class="volume-slider" type="range" min="0" max="100" step="1"[^>]*>\s*<span class="volume-value">/, 'right after the bell, so tab reaches the slider');
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /h\('input', \{ class: 'volume-slider', type: 'range', min: '0', max: '100', step: '1'/, 'a native slider in Settings too');
  assert.match(settings, /row\(t\('Volume'\), soundOn\(config\) \?/, 'the row says when the sound is off');
  assert.match(settings, /for \(const slider of document\.querySelectorAll\('\.volume-slider'\)\)/, 'one paint keeps every slider in sync');
  assert.match(settings, /slider\.addEventListener\('input', \(\) => moveVolume\(Number\(slider\.value\)\)\);/, 'moving only repaints');
  assert.match(settings, /slider\.addEventListener\('change', \(\) => commitVolume\(Number\(slider\.value\)\)\);/, 'releasing saves');
  assert.doesNotMatch(settings.match(/function moveVolume[\s\S]*?\n\}/)[0], /invoke|save\(/);
  assert.match(settings, /if \(soundOn\(current\.config\) && current\.config\.notify_volume === volume\) previewChime\(\);/, 'a preview on release, unless muted or not saved');
  assert.match(settings, /if \(!current \|\| dragging\) return;/, 'a save never replaces the slider being dragged');
  assert.match(settings, /if \(!hovering && !dragging && !usingKeyboard\(\)\) closePopover\(\);/, 'a drag or the trip from the bell does not close it');
  assert.match(settings, /event\.key !== 'Escape'/);
  assert.match(settings, /Math\.max\(POPOVER_MARGIN, Math\.min\(left, spot\.view\.width - spot\.width - POPOVER_MARGIN\)\)/, 'it stays inside the window');
  assert.match(settings, /hideTip\(\);\n\s+\$\('sound'\)\.setAttribute\('data-tip-off', ''\);/, 'the plain tooltip does not show over it');
  const motion = readFileSync(join(REPO, 'desktop/ui/js/motion.js'), 'utf8');
  assert.match(motion, /if \(!target \|\| target\.hasAttribute\('data-tip-off'\)\) \{/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.sound-popover \{ position: fixed; z-index: 20;[^}]*padding: 8px 10px; border-radius: 10px; background: var\(--color-surface-raised\); border: 1px solid var\(--color-border\); box-shadow: 0 12px 32px rgba\(0, 0, 0, 0\.45\); \}/);
  assert.match(css, /\.menu \{[^}]*box-shadow: 0 12px 32px rgba\(0, 0, 0, 0\.45\); \}/, 'the same shadow as the menus');
  assert.match(css, /\.sound-popover \.volume-slider \{ width: 120px; \}/);
  assert.match(css, /::-webkit-slider-runnable-track \{[^}]*var\(--color-accent\) var\(--volume\)/);
  assert.match(css, /::-webkit-slider-thumb \{ width: 12px; height: 12px;/);
  const i18n = readFileSync(join(REPO, 'desktop/ui/js/i18n.js'), 'utf8');
  for (const text of ['Alert volume', 'How loud the chime plays. The volume of the system stays as it is.', 'The sound is off. Moving this turns it back on.']) assert.ok(i18n.includes(`'${text}':`), text);
});

test('the weekly window says the day and time it resets, in the clock of this computer', async () => {
  const { WEEKLY_USAGE, resetMoment } = await import('../js/format.js');
  const hub = Date.UTC(2026, 11, 2, 12, 0);
  const resetsAt = Date.UTC(2026, 11, 5, 6, 0);
  const week = { label: WEEKLY_USAGE, used: 62, resetsAt };
  const english = resetMoment(week, hub, hub, 'en-US');
  const expected = new Intl.DateTimeFormat('en-US', { weekday: 'short', day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }).format(new Date(resetsAt));
  assert.equal(english, expected);
  assert.match(english, /12\/05/);
  assert.match(resetMoment(week, hub, hub, 'pt-BR'), /05\/12/, 'day before month in Portuguese');
  const behind = 5 * 60_000;
  assert.equal(resetMoment(week, hub, hub + behind, 'en-US'), new Intl.DateTimeFormat('en-US', { weekday: 'short', day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }).format(new Date(resetsAt + behind)), 'a computer whose clock differs from the hub still shows its own time');
  assert.equal(resetMoment({ label: '5h', used: 10, resetsAt }, hub, hub, 'en-US'), '', 'the 5-hour window keeps just the countdown');
  assert.equal(resetMoment({ label: WEEKLY_USAGE, used: 10, resetsAt: null }, hub, hub, 'en-US'), '');

  const { ringTip } = await import('../js/usageview.js');
  const tip = ringTip({ kind: 'claude', windows: [{ label: '5h', used: 57, resetsAt: hub + 3_600_000 }, week], credits: null, problem: null }, hub);
  const lines = tip.split('\n');
  assert.equal(lines[1], '5h 57% · resets in 1h00m');
  assert.ok(lines[2].startsWith('week 62% · resets in 66h00m · '), lines[2]);
  assert.ok(lines[2].endsWith(resetMoment(week, hub, Date.now(), 'en')), 'the countdown, then the day and time');

  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /window\.label === WEEKLY_USAGE && window\.resetsAt \? h\('span', \{ class: 'usage-moment', dataset: \{ moment: String\(window\.resetsAt\) \} \}\) : null/, 'a line under the weekly bar');
  assert.match(sidebar, /node\.textContent = t\('on \{moment\}', \{ moment: resetMoment\(window, now\(\), Date\.now\(\), language\(\)\) \}\);/);
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['on {moment}'], 'em {moment}');
});

test('a collapsed sidebar keeps the plan usage as one ring per window around the icon of each provider', () => {
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  const usage = readFileSync(join(REPO, 'desktop/ui/js/usageview.js'), 'utf8');
  assert.match(usage, /const USAGE_RINGS = 2;/, 'the session and the week, the windows every provider has');
  assert.match(usage, /const radius = RING_OUTER - index \* RING_STEP;/, 'the first window outside, the next one inside it');
  assert.match(usage, /const used = usedPercent\(window\);/, 'a ring fills as the plan is used, so a fresh plan is an empty ring');
  assert.doesNotMatch(usage, /100 - usedPercent\(window\)/, 'never the part that is left, which drew a fresh plan as a full ring');
  assert.match(usage, /const dash = used < 100 \? ` pathLength="100" stroke-dasharray="\$\{used\} 100"` : '';/, 'a used-up ring is drawn whole, without a seam at the top');
  assert.match(usage, /style="stroke:\$\{usageColor\(window\.used\)\}"/, 'in the same green, yellow and red as the bars');
  assert.match(sidebar, /host\.hidden = false;\n\s*renderRings\(entries\);/, 'every provider, the same as the folded plan usage');
  assert.match(sidebar, /host\.hidden = true;\n\s*renderRings\(\[\]\);/, 'no rings when there is no usage');
  assert.match(sidebar, /ring\.setAttribute\('aria-label', ringTip\(entry, now\(\)\)\);/, 'a screen reader still hears the numbers and the resets');
  assert.doesNotMatch(sidebar, /ring\.dataset\.tip/, 'the plain tooltip opened under the ring, over the next one');
  assert.match(usage, /return \[label\(entry\.kind\), \.\.\.lines\]\.join\('\\n'\);/);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<section id="usage" class="usage" hidden><\/section>\s*<section id="usage-rings" class="usage-rings" hidden><\/section>\s*<footer class="sidebar-footer">/, 'right above the icons of the footer');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.usage-rings \{ display: none; \}\n:root\[data-sidebar="collapsed"\] \.usage-rings:not\(\[hidden\]\) \{ display: flex; flex-direction: column;/, 'only while the sidebar is collapsed');
  assert.match(css, /\.usage-ring \.ring \{ position: absolute; inset: 0; transform: rotate\(-90deg\); \}/, 'starting at the top and going clockwise');
});

test('hovering a ring of the collapsed sidebar opens the usage of that provider to the right of the sidebar', async () => {
  const { FLYOUT_GAP, FLYOUT_MARGIN, flyoutPlace } = await import('../js/format.js');
  const viewport = { width: 1200, height: 800 };
  const size = { width: 240, height: 120 };
  assert.deepEqual(flyoutPlace({ right: 56, top: 300 }, size, viewport), { left: 56 + FLYOUT_GAP, top: 300 }, 'right beside the sidebar, level with what is hovered');
  assert.deepEqual(flyoutPlace({ right: 56, top: 760 }, size, viewport), { left: 56 + FLYOUT_GAP, top: 800 - 120 - FLYOUT_MARGIN }, 'a ring near the bottom keeps the whole card inside the window');
  assert.equal(flyoutPlace({ right: 56, top: -40 }, size, viewport).top, FLYOUT_MARGIN);
  assert.equal(flyoutPlace({ right: 290, top: 10 }, size, { width: 400, height: 800 }).left, 400 - 240 - FLYOUT_MARGIN, 'a narrow window never cuts it');
  assert.equal(flyoutPlace({ right: 56, top: 10 }, size, { width: 200, height: 800 }).left, FLYOUT_MARGIN);
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /hoverFlyout\(usageRing\(entry\), \(\) => usageFlyout\(entry\.kind\)\)/);
  assert.match(sidebar, /return entry \? \{ signature: JSON\.stringify\(entry\), build: \(\) => \[usageCard\(entry\)\] \} : null;/, 'the same card the open sidebar shows, with every window and its percentage');
  assert.match(sidebar, /ringEntries = entries;/, 'read again on every paint, so the numbers follow the plan');
  const paint = sidebar.match(/function paintFlyout\(\) \{[\s\S]*?\n\}/)[0];
  assert.match(paint, /const content = anchor\.offsetWidth \? read\(\) : null;\n\s*if \(!content\) \{\n\s*closeFlyout\(\);/, 'it closes when what it describes is gone or the sidebar opens');
  assert.match(paint, /if \(flyoutOpen\.signature !== content\.signature\) \{/, 'nothing is rebuilt under the pointer while the numbers stay the same');
  assert.match(paint, /tickResets\(host\);/, 'the time to the reset keeps counting');
  assert.match(paint, /right: anchor\.closest\('\.sidebar'\)\.getBoundingClientRect\(\)\.right, top: anchor\.getBoundingClientRect\(\)\.top/);
  assert.match(sidebar, /anchor\.addEventListener\('pointerleave', closeFlyoutSoon\);/);
  assert.match(sidebar, /anchor\.addEventListener\('blur', \(\) => \{\n\s*if \(!anchor\.matches\(':hover'\)\) closeFlyoutSoon\(\);/, 'a click that moves the focus away does not close it under the pointer');
  assert.match(sidebar, /host\.addEventListener\('pointerenter', \(\) => clearTimeout\(flyoutTimer\)\);\n\s*host\.addEventListener\('pointerleave', closeFlyoutSoon\);/, 'the pointer can travel from the sidebar into it');
  assert.match(sidebar, /if \(event\.key === 'Escape'\) closeFlyout\(\);/);
  assert.match(sidebar, /function openFlyout\(anchor, read\) \{\n\s*clearTimeout\(flyoutTimer\);\n\s*hideTip\(\);/, 'never under a plain tooltip');
  assert.match(sidebar, /renderUsage\(\);\n\s*paintFlyout\(\);/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /initFlyout\(\);/);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div id="flyout" class="flyout" hidden><\/div>\s*<div id="menu"/, 'under the menus, above the screen');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.flyout \{ position: fixed; z-index: 20;[^}]*max-height: calc\(100vh - 16px\); overflow-y: auto;[^}]*box-shadow: 0 12px 32px rgba\(0, 0, 0, 0\.45\);/, 'the same surface as the menus, scrolling when it is long');
  assert.match(css, /\.flyout\[hidden\] \{ display: none; \}/);
  assert.match(css, /\.flyout \.usage-card \{[^}]*background: none; \}/);
});

test('a collapsed sidebar keeps every session as a chip, and hovering one lists its agents to open', async () => {
  const { sessionMark } = await import('../js/format.js');
  assert.equal(sessionMark('main'), 'MA');
  assert.equal(sessionMark('octo site'), 'OS', 'two words give two initials');
  assert.equal(sessionMark('fix-login_page'), 'FL');
  assert.equal(sessionMark('x'), 'X');
  assert.equal(sessionMark('  api  '), 'AP');
  assert.equal(sessionMark('🚀launch'), '🚀L', 'an emoji is one letter, never half of one');
  assert.equal(sessionMark(''), '');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<\/section>\s*<nav id="session-rail" class="session-rail" aria-label="Sessions" data-i18n-label="Sessions"><\/nav>(?:\s*<section id="views-section"[^>]*>[\s\S]*?<\/section>)?\s*<section class="sessions">[\s\S]*?<\/section>\s*<nav id="device-rail"[^>]*><\/nav>(?:\s*<section id="trash-section"[^>]*>[\s\S]*?<\/section>)?\s*<\/div>\s*<button id="open-connectors"[^>]*><\/button>\s*<button id="open-spend"[^>]*><\/button>\s*<section id="usage" class="usage" hidden><\/section>/, 'the list of sessions scrolls in its own area, and the plan usage stays out of it');
  assert.match(html, /<aside class="sidebar">\s*<div id="sidebar-scroll" class="sidebar-scroll">\s*<div class="brand">/, 'everything above the usage is the scrolling area');
  const sidebarJs = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebarJs, /onToggle: \(\) => \{\n\s+\$\('sidebar-scroll'\)\.scrollTop = 0;\n\s+onToggle\(\);\n\s+\},/, 'collapsing or expanding shows the top of the sidebar, where the orchestrator is');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.sidebar \{[^}]*overflow: hidden; \}/, 'the sidebar itself never scrolls');
  assert.match(css, /\.sidebar-scroll \{ display: flex; flex: 1 1 0; flex-direction: column; gap: 24px; min-height: 0; overflow-y: auto; \}/, 'the sessions scroll with the plan usage and the footer fixed below');
  assert.match(css, /\.session-rail \{ display: none; \}\n:root\[data-sidebar="collapsed"\] \.session-rail \{ display: flex; flex-direction: column;/, 'only while the sidebar is collapsed');
  assert.match(css, /\.rail-chip \{[^}]*width: 32px; height: 32px;/, 'as wide as the icons of the footer');
  assert.match(css, /\.rail-chip\.selected \{ background: var\(--color-surface-raised\); color: var\(--color-text\); \}/);
  assert.match(css, /\.rail-chip\.waiting \{ color: var\(--color-waiting\); \}/, 'a session that needs you shows it without opening');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /host\.replaceChildren\(\.\.\.items, create\);\n\s*renderRail\(overview\.sessions, onSelect, onOpen\);/, 'drawn again only when the sessions change');
  const rail = sidebar.match(/function renderRail\(sessions, onSelect, onOpen\) \{[\s\S]*?\n\}/)[0];
  assert.match(rail, /keep\(railChips, session\.name, '', \(\) => railChip\(session\.name, onSelect, onOpen\)\)/, 'a chip is never replaced under the pointer, only repainted');
  assert.match(rail, /if \(!names\.has\(name\)\) railChips\.delete\(name\);/, 'a deleted session leaves nothing behind');
  assert.match(rail, /inSession\(session\.name\)\.some\(needsYou\) \? 'waiting' : ''/);
  const chip = sidebar.match(/function railChip\(name, onSelect, onOpen\) \{[\s\S]*?\n\}/)[0];
  assert.match(chip, /onclick: \(\) => onSelect\(name\),/, 'a click selects the session');
  assert.match(chip, /closeFlyout\(\);\n\s*sessionMenu\(event, name\);/, 'rename and delete stay on the right click');
  assert.match(chip, /return hoverFlyout\(chip, \(\) => sessionFlyout\(name, onOpen\)\);/);
  const flyout = sidebar.match(/function sessionFlyout\(name, onOpen\) \{[\s\S]*?\n\}/)[0];
  assert.match(flyout, /if \(!session\) return null;/);
  assert.match(flyout, /plural\(session\.agents, t\('agent'\), t\('agents'\)\)/, 'how many agents the session has');
  assert.match(flyout, /summaryLine\(agent, open\), \.\.\.\(agent\.subagents \|\| \[\]\)\.map\(\(sub\) => subagentSummary\(sub, agent, open\)\)/, 'the same lines the open sidebar shows');
  assert.match(flyout, /const open = \(agent\) => \{\n\s*closeFlyout\(\);\n\s*onOpen\(agent\);/, 'a click opens the agent and puts the list away');
  assert.match(flyout, /t\('No agents yet'\)/);
  assert.match(flyout, /signature: JSON\.stringify\(\[name, session\.agents, list\.map\(agentSignature\)\]\)/, 'it follows the agents while it is open');
  assert.match(sidebar, /querySelectorAll\('#sessions \[data-spin\], #flyout \[data-spin\]'\)/, 'a working agent keeps spinning in it');
});

test('with the sidebar collapsed the volume opens beside the bell, above the screen next to it', () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  const place = settings.match(/function placePopover\(\) \{[\s\S]*?\n\}/)[0];
  assert.match(place, /const beside = document\.documentElement\.dataset\.sidebar === 'collapsed';/, 'the icons of a collapsed sidebar sit in a column, so above would cover them');
  assert.match(place, /const left = beside \? box\.right \+ POPOVER_GAP : box\.left \+ box\.width \/ 2 - spot\.width \/ 2;/);
  assert.match(place, /const top = beside \? box\.top \+ box\.height \/ 2 - spot\.height \/ 2 : box\.top - spot\.height - POPOVER_GAP;/);
  assert.match(place, /Math\.min\(top, spot\.view\.height - spot\.height - POPOVER_MARGIN\)/, 'it stays inside the window from top to bottom');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.sidebar-footer \{[^}]*position: sticky; bottom: 0; z-index: 3;/, 'the sticky footer stacks above the main screen, so the popover is never drawn under the task box');
});

test('Settings lists every agent at once, and the plan usage keeps its own folding', () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.doesNotMatch(settings, /FIRST_AGENTS|showAll|agents-more|agents-hidden|Show fewer|Show \{count\} more/);
  assert.match(settings, /\.\.\.current\.agents\.map\(agentRow\),/, 'every row the core sends');
  assert.doesNotMatch(readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8'), /agents-more|agents-hidden/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8'), /open \? t\('Show fewer'\) : t\('Show details'\)/);
  const i18n = readFileSync(join(REPO, 'desktop/ui/js/i18n.js'), 'utf8');
  assert.match(i18n, /'Show fewer':/);
  assert.match(i18n, /'Show details': 'Mostrar detalhes',/);
  assert.doesNotMatch(i18n, /'Show \{count\} more':/);
});

test('an install terminal is told apart by its name, the same way the core names it', async () => {
  const { installKind } = await import('../js/format.js');
  const terminal = (name) => agent({ kind: 'terminal', name });
  assert.equal(installKind(terminal('install-kilo')), 'kilo');
  assert.equal(installKind(terminal('install-kilo-2')), 'kilo', 'a new try after a failed one');
  assert.equal(installKind(terminal('install-agy')), 'antigravity', 'the label of the core');
  assert.equal(installKind(terminal('install-pi')), 'pi');
  assert.equal(installKind(terminal('install-nothing')), null);
  assert.equal(installKind(terminal('install-terminal')), null);
  assert.equal(installKind(terminal('install-kilo-x')), null);
  assert.equal(installKind(terminal('term-1')), null);
  assert.equal(installKind(agent({ kind: 'claude', name: 'install-kilo' })), null, 'an AI agent named like that is not an installer');
  assert.ok(rust('src/install.rs').includes('const NAME_PREFIX: &str = "install-";'));
});

test('installing asks first, sends only the kind and is out of reach of the phone', () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /invoke\('install_agent', \{ kind: agent\.kind, session: state\.session \}\)/, 'the window names a kind, never a command');
  const install = settings.match(/async function install\(agent\) \{[\s\S]*?\n\}/)[0];
  assert.ok(install.indexOf('await confirm(') < install.indexOf("invoke('install_agent'"), 'nothing runs before the answer');
  assert.match(install, /code: agent\.install,/, 'the dialog shows the line the core sent');
  assert.match(install, /title: t\('Install \{name\}\?', \{ name: label\(agent\.kind\) \}\)/);
  assert.match(install, /action: t\('Install'\)/);
  assert.match(settings, /disabled: busy, onclick: \(\) => install\(agent\) \}, busy \? t\('Installing…'\) : t\('Install'\)/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/dialogs.js'), 'utf8'), /code \? h\('pre', \{ class: 'dialog-command selectable' \}, code\) : null/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8'), /\.dialog-command \{[^}]*font-family: var\(--font-mono\);/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /watchInstalls\(message\.agents\);/);
  assert.match(settings, /await load\(\);\n\s+render\(\);\n\s+recheck\(\);/, 'opening Settings checks again');
  assert.match(settings, /if \(ended\.length\) installsEnded\(ended\);/, 'and so does the end of the terminal');

  const link = rust('desktop/src/link.rs');
  assert.match(link, /settings::install_agent,/);
  const files = (dir) => readdirSync(join(REPO, dir), { withFileTypes: true }).flatMap((entry) => (entry.isDirectory() ? files(join(dir, entry.name)) : [join(dir, entry.name)]));
  for (const file of files('src').filter((name) => /\.(rs|js)$/.test(name))) {
    assert.doesNotMatch(rust(file).split('#[cfg(test)]')[0], /install_agent|recheck_agents/, `${file} is reachable from a phone`);
  }
  const core = rust('Cargo.toml');
  assert.doesNotMatch(core, /orkai-desktop|path = "desktop"/, 'the core, and with it the phone bridge, cannot call into the desktop crate');
  assert.match(rust('src/install.rs'), /pub const fn command\(kind: AgentKind, os: Os\) -> Option<&'static str>/, 'a fixed table');
  const i18n = readFileSync(join(REPO, 'desktop/ui/js/i18n.js'), 'utf8');
  for (const text of ['Installing…', 'Install {name}?', 'This downloads and runs software from the vendor.', '{name} is installed.']) assert.ok(i18n.includes(`'${text}':`), text);
});

test('settings show one section at a time, so every entry of the nav always does something', () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /const SECTIONS = \{ Appearance: appearanceSection, Agents: agentsSection, Profiles: profilesSection, Alerts: alertsSection, Transcription: transcribeSection, Routines: routinesMovedSection, Phone: phoneSection, Updates: updatesSection \};/);
  assert.match(settings, /h\('div', \{ class: 'settings-content' \}, SECTIONS\[shownSection\]\(\)\)/, 'only the chosen section is on the page');
  assert.match(settings, /'aria-current': String\(name === shownSection\), onclick: \(\) => showSection\(name\)/);
  assert.doesNotMatch(settings, /scrollIntoView|addEventListener\('scroll'/, 'the nav depends on nothing that a short page cannot do');
  const save = settings.match(/function render\(\) \{[\s\S]*?\n\}/)[0];
  assert.match(save, /host\.scrollTop = scroll;/, 'saving a setting keeps the place on the page');
});

test('the folder picker ranks matches like src/folders.rs and keeps the matched letters', async () => {
  const { fuzzy } = await import('../js/folders.js');
  assert.equal(fuzzy('octo', 'octo').score, 1000, 'an exact name wins');
  assert.ok(fuzzy('oc', 'octo').score > fuzzy('oc', 'my-octo').score, 'a prefix beats a word inside the name');
  assert.ok(fuzzy('oc', 'my-octo').score > fuzzy('oc', 'doctor').score, 'a word start beats the middle of a word');
  assert.deepEqual(fuzzy('mo', 'my-octo').marks, [0, 3], 'letters in order mark where they matched');
  assert.equal(fuzzy('AP', 'api').whole, true, 'case is ignored');
  assert.equal(fuzzy('zz', 'octo'), null);
  assert.equal(fuzzy('ox', 'o-aaaaaaaaaaaaaaaaaax'), null, 'letters spread too far apart are not a match');
});

test('the folder picker splits a path into clickable crumbs and completes typed paths', async () => {
  const { folderCrumbs, splitTyped } = await import('../js/folders.js');
  assert.deepEqual(folderCrumbs('/Users/ana/dev', '/Users/ana'), [{ name: '~', path: '/Users/ana' }, { name: 'dev', path: '/Users/ana/dev' }]);
  assert.deepEqual(folderCrumbs('/opt/x', '/Users/ana').map((crumb) => crumb.path), ['/', '/opt', '/opt/x']);
  assert.deepEqual(folderCrumbs('C:\\Users\\ana', null).map((crumb) => crumb.name), ['C:', 'Users', 'ana'], 'a Windows drive is the first crumb');
  assert.deepEqual(splitTyped('~/Doc'), ['~/', 'Doc']);
  assert.deepEqual(splitTyped('~'), ['~', '']);
  assert.deepEqual(splitTyped('C:\\Users\\a'), ['C:\\Users\\', 'a']);
});

test('a typed path to a folder without subfolders says it is empty instead of quoting an empty name', async () => {
  const { emptyTypedNote } = await import('../js/folders.js');
  assert.deepEqual(emptyTypedNote('', 'C:/work/'), ['No folders inside', 'You can still use this folder.']);
  assert.deepEqual(emptyTypedNote('Doc', '~/Doc'), ['No folder starts with “Doc” here', 'Enter goes to ~/Doc']);
});

test('the folder picker warns that AI agents cannot start outside a repository while worktree is on', async () => {
  const { folderNote } = await import('../js/folders.js');
  const blocked = folderNote(null, false, true);
  assert.equal(blocked.tone, 'blocked');
  assert.equal(blocked.text, 'Not a git repository · turn worktree off to start AI agents here');
  assert.equal(folderNote(null, false, false).tone, 'plain', 'without worktree agents run right in the folder');
  assert.equal(folderNote('/w/octo', false, true).text, 'octo is a git repository · each agent gets its own worktree');
  assert.equal(folderNote('/w/octo', false, false).tone, 'git');
  assert.equal(folderNote(null, true, true).tone, 'missing', 'a folder that does not exist says so first');
  assert.match(readFileSync(new URL('../styles.css', import.meta.url), 'utf8'), /\.folder-status\[data-tone="blocked"\] \{ color: var\(--color-waiting\); \}/);
});

test('the folder picker numbers every listing it asks for and drops a reply to an older one', () => {
  const picker = readFileSync(new URL('../js/folders.js', import.meta.url), 'utf8');
  const asked = [...picker.matchAll(/send\(\{ type: '(folders|folderSearch)'[^}]*\}\)/g)].map(([call]) => call);
  assert.equal(asked.length, 2, 'one place asks for listings and one for searches');
  for (const call of asked) assert.match(call, /seq: pick\.(listed|search\.seq)/);
  assert.match(picker, /pick\.listed = \+\+requests;/, 'listings and searches share one counter, so a reopened picker never takes an old reply');
  assert.match(picker, /seq: \+\+requests \}/);
  assert.match(picker, /pick\.onListing = \(message\) => \{\n\s+if \(message\.seq !== pick\.listed\) return;/);
  assert.match(rust('src/pwa/protocol.rs'), /Folders \{\n\s+path: String,[\s\S]*?#\[serde\(default\)\]\n\s+seq: u64,\n\s+\},/, 'the phone keeps sending listings without a number');
});

test('a new folder is made in the folder on screen, numbered like listings, and then picked', () => {
  const picker = readFileSync(new URL('../js/folders.js', import.meta.url), 'utf8');
  assert.match(picker, /send\(\{ type: 'makeFolder', parent: pick\.listing\.path, name, seq: pick\.making \}\)/, 'it lands in the folder being viewed, not the highlighted row');
  assert.match(picker, /pick\.making = \+\+requests;/, 'the same counter as listings and searches');
  assert.match(picker, /pick\.onMade = \(message\) => \{\n\s+if \(!pick\.making \|\| message\.seq !== pick\.making\) return;/, 'a late reply never touches a newer request');
  assert.match(picker, /activePath: message\.path \}\);\n\s+filter\.focus\(\);\n\s+browse\(pick\.listing\.path\);/, 'the listing comes back with the new folder highlighted');
  assert.match(picker, /t\('Cancel'\)\),\n\s+newFolder,\n\s+use,\n\s+\]\);/, 'New folder sits right left of Use');
  assert.match(picker, /newFolder\.disabled = listing\.missing;/, 'no folder is made inside one that does not exist');
  assert.match(readFileSync(new URL('../js/main.js', import.meta.url), 'utf8'), /case 'folderMade':\n\s+showFolderMade\(message\);/);
  assert.match(rust('src/pwa/protocol.rs'), /MakeFolder \{\n\s+parent: String,\n\s+name: String,\n\s+seq: u64,\n\s+\},/);
});

test('every problem the core can have making a folder has its own words', async () => {
  const { makeProblemText } = await import('../js/folders.js');
  const { PT } = await import('../js/i18n.js');
  const variants = rust('src/folders.rs').match(/pub enum MakeProblem \{([^}]+)\}/)[1].match(/\w+/g).map((name) => name.toLowerCase());
  assert.deepEqual(variants, ['invalid', 'exists', 'denied', 'failed']);
  const texts = variants.map((problem) => makeProblemText(problem, 'app'));
  assert.equal(new Set(texts).size, variants.length, 'each problem reads differently');
  assert.equal(makeProblemText('exists', 'app'), 'app already exists here');
  assert.ok(makeProblemText('invalid', 'a/b').includes('slashes, : *'), 'the forbidden characters are named');
  for (const key of ['New folder', 'Folder name', 'New folder name', '{name} already exists here', 'Pick another name · no slashes, : * ? " < > | or a dot at the end', 'Octo cannot create folders here', 'Could not create the folder']) {
    assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  }
});

test('every kind of place the core sends has its icon in the folder picker', () => {
  const variants = rust('src/folders.rs').match(/pub enum PlaceKind \{([^}]+)\}/)[1].match(/\w+/g).map((name) => name.toLowerCase());
  const picker = readFileSync(new URL('../js/folders.js', import.meta.url), 'utf8');
  const icons = [...picker.match(/const PLACE_ICONS = \{([^}]+)\}/)[1].matchAll(/(\w+):/g)].map(([, kind]) => kind);
  assert.deepEqual(icons.sort(), variants.sort());
});

test('the bar under the window counts every agent, the ones working and the ones waiting', async () => {
  const { statusCounts, usageSummary } = await import('../js/statusbar.js');
  const list = [agent({ state: 'working' }), agent({ state: 'paused' }), agent({ state: 'paused', starting: true }), agent({ state: 'done' }), agent({ state: 'idle' })];
  assert.deepEqual(statusCounts(list), { total: 5, working: 2, needs: 1 }, 'an agent that is still starting works, it does not wait');
  assert.deepEqual(statusCounts([]), { total: 0, working: 0, needs: 0 });
  const usage = [
    { kind: 'claude', windows: [{ label: '5h', used: 61.6 }, { label: 'week', used: 23 }] },
    { kind: 'opencode', windows: [], credits: 18 },
  ];
  assert.deepEqual(usageSummary(usage), [{ kind: 'claude', used: 62 }], 'the first window of each plan, and no plan without one');
  assert.deepEqual(usageSummary(null), []);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<footer id="statusbar" class="statusbar"><\/footer>/);
  assert.ok(html.indexOf('id="statusbar"') > html.indexOf('id="agent-view"'), 'under the whole window, after every view');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.statusbar-brand \{[^}]*background: var\(--color-accent\); color: var\(--color-accent-ink\);/);
  assert.match(css, /\.statusbar \{[^}]*container-type: inline-size;/, 'the bar adapts when the window or zoom shrinks it');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /initStatusBar\(\{ attention: openNextAttention, phone: openPairing, updates: openUpdates \}\);/, 'each part of the bar opens what it counts');
  const bar = readFileSync(join(REPO, 'desktop/ui/js/statusbar.js'), 'utf8');
  assert.match(bar, /state\.version \? version : null,\n  \]\.filter\(Boolean\);/, 'a part with nothing to say is left out, never written as null');
});

test('the terminal of an agent runs edge to edge under a strip with the agent, its model and its branch', async () => {
  const { termInfo } = await import('../js/agent.js');
  const working = termInfo(agent({ state: 'working', model: 'claude-opus-4-5', branch: 'octo/physics-merge' }), NOW);
  assert.deepEqual(working, { tone: 'working', kind: 'claude', model: 'opus', branch: 'octo/physics-merge', alive: '1m00s' });
  assert.equal(termInfo(agent({ state: 'paused' }), NOW).tone, 'paused');
  assert.equal(termInfo(agent({ state: 'idle', starting: true }), NOW).tone, 'working');
  assert.equal(termInfo(agent({ state: 'idle' }), NOW).tone, 'quiet');
  const stopped = termInfo(agent({ state: 'exited', kind: 'terminal' }), NOW);
  assert.deepEqual([stopped.model, stopped.branch, stopped.alive], [null, null, null], 'nothing is invented for a stopped terminal');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const rule = (selector) => css.split(`\n${selector} {`)[1].split('}')[0];
  assert.doesNotMatch(rule('.term-frame'), /border|border-radius/, 'the terminal is no longer a framed card');
  assert.doesNotMatch(rule('.agent-view'), /padding|gap/, 'nothing pushes the terminal away from the edges');
  assert.doesNotMatch(rule('.workspace'), /gap/);
  assert.match(rule('.term-info'), /border-bottom: 1px solid var\(--color-border\)/);
  assert.match(rule('.details'), /border-left: 1px solid var\(--color-border\)/, 'a hairline, not a gap, between the terminal and the panel');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div class="term-column">\s*<div id="term-info" class="term-info"><\/div>\s*<div id="terminal" class="term-frame"><\/div>\s*<\/div>/);
});

test('the O replaces Kai unless Kai is on, and turns only while an agent works', () => {
  const brand = readFileSync(join(REPO, 'desktop/ui/js/brand.js'), 'utf8');
  assert.match(brand, /return document\.documentElement\.dataset\.theme === OLD_THEME \|\| document\.documentElement\.hasAttribute\('data-kai'\);/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /host\.replaceChildren\(usesKai\(\) \? kai\('idle'\) : mark\(\)\);/);
  assert.match(main, /document\.documentElement\.toggleAttribute\('data-working', working\);/);
  assert.match(main, /new MutationObserver\(render\)\.observe\(document\.documentElement, \{ attributes: true, attributeFilter: \['data-theme', 'data-kai'\] \}\);/, 'changing the theme or the Kai flag swaps the mascot at once');
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /usesKai\(\) \? sleeping\(\) : mark\('octo-mark-empty'\)/, 'the empty session shows the same mark');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /:root:not\(\[data-theme="old"\]\):not\(\[data-kai\]\) \.brand-mascot \{ width: 44px; height: 44px; \}/, 'the mark is small, the Kai is as big as in the Old theme');
  assert.match(css, /:root\[data-working\] \.brand-mascot \.octo-mark, :root\[data-working\] \.octo-mark-empty \{ animation: octo-spin [\d.]+s linear infinite; \}/);
  assert.match(css, /@keyframes octo-spin \{ to \{ transform: rotate\(360deg\); \} \}/, 'only a transform, so the compositor turns it');
  assert.match(css, /\.brand-mascot \.octo-mark, \.octo-mark-empty \{ animation: none !important; \}/, 'reduced motion keeps it still');
  const drawn = css.split('\n.octo-mark {')[1].split('}')[0];
  assert.match(drawn, /background: color-mix\(in srgb, var\(--color-accent\) 42%, #000000\);/, 'the crest is the accent, darker');
  assert.match(drawn, / mask: url\("octo-mark\.svg"\) center \/ 100% 100% no-repeat;/, 'the file gives the shape and the accent gives the color');
  assert.match(css.split('\n.octo-mark::before {')[1].split('}')[0], /linear-gradient\(140deg, color-mix\(in srgb, var\(--color-accent\) 30%, #ffffff\) 8%, var\(--color-accent\) 44%, color-mix\(in srgb, var\(--color-accent\) 66%, #000000\) 92%\)/, 'the ring follows the accent the user picked');
  assert.match(brand, /return h\('span', \{ class: `octo-mark\$\{extra \? ` \$\{extra\}` : ''\}`, 'aria-hidden': 'true' \}\);/, 'no image with colors of its own');
  assert.doesNotMatch(css.split('\n.octo-mark {')[1].split('}')[0], /animation|transform/, 'at rest the mark stands in its own orientation');
  assert.doesNotMatch(css.split('\n.octo-mark-empty {')[1].split('}')[0], /animation|transform/);
});

test('the Kai flag shows Kai in the sidebar of any theme, and the Old theme always has it', async (context) => {
  const stored = new Map();
  const attributes = new Set();
  globalThis.window = {
    localStorage: { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value), removeItem: (key) => stored.delete(key) },
    matchMedia: () => ({ matches: false }),
  };
  globalThis.document = {
    documentElement: {
      dataset: {},
      toggleAttribute: (name, on) => (on ? attributes.add(name) : attributes.delete(name)),
      hasAttribute: (name) => attributes.has(name),
      style: { setProperty: () => {}, removeProperty: () => {} },
    },
  };
  context.after(() => {
    delete globalThis.window;
    delete globalThis.document;
  });
  const { applyTheme, kaiChoice } = await import('../js/settings.js');
  const { usesKai } = await import('../js/brand.js');
  applyTheme();
  assert.equal(kaiChoice(), false, 'the flag is off until it is turned on');
  assert.equal(usesKai(), false, 'the Octo mark in the other themes');
  stored.set('octo.kai', 'on');
  applyTheme();
  assert.equal(kaiChoice(), true);
  assert.equal(usesKai(), true, 'with the flag on, Kai is the icon in any theme');
  stored.set('orkai.theme', 'old');
  applyTheme();
  stored.delete('octo.kai');
  applyTheme();
  assert.equal(usesKai(), true, 'the Old theme keeps Kai even with the flag off');
  stored.delete('orkai.theme');
  applyTheme();
  assert.equal(usesKai(), false, 'back to the Octo mark when both are off');
});

test('Kai is painted in the accent through custom properties, and the art as drawn stays the fallback', async (context) => {
  const inline = new Map();
  const fetched = [];
  const realFetch = globalThis.fetch;
  globalThis.document = { documentElement: { dataset: {}, style: { setProperty: (name, value) => inline.set(name, value), removeProperty: (name) => inline.delete(name) } } };
  globalThis.fetch = async (url) => {
    fetched.push(url);
    return { text: async () => readFileSync(join(REPO, 'desktop/ui', url), 'utf8') };
  };
  context.after(() => {
    delete globalThis.document;
    globalThis.fetch = realFetch;
  });
  const { paintKai } = await import('../js/kai.js');
  await paintKai('#35fddc');
  assert.deepEqual(fetched, ['kai/idle.svg', 'kai/working.svg', 'kai/needs.svg', 'kai/done.svg', 'kai/lost.svg', 'kai/sleep.svg'], 'each strip is read once');
  for (const mood of [...MOODS, 'sleep']) {
    const value = inline.get(`--kai-${mood}`);
    assert.match(value, /^url\("data:image\/svg\+xml,/, mood);
    const markup = decodeURIComponent(value.slice('url("data:image/svg+xml,'.length, -2));
    assert.match(markup, /fill="#35fddc"/, `${mood} body in the accent`);
    assert.doesNotMatch(markup, /#e85eb6/i, `${mood} has no pink left`);
  }
  await paintKai('#12b8a0');
  assert.equal(fetched.length, 6, 'the strips are kept, so a new color does not read them again');
  await paintKai('#e85eb6');
  assert.equal(inline.size, 0, 'the pink of Kai is the art as drawn');
  await paintKai(null);
  assert.equal(inline.size, 0, 'the Old theme has no accent to paint');
});

test('the Kai flag is in Appearance, locked on in the Old theme, and its texts are in Portuguese', async () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  const theme = readFileSync(join(REPO, 'desktop/ui/js/theme.js'), 'utf8');
  assert.match(theme, /const KAI_KEY = 'octo\.kai';/);
  assert.match(settings, /accentRow\(\),\n\s+kaiRow\(\),/, 'the flag sits right under the accent color');
  assert.match(settings, /const control = toggle\(locked \|\| kaiChoice\(\), setKai, t\('Kai in the sidebar'\)\);\n\s+control\.disabled = locked;/, 'the Old theme shows it on and cannot change it');
  assert.match(theme, /document\.documentElement\.toggleAttribute\('data-kai', kaiChoice\(\)\);/);
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['Kai in the sidebar'], 'Kai na barra lateral');
  assert.equal(PT['Always on in the Old theme.'], 'Sempre ligado no tema Antigo.');
  assert.equal(PT['The animated Kai replaces the Octo mark in the sidebar, in any theme.'], 'O Kai animado substitui a marca do Octo na barra lateral, em qualquer tema.');
  assert.equal(PT['Buttons, focus, the cursor, every highlight of the app and the Kai.'], 'Botões, foco, cursor, todos os destaques do app e o Kai.');
});

test('Kai takes the accent picked by the user, and keeps the rest of its art', async () => {
  const { kaiTones, recolorStrip } = await import('../js/kai.js');
  for (const mood of [...MOODS, 'sleep']) {
    const art = readFileSync(join(REPO, `desktop/ui/kai/${mood}.svg`), 'utf8');
    const teal = recolorStrip(art, kaiTones('#35fddc'));
    assert.equal(teal.length, art.length, `${mood} keeps its size`);
    assert.equal(teal.match(/<path/g).length, art.match(/<path/g).length, `${mood} keeps its shapes`);
    for (const pink of ['#e85eb6', '#f08acb', '#f9d3e8', '#f4e4f0', '#f2899a', '#c84898', '#8f3170', '#2e0b29', '#20061f']) {
      assert.doesNotMatch(teal, new RegExp(pink, 'i'), `${mood} ${pink}`);
    }
    if (art.includes('#4250A4')) assert.match(teal, /#4250A4/, `${mood} keeps the blue of the cap`);
  }
  assert.match(recolorStrip(readFileSync(join(REPO, 'desktop/ui/kai/idle.svg'), 'utf8'), kaiTones('#35fddc')), /fill="#35fddc"/);
});

test('pairing a phone asks for little room until there is a code to show', () => {
  const pair = readFileSync(join(REPO, 'desktop/ui/js/pair.js'), 'utf8');
  assert.doesNotMatch(pair, /GHOST|pair-placeholder/, 'no fake code while the phone access is off or starting');
  assert.match(pair, /dialog\.classList\.toggle\('compact', !paired\(pairing\)\);/);
  assert.match(pair, /paired\(pairing\) \? h\('button', \{ class: 'button', type: 'button', onclick: renewCode \}, t\('New code'\)\) : null,/, 'a new code only when there is a code');
  assert.match(pair, /const loading = usesKai\(\) \? h\('span', \{ class: 'pair-state-glyph' \}, SPINNER\[state\.frame % SPINNER\.length\]\) : spinner\(\);/, 'the O turns while the tunnel opens');
  assert.match(pair, /\$\('dialog'\)\.classList\.remove\('pairing', 'compact'\);/, 'the next dialog does not inherit the small size');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.dialog\.pairing\.compact \{ width: min\(440px, 92vw\); \}/);
  assert.match(css, /\.octo-spin \{ animation: octo-spin 1\.2s linear infinite; \}/);
});

test('the accent color comes from presets, a hue or a hex, and is locked in the Old theme', () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/theme.js'), 'utf8'), /const ACCENT_KEY = 'octo\.accent';/);
  assert.match(settings, /const locked = shownTheme\(\) === OLD_THEME;/);
  assert.match(settings, /if \(!locked\) host\.append\(accentPanel\(accent, host\)\);/, 'the Old theme shows the row and nothing to change');
  assert.match(settings, /disabled: !accentChoice\(\), onclick: \(\) => setAccent\(ACCENT_DEFAULT\)/, 'one click goes back to the color of Octo');
  assert.match(settings, /storage\.set\(ACCENT_KEY, hex === ACCENT_DEFAULT \? null : hex\);/, 'the default is not stored, so a new default reaches everyone who never chose');
  assert.match(settings, /oninput: \(event\) => previewAccent\(withHue\(shownAccent\(\), Number\(event\.target\.value\)\), host\),/, 'the app repaints while the hue is dragged');
});

const OCTO_PROJECTS = Array.from({ length: 22 }, (unused, index) => `team/project-${String(index + 1).padStart(2, '0')}`);
const OCTO_SIZES = [12, 8, 4, 16, 11, 9, 7, 6, 5, 4, 3, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1];

function fleet() {
  const states = ['working', 'working', 'working', 'done', 'idle', 'paused'];
  const list = [];
  OCTO_PROJECTS.forEach((project, at) => {
    for (let index = 0; index < OCTO_SIZES[at]; index++) {
      const id = list.length + 1;
      list.push(agent({ id, name: `${project.split('/')[1]}-agent-${index + 1}`, project, color: '#5ad2d2', state: states[id % states.length], starting: id % 17 === 0, model: 'claude-opus-4-5', branch: index ? `branch-${index}` : null }));
    }
  });
  return list;
}

function decision(overrides) {
  return { id: 1, agent: 1, name: 'checkout-redesign', kind: 'claude', session: 'default', project: OCTO_PROJECTS[0], since: NOW - 252_000, status: 'needsYou', question: 'Drop the legacy table?', context: ['row one', 'row two'], tool: null, suggestion: null, tag: null, problem: null, ...overrides };
}

function handledEntry(overrides) {
  return { seq: 1, at: NOW - 12_000, agent: 2, name: 'physics-merge', kind: 'claude', project: OCTO_PROJECTS[3], question: 'Run npm test?', summary: 'Allowed npm test', by: 'rule', outcome: 'answered', mode: 'moderate', ...overrides };
}

function octoMessage(overrides) {
  return {
    type: 'orchestrator',
    enabled: true,
    mode: 'moderate',
    projects: [{ path: OCTO_PROJECTS[2], mode: 'observe' }, { path: OCTO_PROJECTS[3], mode: 'bypass' }],
    primary: 'claude',
    secondary: 'codex',
    primaryModel: 'opus',
    secondaryModel: null,
    engines: [{ kind: 'claude', installed: true }, { kind: 'codex', installed: true }],
    decisions: [
      decision({ id: 1, suggestion: { keys: null, text: 'No. Keep the table.', summary: 'Keep the table', reason: 'It cannot be undone.' }, tag: 'irreversible' }),
      decision({ id: 2, agent: 13, name: 'auth-tokens', kind: 'codex', project: OCTO_PROJECTS[1], since: NOW - 120_000, question: 'Rotate the keys now?', suggestion: { keys: ['2'], text: null, summary: 'Ship behind a flag', reason: 'Both are valid.' } }),
      decision({ id: 3, agent: 21, name: 'pricing-page', kind: 'cursor', project: OCTO_PROJECTS[0], since: NOW - 48_000, question: 'Which copy?', problem: 'claude is not signed in' }),
      decision({ id: 4, agent: 30, name: 'search-index', project: OCTO_PROJECTS[9], since: NOW - 6_000, status: 'deciding', question: 'Plan approval' }),
      decision({ id: 5, agent: 31, name: 'ios-build', project: OCTO_PROJECTS[1], since: NOW - 1_000, status: 'deciding', question: 'Permission' }),
    ],
    handled: [
      handledEntry({ seq: 9, at: NOW - 12_000 }),
      handledEntry({ seq: 8, at: NOW - 60_000, name: 'docker-install', project: OCTO_PROJECTS[6], summary: 'Approved the plan', by: 'octo' }),
      handledEntry({ seq: 7, at: NOW - 900_000, name: 'asset-pipeline', project: OCTO_PROJECTS[3], summary: 'Denied rm -rf dist', outcome: 'denied' }),
    ],
    handledToday: 212,
    handledByProject: [{ path: OCTO_PROJECTS[0], count: 31 }, { path: OCTO_PROJECTS[3], count: 47 }],
    chat: [
      { at: NOW - 60_000, role: 'you', text: 'Anything stuck?', actions: [], failed: false },
      { at: NOW - 50_000, role: 'octo', text: 'Nothing is stuck.', actions: ['Sent "run the tests" to physics-merge'], failed: false },
    ],
    thinking: false,
    problem: null,
    ...overrides,
  };
}

test('an orchestrator the hub never described, or described with fields the app does not know, reads as off and empty', async () => {
  const { OFF_VIEW, navCounts, needsCount, octoStatus, orchestratorView } = await import('../js/orchestrator.js');
  const off = { enabled: false, mode: 'moderate', projects: [], primary: null, secondary: null, primaryModel: null, secondaryModel: null, engines: [], decisions: [], handled: [], handledToday: 0, handledByProject: [], chat: [], thinking: false, problem: null };
  assert.deepEqual(OFF_VIEW, off);
  for (const message of [null, undefined, {}, 'orchestrator', 7, { type: 'orchestrator' }]) assert.deepEqual(orchestratorView(message), off);
  const odd = orchestratorView({
    enabled: 'yes',
    mode: 'turbo',
    projects: [{ path: 'a/b', mode: 'bypass' }, { path: 'a/c', mode: 'turbo' }, null, { mode: 'observe' }],
    primary: '',
    engines: [{ kind: 'claude', installed: 1 }, { installed: true }, null],
    decisions: [{ id: 'x' }, null, { id: 4, status: 'later', context: 'not rows', suggestion: { summary: 'no keys and no text' }, tool: { detail: 'no name' } }],
    handled: [{ at: 1 }, { seq: 3, mode: 'turbo' }],
    handledToday: -2,
    handledByProject: 'none',
    chat: [{ role: 'robot', text: 'hi', actions: [1, 'ran it', ''] }, { role: 'you' }],
    thinking: 1,
    problem: 12,
    future: { anything: true },
  });
  assert.equal(odd.enabled, false, 'only a true turns Octo on');
  assert.equal(odd.mode, 'moderate');
  assert.deepEqual(odd.projects, [{ path: 'a/b', mode: 'bypass' }]);
  assert.deepEqual(odd.engines, [{ kind: 'claude', installed: false }]);
  assert.deepEqual(odd.decisions.map((item) => [item.id, item.status, item.context, item.suggestion, item.tool]), [[4, 'deciding', [], null, null]]);
  assert.deepEqual(odd.handled.map((entry) => [entry.seq, entry.mode, entry.summary]), [[3, 'moderate', '']]);
  assert.equal(odd.handledToday, 0);
  assert.deepEqual(odd.handledByProject, []);
  assert.deepEqual(odd.chat, [{ at: 0, role: 'octo', text: 'hi', actions: ['ran it'], failed: false }]);
  assert.equal(odd.thinking, false);
  assert.equal(odd.problem, null);
  assert.equal(Object.hasOwn(odd, 'future'), false);
  assert.equal(needsCount(null), 0, 'no badge before the hub answers');
  assert.equal(octoStatus(null), null);
  const waitingButOff = orchestratorView(octoMessage({ enabled: false }));
  assert.equal(needsCount(waitingButOff), 0, 'nothing nags while Octo is off');
  assert.equal(octoStatus(waitingButOff), null, 'and the bar under the window says nothing about it');
  assert.deepEqual(navCounts(waitingButOff, fleet()), { mode: null, needs: 0, handled: 0, agents: 104, projects: 22 });
  assert.deepEqual(navCounts(OFF_VIEW, []), { mode: null, needs: 0, handled: 0, agents: 0, projects: 0 }, 'before the first state there is no fleet either');
});

test('what Octo says when it cannot go on is translated', async () => {
  const { translateHub } = await import('../js/i18n.js');
  const runner = readFileSync(join(REPO, 'src/orchestrator/runner.rs'), 'utf8');
  for (const name of ['NO_ENGINE', 'DID_NOT_TAKE', 'BUSY', 'NOT_PENDING', 'NO_THREAD', 'STOPPED']) {
    const text = runner.match(new RegExp(`const ${name}: &str = "([^"]+)";`))[1];
    assert.notEqual(translateHub('pt-BR', text), text, text);
    assert.equal(translateHub('en', text), text);
  }
  assert.equal(translateHub('pt-BR', 'Octo already answered 5 questions in a row here; this one is yours'), 'o Octo já respondeu 5 perguntas seguidas aqui; esta é sua');
});

test('the rail lists what Octo settled, not what it left for you or what you answered', async () => {
  const { handledByOcto, orchestratorView } = await import('../js/orchestrator.js');
  const handled = [
    handledEntry({ seq: 4, by: 'you', outcome: 'answered' }),
    handledEntry({ seq: 3, by: 'octo', outcome: 'escalated' }),
    handledEntry({ seq: 2, by: 'rule', outcome: 'answered' }),
    handledEntry({ seq: 1, by: 'octo', outcome: 'denied' }),
  ];
  assert.deepEqual(handledByOcto(orchestratorView(octoMessage({ handled }))).map((entry) => entry.seq), [2, 1]);
  const page = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.match(page, /const recent = handledByOcto\(current\)\.slice\(0, RAIL_HANDLED\);/);
});

test('the rail of Octo sums up in a few words what the agent said and why Octo decided, instead of its raw screen', async () => {
  const { PT } = await import('../js/i18n.js');
  const { activitySignature, decisionSignature, entryTip, orchestratorView, reportOf, whyText } = await import('../js/orchestrator.js');
  const decision = { id: 7, agent: 2, status: 'needsYou', question: 'esperado. Entro em credentials.json', report: 'It needs the login of the account to go on.' };
  const entry = handledEntry({ seq: 9, question: 'Run npm test?', report: 'It wanted to run the suite.', reason: 'the task asks for it' });
  const view = orchestratorView(octoMessage({ decisions: [decision], handled: [entry] }));
  assert.equal(view.decisions[0].report, decision.report, 'the window keeps the report the core sends');
  assert.deepEqual([view.handled[0].report, view.handled[0].reason], [entry.report, entry.reason]);
  const older = orchestratorView(octoMessage({ decisions: [{ ...decision, report: undefined }], handled: [{ ...entry, report: undefined, reason: undefined }] }));
  assert.deepEqual([older.decisions[0].report, older.handled[0].report, older.handled[0].reason], ['', '', ''], 'a core from before reads too');
  assert.equal(reportOf(view.decisions[0]), decision.report, 'the summary instead of the last line on the screen');
  assert.equal(reportOf(older.decisions[0]), decision.question, 'until Octo has judged it');
  assert.equal(whyText(''), '');
  assert.equal(whyText('the task asks for it'), 'Why: the task asks for it');
  assert.equal(entryTip(view.handled[0]), 'Run npm test?\nIt wanted to run the suite.\nWhy: the task asks for it');
  assert.notEqual(activitySignature(view.handled[0]), activitySignature(older.handled[0]), 'a new report repaints the row');
  assert.notEqual(decisionSignature(view.decisions[0]), decisionSignature(older.decisions[0]));
  const page = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.match(page, /h\('span', \{ class: 'octo-need-question' \}, reportOf\(decision\)\),/);
  assert.match(page, /suggestion \? h\('span', \{ class: 'octo-need-would' \}, h\('span', \{ class: 't-working' \}, t\('Octo would answer'\)\), ' ', suggestionText\(suggestion\)\) : null,/, 'what Octo would answer, to approve it or not');
  assert.match(page, /entry\.report \? h\('span', \{ class: 'octo-done-report' \}, entry\.report\) : null,\n\s*entry\.reason \? h\('span', \{ class: 'octo-why' \}, whyText\(entry\.reason\)\) : null,/);
  assert.match(page, /decision\.report \? h\('div', \{ class: 'octo-detail-part' \}, caps\(t\('In short'\)\)/, 'the decision opens with the summary, before the screen');
  assert.match(page, /decision\.report \? h\('div', \{ class: 'octo-asks' \}, caps\(t\('In short'\)\), h\('div', \{ class: 'octo-asks-report' \}, decision\.report\)\) : null,/, 'the card in the chat too');
  assert.match(page, /h\('span', \{ class: 'octo-decision-question', title: decision\.question \}, reportOf\(decision\)\),/, 'and the queue of decisions');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.octo-done-report \{[^}]*-webkit-line-clamp: 3;/, 'a few words, never the whole output');
  assert.match(css, /\.octo-why \{[^}]*-webkit-line-clamp: 2;/);
  assert.equal(PT['Why: {reason}'], 'Por quê: {reason}');
  assert.equal(PT['In short'], 'Em resumo');
  assert.match(rust('src/orchestrator/prompt.rs'), /"deny":true\|false,"report":"\.\.\."\}/, 'the engine reports on a question too, not only when a turn ends');
  assert.match(rust('src/orchestrator/mod.rs'), /pub mode: Mode,\n\s*#\[serde\(default\)\]\n\s*pub report: String,\n\s*#\[serde\(default\)\]\n\s*pub reason: String,/, 'the journal written before still reads');
});

test('the panel beside the chat of Octo folds away from the head and is as wide as the user left it', async () => {
  const { OCTO_RAIL_DEFAULT, OCTO_RAIL_MAX, OCTO_RAIL_MIN, octoRailWidth } = await import('../js/format.js');
  const { PT } = await import('../js/i18n.js');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  const rule = (selector) => css.split(`\n${selector} {`)[1].split('}')[0];
  assert.equal(OCTO_RAIL_DEFAULT, Number(css.match(/--octo-rail: (\d+)px;/)[1]), 'the first paint has the same width');
  assert.equal(octoRailWidth(null), OCTO_RAIL_DEFAULT);
  assert.equal(octoRailWidth('nope'), OCTO_RAIL_DEFAULT);
  assert.equal(octoRailWidth('400'), 400);
  assert.equal(octoRailWidth(0), OCTO_RAIL_MIN);
  assert.equal(octoRailWidth(9999), OCTO_RAIL_MAX);
  assert.match(rule('.octo-rail'), /width: var\(--octo-rail\); max-width: 50%;/, 'the chat keeps its room on a small window');
  assert.match(rule('.octo-rail'), /overflow-x: hidden;/);
  assert.match(css, /:root\[data-octo-rail="collapsed"\] \.octo-rail, :root\[data-octo-rail="collapsed"\] \.octo-rail-resize,/);
  assert.match(css, /:root\[data-octo-rail="closing"\] \.octo-rail \{ width: 0;[^}]*transition: width var\(--motion-slow\)/, 'it slides like the panel of an agent');
  assert.match(css, /:root\[data-octo-rail="opening"\] \.octo-rail \{ animation: details-in var\(--motion-slow\)/);
  const page = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.match(page, /chatComposer\(\)\), handle, h\('aside', \{ class: 'octo-rail' \}\)\);\n\s*initOctoRail\(handle, railToggle\);/, 'the handle sits between the chat and the panel');
  assert.match(page, /class: 'sidebar-resize octo-rail-resize',\n\s*role: 'separator',\n\s*'aria-orientation': 'vertical',\n\s*tabindex: '0',/);
  assert.match(page, /place\(host, \[headline, engine, mode, shownView === 'chat' \? railToggle : null\]\.filter\(Boolean\)\);/, 'the button is in the head of the chat, where the panel is');
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /export function initOctoRail\(handle, button\) \{\n\s*initPanelWidth\(\{[\s\S]*?property: '--octo-rail',[\s\S]*?growKey: 'ArrowLeft',\n\s*\}\);\n\s*initPanelToggle\(\{[\s\S]*?name: 'octoRail',/, 'the same resize and fold as the other panels');
  assert.equal(PT['Collapse the Octo panel'], 'Recolher o painel do Octo');
  assert.equal(PT['Expand the Octo panel'], 'Expandir o painel do Octo');
  assert.equal(PT['Resize the Octo panel'], 'Redimensionar o painel do Octo');
});

test('the Octo tab, the sidebar and the bar under the window count the decisions that need you', async () => {
  const { MODE_WORDS, deciding, navCounts, needsCount, needsYou, octoStatus, orchestratorView } = await import('../js/orchestrator.js');
  const view = orchestratorView(octoMessage());
  assert.deepEqual(needsYou(view).map((item) => item.id), [1, 2, 3], 'oldest first, as the hub sends them');
  assert.deepEqual(deciding(view).map((item) => item.id), [4, 5]);
  assert.equal(needsCount(view), 3, 'a decision Octo is still judging is not yours yet');
  assert.deepEqual(navCounts(view, fleet()), { mode: 'moderate', needs: 3, handled: 212, agents: 104, projects: 22 });
  assert.deepEqual(octoStatus(view), { mode: 'moderate', handled: 212 });
  assert.equal(MODE_WORDS[octoStatus(view).mode], 'moderate');
  const bar = readFileSync(join(REPO, 'desktop/ui/js/statusbar.js'), 'utf8');
  assert.match(bar, /statusbar-octo/, 'orchestrator status is still shown in the bar');
  assert.match(bar, /octo: \{mode\} · \{count\} handled today/);
  assert.match(bar, /JSON\.stringify\(\[counts, usage, phone, octo, state\.version/, 'the bar repaints when the mode or the count changes');
  const tabs = readFileSync(join(REPO, 'desktop/ui/js/tabs.js'), 'utf8');
  assert.match(tabs, /if \(Object\.hasOwn\(actions\.pages, id\)\) return \[id, pageBadge\(id\), /, 'the tab strip repaints when the count changes');
  assert.match(tabs, /info\.badge \? h\('span', \{ class: 'tab-badge' \}, String\(info\.badge\)\) : null,/, 'no badge at zero');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /octo: \{ label: t\('Octo'\), icon: ICON_OCTO, render: renderOcto, badge: \(\) => needsCount\(state\.orchestrator\) \},/);
});

test('the fleet and the projects of Octo come from the agents on the overview, a hundred of them across 22 projects', async () => {
  const { filterProjects, fleetCounts, orchestratorView, projectFilterCounts, projectRows, projectSays } = await import('../js/orchestrator.js');
  const agents = fleet();
  const view = orchestratorView(octoMessage());
  const counts = fleetCounts(agents);
  assert.equal(agents.length, 104);
  assert.equal(counts.total, 104);
  assert.equal(counts.working + counts.needs + counts.done + counts.idle, 104, 'every agent is in exactly one part of the bar');
  for (const key of ['working', 'needs', 'done', 'idle']) assert.equal(counts[key], agents.filter((item) => column(item) === key).length, key);
  assert.deepEqual(fleetCounts([]), { total: 0, working: 0, needs: 0, done: 0, idle: 0 });
  const rows = projectRows(agents, view);
  assert.equal(rows.length, 22);
  assert.deepEqual(rows.slice(0, 2).map((row) => [row.project, row.needs]), [[OCTO_PROJECTS[0], 2], [OCTO_PROJECTS[1], 1]], 'the projects that need you come first');
  const quiet = rows.slice(2);
  assert.ok(quiet.every((row) => row.needs === 0));
  assert.deepEqual(quiet.map((row) => row.counts.total), [...quiet.map((row) => row.counts.total)].sort((a, b) => b - a), 'then the ones with more agents');
  assert.equal(quiet[0].project, OCTO_PROJECTS[3]);
  const byName = new Map(rows.map((row) => [row.project, row]));
  assert.deepEqual(byName.get(OCTO_PROJECTS[0]).says, { kind: 'needs', text: 'Drop the legacy table?' }, 'the question waiting the longest');
  assert.deepEqual(byName.get(OCTO_PROJECTS[1]).says, { kind: 'needs', text: 'Rotate the keys now?' }, 'a question for you wins over one Octo is still judging');
  assert.deepEqual(byName.get(OCTO_PROJECTS[9]).says, { kind: 'deciding', text: '' });
  assert.deepEqual(byName.get(OCTO_PROJECTS[3]).says, { kind: 'handled', text: 'Allowed npm test' }, 'the newest thing Octo did there');
  assert.deepEqual(byName.get(OCTO_PROJECTS[6]).says, { kind: 'handled', text: 'Approved the plan' });
  assert.deepEqual(byName.get(OCTO_PROJECTS[20]).says, { kind: 'none', text: '' });
  assert.deepEqual(projectSays(view, OCTO_PROJECTS[9]), { kind: 'deciding', text: '' });
  assert.deepEqual(projectSays(view, 'never/seen'), { kind: 'none', text: '' });
  assert.deepEqual([byName.get(OCTO_PROJECTS[0]).handled, byName.get(OCTO_PROJECTS[3]).handled, byName.get(OCTO_PROJECTS[5]).handled], [31, 47, 0]);
  assert.deepEqual([byName.get(OCTO_PROJECTS[2]).mode, byName.get(OCTO_PROJECTS[2]).override], ['observe', 'observe']);
  assert.deepEqual([byName.get(OCTO_PROJECTS[0]).mode, byName.get(OCTO_PROJECTS[0]).override], ['moderate', null], 'a project without its own mode follows the default');
  assert.equal(byName.get(OCTO_PROJECTS[0]).counts.total, 12);
  assert.deepEqual(projectFilterCounts(rows), { all: 22, needs: 2, bypass: 1 });
  assert.deepEqual(filterProjects(rows, '', 'all').length, 22);
  assert.deepEqual(filterProjects(rows, '  PROJECT-07 ', 'all').map((row) => row.project), [OCTO_PROJECTS[6]], 'by project, whatever the case');
  assert.deepEqual(filterProjects(rows, 'project-22-agent-1', 'all').map((row) => row.project), [OCTO_PROJECTS[21]], 'or by the name of an agent in it');
  assert.deepEqual(filterProjects(rows, 'nothing like this', 'all'), []);
  assert.deepEqual(filterProjects(rows, '', 'needs').map((row) => row.project), [OCTO_PROJECTS[0], OCTO_PROJECTS[1]]);
  assert.deepEqual(filterProjects(rows, '', 'bypass').map((row) => row.project), [OCTO_PROJECTS[3]]);
  assert.deepEqual(filterProjects(rows, 'project-01', 'bypass'), []);
  const bypassing = projectRows(agents, orchestratorView(octoMessage({ mode: 'bypass', projects: [] })));
  assert.equal(projectFilterCounts(bypassing).bypass, 22, 'a project on the default mode counts as what the default is');
  assert.deepEqual(projectRows([], view), [], 'no overview yet, no rows');
  assert.equal(projectRows(agents, orchestratorView(null)).every((row) => row.says.kind === 'none' && row.needs === 0 && row.mode === 'moderate'), true);
});

test('the projects of Octo can be narrowed to one session, with what needs you in that session only', async () => {
  const { orchestratorView, projectRows, projectSession } = await import('../js/orchestrator.js');
  const agents = fleet().map((item) => ({ ...item, session: item.id === 1 || item.project === OCTO_PROJECTS[1] ? 'work' : 'default' }));
  const view = orchestratorView(octoMessage());
  const all = projectRows(agents, view);
  assert.deepEqual(projectRows(agents, view, null), all, 'no session is every session');
  const work = projectRows(agents, view, 'work');
  assert.deepEqual(work.map((row) => row.project), [OCTO_PROJECTS[1], OCTO_PROJECTS[0]], 'only the projects with an agent in that session, in the same order as before');
  const byName = new Map(work.map((row) => [row.project, row]));
  assert.equal(byName.get(OCTO_PROJECTS[0]).counts.total, 1, 'and only its agents');
  assert.deepEqual(byName.get(OCTO_PROJECTS[0]).names, [agents[0].name]);
  assert.equal(byName.get(OCTO_PROJECTS[0]).needs, 1, 'a question from an agent of another session is not counted');
  assert.equal(byName.get(OCTO_PROJECTS[1]).needs, 1);
  assert.equal(byName.get(OCTO_PROJECTS[0]).handled, all.find((row) => row.project === OCTO_PROJECTS[0]).handled, 'the handled count is the project');
  const rest = projectRows(agents, view, 'default');
  assert.ok(!rest.some((row) => row.project === OCTO_PROJECTS[1]));
  assert.equal(rest.find((row) => row.project === OCTO_PROJECTS[0]).counts.total, 11);
  assert.deepEqual(projectRows(agents, view, 'gone'), []);
  assert.equal(projectSession(['default', 'work'], 'work'), 'work');
  assert.equal(projectSession(['default'], 'work'), null, 'a deleted or renamed session shows every session again');
  assert.equal(projectSession(['default'], null), null);

  const octo = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.match(octo, /const session = projectSession\(sessionNames\(\), table\.session\);\n\s*place\(body\.querySelector\('\.octo-session-filter'\), \[keep\(nodes, 'projects:session', String\(session\), \(\) => sessionFilter\(session\)\)\]\);\n\s*const rows = projectRows\(agents\(\), current, session\);/);
  assert.match(octo, /menuItem\(t\('All sessions'\), chosen === null, pick\(null\)\), \.\.\.sessionNames\(\)\.map\(\(name\) => menuItem\(name, chosen === name, pick\(name\)\)\)/);
  assert.match(octo, /h\('div', \{ class: 'octo-chips' \}\), h\('div', \{ class: 'octo-session-filter' \}\),/, 'right after the filters');
  const { PT } = await import('../js/i18n.js');
  for (const text of ['All sessions', 'Session', 'Show the projects of one session']) assert.ok(Object.hasOwn(PT, text), text);
});

test('the queue of decisions shows what each filter promises and keeps the selection while it is still there', async () => {
  const { RECENT_MS, byWord, decisionMeta, decisionProjects, orchestratorView, outcomeMark, pickDecision, shortAge, shownDecisions, suggestionText } = await import('../js/orchestrator.js');
  const view = orchestratorView(octoMessage());
  const all = shownDecisions(view, 'needs', null, NOW);
  assert.deepEqual([all.needs.map((item) => item.id), all.deciding.map((item) => item.id), all.handled.map((entry) => entry.seq)], [[1, 2, 3], [4, 5], [9, 8]], 'what needs you, what Octo is judging, and what it handled in the last 10 minutes');
  assert.equal(RECENT_MS, 600_000);
  assert.deepEqual(shownDecisions(view, 'needs', null, NOW + RECENT_MS).handled, [], 'older than that is in Activity');
  const judging = shownDecisions(view, 'deciding', null, NOW);
  assert.deepEqual([judging.needs, judging.deciding.map((item) => item.id), judging.handled], [[], [4, 5], []]);
  const done = shownDecisions(view, 'handled', null, NOW);
  assert.deepEqual([done.needs, done.deciding, done.handled.map((entry) => entry.seq)], [[], [], [9, 8, 7]], 'every entry the hub sent, not one more');
  const one = shownDecisions(view, 'needs', OCTO_PROJECTS[1], NOW);
  assert.deepEqual([one.needs.map((item) => item.id), one.deciding.map((item) => item.id), one.handled], [[2], [5], []]);
  assert.deepEqual(shownDecisions(view, 'handled', OCTO_PROJECTS[3], NOW).handled.map((entry) => entry.seq), [9, 7]);
  assert.deepEqual(decisionProjects(view), [OCTO_PROJECTS[0], OCTO_PROJECTS[1], OCTO_PROJECTS[3], OCTO_PROJECTS[6], OCTO_PROJECTS[9]]);
  assert.equal(pickDecision(null, all), 1, 'the oldest question is open when nothing was picked');
  assert.equal(pickDecision(2, all), 2);
  assert.equal(pickDecision(5, all), 5, 'one Octo is still judging can be opened too');
  assert.equal(pickDecision(99, all), 1, 'an answered decision gives way to the next');
  assert.equal(pickDecision(1, one), 2, 'and so does one the project filter hides');
  assert.equal(pickDecision(4, done), null);
  assert.equal(pickDecision(null, shownDecisions(orchestratorView(null), 'needs', null, NOW)), null, 'nothing pending, nothing selected');
  const [first, second, third] = view.decisions;
  assert.deepEqual(decisionMeta(first, agent({ model: 'claude-opus-4-5', branch: 'checkout-v2' })), [OCTO_PROJECTS[0], 'claude opus', 'checkout-v2', 'irreversible']);
  assert.deepEqual(decisionMeta(second, null), [OCTO_PROJECTS[1], 'codex'], 'an agent that is gone still shows its project and kind');
  assert.equal(suggestionText(first.suggestion), 'No. Keep the table.');
  assert.equal(suggestionText(second.suggestion), 'Ship behind a flag', 'keys are shown as what they mean');
  assert.equal(suggestionText(third.suggestion), '');
  assert.deepEqual(view.handled.map((entry) => [outcomeMark(entry).text, byWord(entry)]), [['✓', 'rule'], ['✓', 'judgment'], ['✕', 'rule']]);
  assert.deepEqual([outcomeMark({ outcome: 'escalated' }).tone, outcomeMark({ outcome: 'failed' }).tone, outcomeMark({ outcome: 'new' }).text], ['t-yellow', 't-red', '·']);
  assert.equal(byWord({ by: 'you' }), 'you');
  assert.deepEqual([shortAge(48_000), shortAge(252_000), shortAge(7_500_000), shortAge(200 * 3_600_000), shortAge(-5)], ['48s', '4m', '2h', '8d', '0s'], 'the leading unit of the same duration the cards tick');
});

test('every control of Octo sends the message of the contract, and nothing more', async () => {
  const orchestrator = await import('../js/orchestrator.js');
  const { activityRequest, answerMessage, chatMessage, clearChatMessage, enabledMessage, engineMessage, instructionsRequest, modeMessage, modelMessage, needsBypassConfirm, orchestratorView, projectModeMessage, saveInstructionsMessage, suggestionAnswer, turnOnMessage, viewRequest } = orchestrator;
  const view = orchestratorView(octoMessage());
  const [withText, withKeys, without] = view.decisions;
  assert.deepEqual(viewRequest(), { type: 'orchestrator' });
  assert.deepEqual(modeMessage('observe'), { type: 'orchestratorSet', mode: 'observe' });
  assert.deepEqual(projectModeMessage('acme/web', 'bypass'), { type: 'orchestratorSet', project: { path: 'acme/web', mode: 'bypass' } });
  assert.deepEqual(projectModeMessage('acme/web', null), { type: 'orchestratorSet', project: { path: 'acme/web', mode: null } }, 'back to the default clears the override');
  assert.deepEqual(projectModeMessage('acme/web', 'turbo'), { type: 'orchestratorSet', project: { path: 'acme/web', mode: null } });
  assert.deepEqual(enabledMessage(false), { type: 'orchestratorSet', enabled: false });
  assert.deepEqual(turnOnMessage('codex', 'observe'), { type: 'orchestratorSet', enabled: true, primary: 'codex', mode: 'observe' });
  assert.deepEqual(engineMessage('primary', 'codex'), { type: 'orchestratorSet', primary: 'codex' });
  assert.deepEqual(engineMessage('secondary', null), { type: 'orchestratorSet', secondary: null }, 'None clears the secondary');
  assert.deepEqual(modelMessage('primary', ' opus '), { type: 'orchestratorSet', primaryModel: 'opus' });
  assert.deepEqual(modelMessage('secondary', '  '), { type: 'orchestratorSet', secondaryModel: null }, 'an emptied field goes back to the default model');
  assert.deepEqual(answerMessage(7, 'suggestion'), { type: 'orchestratorAnswer', decision: 7, how: 'suggestion' });
  assert.deepEqual(answerMessage(7, 'text', { text: 'keep it' }), { type: 'orchestratorAnswer', decision: 7, how: 'text', text: 'keep it' });
  assert.deepEqual(answerMessage(7, 'keys', { keys: ['2', 'Enter'] }), { type: 'orchestratorAnswer', decision: 7, how: 'keys', keys: ['2', 'Enter'] });
  assert.deepEqual(answerMessage(7, 'allow'), { type: 'orchestratorAnswer', decision: 7, how: 'allow' });
  assert.deepEqual(answerMessage(7, 'dismiss'), { type: 'orchestratorAnswer', decision: 7, how: 'dismiss' });
  assert.deepEqual(answerMessage(7, 'allow', { remember: '  never drop tables without asking ' }), { type: 'orchestratorAnswer', decision: 7, how: 'allow', remember: 'never drop tables without asking' });
  assert.deepEqual(answerMessage(7, 'allow', { remember: '   ' }), { type: 'orchestratorAnswer', decision: 7, how: 'allow' }, 'a ticked box with no rule remembers nothing');
  assert.deepEqual(answerMessage(7, 'dismiss', { remember: 'a rule' }), { type: 'orchestratorAnswer', decision: 7, how: 'dismiss' }, 'a dismissed question teaches nothing');
  assert.deepEqual(suggestionAnswer(withText, null, ''), { type: 'orchestratorAnswer', decision: 1, how: 'suggestion' });
  assert.deepEqual(suggestionAnswer(withText, ' No. Keep the table. ', ''), { type: 'orchestratorAnswer', decision: 1, how: 'suggestion' }, 'opened for editing and left as it was');
  assert.deepEqual(suggestionAnswer(withText, 'No, and open a follow-up task.', 'ask before dropping'), { type: 'orchestratorAnswer', decision: 1, how: 'text', text: 'No, and open a follow-up task.', remember: 'ask before dropping' });
  assert.deepEqual(suggestionAnswer(withText, '   ', ''), { type: 'orchestratorAnswer', decision: 1, how: 'suggestion' }, 'an emptied edit falls back to what Octo said');
  assert.deepEqual(suggestionAnswer(withKeys, null, ''), { type: 'orchestratorAnswer', decision: 2, how: 'suggestion' }, 'the hub presses the keys it suggested');
  assert.deepEqual(suggestionAnswer(withKeys, 'behind a flag', ''), { type: 'orchestratorAnswer', decision: 2, how: 'text', text: 'behind a flag' });
  assert.deepEqual(suggestionAnswer(without, 'use the short copy', ''), { type: 'orchestratorAnswer', decision: 3, how: 'text', text: 'use the short copy' });
  assert.equal(suggestionAnswer(without, '', ''), null, 'with no suggestion and nothing typed there is nothing to send');
  assert.deepEqual(chatMessage(view, '  what is stuck?  '), { type: 'orchestratorChat', text: 'what is stuck?' });
  assert.equal(chatMessage(view, '   '), null);
  assert.equal(chatMessage(orchestratorView(octoMessage({ thinking: true })), 'again'), null, 'one turn at a time: nothing is sent while Octo thinks');
  assert.equal(chatMessage(orchestratorView(octoMessage({ enabled: false })), 'hello'), null);
  assert.deepEqual(clearChatMessage(), { type: 'orchestratorClearChat' });
  assert.deepEqual(instructionsRequest(null), { type: 'orchestratorInstructions', project: null });
  assert.deepEqual(instructionsRequest('acme/web'), { type: 'orchestratorInstructions', project: 'acme/web' });
  assert.deepEqual(saveInstructionsMessage(null, '# rules'), { type: 'orchestratorSaveInstructions', project: null, text: '# rules' });
  assert.deepEqual(saveInstructionsMessage('acme/web', ''), { type: 'orchestratorSaveInstructions', project: 'acme/web', text: '' });
  assert.deepEqual(activityRequest(null), { type: 'orchestratorActivity', before: null });
  assert.deepEqual(activityRequest(undefined), { type: 'orchestratorActivity', before: null });
  assert.deepEqual(activityRequest(251), { type: 'orchestratorActivity', before: 251 });
  assert.deepEqual([needsBypassConfirm('bypass', 'moderate'), needsBypassConfirm('bypass', 'observe'), needsBypassConfirm('bypass', 'bypass'), needsBypassConfirm('moderate', 'bypass'), needsBypassConfirm('observe', 'moderate')], [true, true, false, false, false], 'only going into Bypass asks first');
  const builders = Object.values(orchestrator).filter((value) => typeof value === 'function' && /Message$|Request$/.test(value.name));
  const sent = new Set(builders.map((build) => build(build === chatMessage ? view : 'primary', 'x').type));
  assert.deepEqual([...sent].sort(), ['orchestrator', 'orchestratorActivity', 'orchestratorAnswer', 'orchestratorChat', 'orchestratorClearChat', 'orchestratorInstructions', 'orchestratorSaveInstructions', 'orchestratorSet']);
  const protocol = rust('src/pwa/protocol.rs');
  for (const type of sent) assert.match(protocol, new RegExp(`\\b${type[0].toUpperCase()}${type.slice(1)}\\b`), `the hub knows ${type}`);
});

test('the engine of Octo is one the user has installed, and the secondary is never the primary again', async () => {
  const { ENGINE_KINDS, engineInstalled, engineKinds, installedEngines, introEngines, orchestratorView, secondaryChoices, startChoice } = await import('../js/orchestrator.js');
  const both = orchestratorView(octoMessage());
  const codexOnly = orchestratorView(octoMessage({ primary: null, engines: [{ kind: 'claude', installed: false }, { kind: 'codex', installed: true }] }));
  const none = orchestratorView(octoMessage({ engines: [{ kind: 'claude', installed: false }, { kind: 'codex', installed: false }] }));
  assert.deepEqual(installedEngines(both), ['claude', 'codex']);
  assert.deepEqual([engineInstalled(codexOnly, 'claude'), engineInstalled(codexOnly, 'codex'), engineInstalled(codexOnly, 'kilo')], [false, true, false]);
  assert.equal(startChoice(both, null), 'claude', 'the engine already set');
  assert.equal(startChoice(both, 'codex'), 'codex', 'or the one just picked');
  assert.equal(startChoice(codexOnly, 'claude'), 'codex', 'never one that is not installed');
  assert.equal(startChoice(none, 'claude'), null, 'with none installed Octo cannot be turned on');
  assert.deepEqual(engineKinds(none), ['claude', 'codex']);
  assert.deepEqual(engineKinds(orchestratorView(null)), ENGINE_KINDS, 'the intro names the engines before the hub lists them');
  assert.deepEqual(secondaryChoices(both), ['codex']);
  assert.deepEqual(secondaryChoices(codexOnly), ['codex']);
  assert.deepEqual(ENGINE_KINDS, ['claude', 'codex', 'kilo', 'opencode', 'antigravity', 'grok', 'qwen', 'kimi', 'pi', 'cursor', 'kiro'], 'every code agent can think for Octo, never a terminal');
  const every = orchestratorView(octoMessage({ primary: 'pi', secondary: 'antigravity', engines: ENGINE_KINDS.map((kind) => ({ kind, installed: ['antigravity', 'pi', 'cursor'].includes(kind) })) }));
  assert.deepEqual(installedEngines(every), ['antigravity', 'pi', 'cursor']);
  assert.equal(startChoice(every, 'cursor'), 'cursor', 'any installed code agent can be picked');
  assert.deepEqual(secondaryChoices(every), ['antigravity', 'cursor']);
  assert.deepEqual(introEngines(every), ['antigravity', 'pi', 'cursor'], 'the intro offers the engines that are installed');
  assert.deepEqual(introEngines(none), ['claude', 'codex'], 'and names them all when none is');
});

test('the engine chip of Octo shows the real icon of each engine instead of its name', async () => {
  const octo = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  const chip = octo.match(/function engineChip\(current\) \{[\s\S]*?\n\}/)[0];
  const icon = octo.match(/function engineIcon\(kind\) \{[\s\S]*?\n\}/)[0];
  assert.match(icon, /const icon = providerIcon\(kind\);/, 'the same logos as the plan usage');
  assert.match(icon, /icon \? svg\(icon\) : kindMark\(kind\)/, 'an agent without a logo shows its letter');
  assert.match(chip, /current\.primary \? engineIcon\(current\.primary\) : h\('span', \{ class: 'octo-engine-kind t-red' \}, t\('none'\)\)/);
  assert.match(chip, /current\.secondary \? h\('span', \{ class: 'octo-engine-word' \}, t\('then'\)\) : null,\n\s*current\.secondary \? engineIcon\(current\.secondary\) : null,/, 'engine (claude) then (codex)');
  assert.doesNotMatch(chip, /label\(current\.primary\)\) :|t\('then \{engine\}'[^)]*\)\)\) : null/, 'no names on the chip itself');
  assert.match(chip, /'aria-label': `\$\{t\('engine'\)\} \$\{name\} · \$\{t\('Orchestrator settings'\)\}`/, 'the names stay for screen readers');
  assert.match(chip, /onclick: \(\) => openOcto\('settings'\)/, 'it still opens the engine settings');
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT.then, 'depois');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.octo-engine-icon svg \{ display: block; width: 16px; height: 16px; \}/);
});

test('the model of an engine is picked from the models that agent offers, never typed', async () => {
  const { engineModelChoices, engineModelName, modelMessage } = await import('../js/orchestrator.js');
  const offered = [
    { id: 'claude-opus-5-5', name: 'Opus 5.5', description: 'Most capable' },
    { id: 'claude-haiku-5-5', name: '', description: '' },
  ];
  const choices = engineModelChoices(offered, 'claude-opus-5-5');
  assert.deepEqual(choices.map((choice) => [choice.id, choice.name]), [[null, 'Default model'], ['claude-opus-5-5', 'Opus 5.5'], ['claude-haiku-5-5', 'claude-haiku-5-5']], 'the default comes first and a model without a name shows its id');
  assert.equal(choices[1].description, 'Most capable');
  assert.equal(engineModelName(offered, 'claude-opus-5-5'), 'Opus 5.5');
  assert.equal(engineModelName(offered, null), 'Default model');
  const typedBefore = engineModelChoices(offered, 'my-router-model');
  assert.deepEqual(typedBefore.at(-1), { id: 'my-router-model', name: 'my-router-model', description: '' }, 'a model typed in an earlier version is still shown and can be kept');
  assert.equal(engineModelName(offered, 'my-router-model'), 'my-router-model');
  assert.deepEqual(engineModelChoices(undefined, null).map((choice) => choice.id), [null], 'before the list arrives only the default is offered');
  assert.deepEqual(modelMessage('primary', choices[1].id), { type: 'orchestratorSet', primaryModel: 'claude-opus-5-5' });
  assert.deepEqual(modelMessage('primary', choices[0].id), { type: 'orchestratorSet', primaryModel: null });
  const octo = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  const card = octo.split('function modelMenu(slot, current)')[1].split('function sectionHead(')[0];
  assert.match(card, /engineModelChoices\(modelsOf\(current\[slot\]\), chosen\)/, 'the menu lists what the engine offers');
  assert.match(card, /askModelsOf\(kind\);/, 'the list is asked for when the card is drawn');
  assert.match(card, /'aria-haspopup': 'menu'/);
  assert.doesNotMatch(card, /field\(|<input|h\('input'/, 'no free text field is left');
  assert.match(octo, /modelsOf\(current\.primary\), modelsOf\(current\.secondary\)\]\), \(\) => enginesSection\(current\)/, 'the card is redrawn when the models arrive');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'models':[\s\S]{0,160}if \(state\.active === OCTO_TAB\) renderOcto\(\);/);
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /export function askModelsOf\(kind\) \{\n\s*const known = state\.models\[kind\];\n\s*if \(!kind \|\| kind === 'terminal' \|\| \(known && Date\.now\(\) - known\.at < MODELS_TTL_MS\)\) return;/, 'one request per kind per minute');
});

test('a turn that ended waiting is a decision like a pause, told apart, and a finished one is logged', async () => {
  const { decisionMeta, decisionSignature, handledByOcto, orchestratorView, outcomeMark } = await import('../js/orchestrator.js');
  const message = octoMessage();
  message.decisions[0].ended = true;
  message.handled[0].outcome = 'finished';
  const view = orchestratorView(message);
  const [ended, paused] = view.decisions;
  assert.deepEqual([ended.ended, paused.ended], [true, false], 'a hub that never says it sends a pause');
  assert.ok(decisionMeta(ended, null).includes('ended its turn'));
  assert.ok(!decisionMeta(paused, null).includes('ended its turn'));
  assert.notEqual(decisionSignature(ended), decisionSignature({ ...ended, ended: false }), 'the card is redrawn when it changes');
  assert.deepEqual(outcomeMark({ outcome: 'finished' }), { text: '■', tone: 't-muted' });
  assert.ok(handledByOcto(view).some((entry) => entry.outcome === 'finished'), 'what Octo saw finish is part of what it handled');
});

test('the activity pages and the instruction files of Octo are merged, bounded and only saved when changed', async () => {
  const { INSTRUCTIONS_MAX_BYTES, activityPage, canSaveInstructions, instructionTabs, instructionsFile, instructionsTooLong, mergeActivity, orchestratorView } = await import('../js/orchestrator.js');
  const view = orchestratorView(octoMessage());
  const page = activityPage({ type: 'orchestratorActivity', items: [handledEntry({ seq: 8 }), handledEntry({ seq: 6 }), { at: 3 }, null], next: 5 });
  assert.deepEqual([page.items.map((entry) => entry.seq), page.next], [[8, 6], 5]);
  assert.deepEqual(activityPage({ items: 'none', next: 'soon' }), { items: [], next: null });
  assert.deepEqual(activityPage(null), { items: [], next: null });
  assert.deepEqual(mergeActivity(view.handled, page.items).map((entry) => entry.seq), [9, 8, 7, 6], 'newest first, each entry once');
  assert.equal(mergeActivity(view.handled, page.items)[1].summary, 'Approved the plan', 'the live entry wins over the page');
  assert.deepEqual(mergeActivity([], []), []);
  const tabs = instructionTabs(fleet(), orchestratorView(octoMessage({ projects: [{ path: 'gone/project', mode: 'observe' }, { path: OCTO_PROJECTS[0], mode: 'bypass' }] })));
  assert.equal(tabs[0], null, 'OCTO.md comes first');
  assert.equal(tabs.length, 24, 'then every project with agents and every project with its own mode, once');
  assert.ok(tabs.includes('gone/project'));
  assert.deepEqual(instructionTabs([], orchestratorView(null)), [null]);
  assert.deepEqual(instructionsFile({ type: 'orchestratorInstructions', project: null, text: '# rules', path: '/home/OCTO.md' }), { project: null, text: '# rules', path: '/home/OCTO.md' });
  assert.deepEqual(instructionsFile({ project: 'acme/web' }), { project: 'acme/web', text: '', path: '' });
  assert.equal(INSTRUCTIONS_MAX_BYTES, 64 * 1024);
  assert.equal(canSaveInstructions(null, 'typed before the file arrived'), false);
  assert.equal(canSaveInstructions('# rules', '# rules'), false, 'nothing changed, nothing to save');
  assert.equal(canSaveInstructions('# rules', '# rules\n- one more'), true);
  assert.equal(canSaveInstructions('# rules', ''), true, 'an emptied file is a change');
  assert.equal(instructionsTooLong('a'.repeat(INSTRUCTIONS_MAX_BYTES)), false);
  assert.equal(instructionsTooLong('a'.repeat(INSTRUCTIONS_MAX_BYTES + 1)), true);
  assert.equal(instructionsTooLong('ã'.repeat(INSTRUCTIONS_MAX_BYTES / 2 + 1)), true, 'counted in bytes, like the hub counts');
  assert.equal(canSaveInstructions('', 'a'.repeat(INSTRUCTIONS_MAX_BYTES + 1)), false);
});

test('Octo repaints only what changed and never under a field someone is typing in', async () => {
  const { chatKeys, chatSignature, decisionSignature, detailSignature, activitySignature, octoView, orchestratorView } = await import('../js/orchestrator.js');
  const view = orchestratorView(octoMessage());
  const again = orchestratorView(octoMessage());
  assert.deepEqual(view.decisions.map(decisionSignature), again.decisions.map(decisionSignature), 'the same data keeps every card');
  assert.deepEqual(view.handled.map(activitySignature), again.handled.map(activitySignature));
  assert.deepEqual(view.chat.map(chatSignature), again.chat.map(chatSignature));
  const scrolled = orchestratorView(octoMessage({ decisions: [decision({ id: 1, context: ['another screen'] })] })).decisions[0];
  const plain = orchestratorView(octoMessage({ decisions: [decision({ id: 1 })] })).decisions[0];
  assert.equal(decisionSignature(scrolled), decisionSignature(plain), 'a row does not show the screen, so the screen does not rebuild it');
  assert.notEqual(detailSignature(scrolled, null), detailSignature(plain, null), 'the open decision does');
  assert.notEqual(decisionSignature(plain), decisionSignature({ ...plain, status: 'deciding' }));
  assert.notEqual(detailSignature(plain, null), detailSignature(plain, agent({ branch: 'checkout-v2' })));
  assert.deepEqual(chatKeys([{ role: 'you', at: 5 }, { role: 'octo', at: 5 }, { role: 'octo', at: 5 }, { role: 'you', at: 6 }]), ['you:5', 'octo:5', 'octo:5#1', 'you:6'], 'two entries of the same instant never share a node');
  assert.deepEqual(['chat', 'decisions', 'activity', 'projects', 'settings', 'board', null, undefined].map(octoView), ['chat', 'decisions', 'activity', 'projects', 'settings', 'chat', 'chat', 'chat'], 'the last view opens again, and anything else opens the chat');
  const pure = readFileSync(join(REPO, 'desktop/ui/js/orchestrator.js'), 'utf8');
  assert.doesNotMatch(pure, /document\.|window\.|\$\(|from '\.\/(dom|state|transport)\.js'/, 'the data of Octo is shaped without a page');
  const octo = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.doesNotMatch(octo, /setInterval|setTimeout|requestAnimationFrame/, 'no timer of its own: the hub broadcasts and the app already ticks');
  assert.match(octo, /const typing = \(node\) => node\.contains\(document\.activeElement\) && document\.activeElement\.matches\('textarea, input\[type="text"\]'\);/);
  assert.match(octo, /if \(hit && typing\(hit\.node\)\) return hit\.node;\n\s*return keep\(nodes, key, signature, build\);/, 'a block with the caret in it is never swapped');
  assert.match(octo, /const node = hit && typing\(hit\.node\) \? hit\.node : keep\(details, decision\.id, detailSignature/, 'nor the decision being answered');
  assert.match(octo, /if \(host\.dataset\.signature === String\(version\)\) return;/, 'the thread is left alone until the hub sends another view');
  assert.match(octo, /if \(files\.drafts\.has\(file\.project\)\) paintInstructionsFoot\(panel\.node\);\n\s*else showInstructionsTab\(panel\.node\);/, 'a file that arrives never overwrites what is being written');
  assert.match(octo, /storage\.set\(VIEW_KEY, shownView\);/);
  assert.match(octo, /let shownView = octoView\(storage\.get\(VIEW_KEY\)\);/);
  assert.match(octo, /if \(shownView === 'activity'\) \{\n\s*log\.older = \[\];\n\s*log\.next = null;\n\s*log\.loading = true;\n\s*send\(activityRequest\(null\)\);/, 'the activity log is asked for when its view opens, and starts over each time');
  assert.equal(octo.match(/send\(activityRequest\(/g).length, 2, 'the first page and Load older, nothing polls');
  assert.match(octo, /const list = body\.querySelector\('\.octo-log'\);\n\s*const scrolled = list\.scrollTop;\n\s*place\(list, \[empty, \.\.\.rows, more\]\.filter\(Boolean\)\);\n\s*list\.scrollTop = scrolled;/, 'Load older keeps the log where it was instead of jumping back to the top');
  assert.equal(octo.match(/send\(instructionsRequest\(/g).length, 1, 'a file is read once per tab each time the settings open');
  assert.match(octo, /if \(!message\) return;\n\s*send\(message\);\n\s*input\.value = '';/, 'the text stays in the box when nothing was sent');
  assert.match(octo, /if \(event\.key !== 'Enter' \|\| event\.shiftKey\) return;/);
  assert.match(octo, /input\.setRangeText\('\\n', input\.selectionStart, input\.selectionEnd, 'end'\);/, 'alt enter is a new line');
  assert.match(octo, /form\.querySelector\('button\[type="submit"\]'\)\.disabled = current\.thinking;/, 'the box itself stays open, so the next message can be written while Octo thinks');
});

test('Bypass is confirmed in plain words before the default mode or a project goes into it', () => {
  const octo = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.match(octo, /text: t\('Octo will answer every question and allow everything on its own, with no block list and no limits\. Nothing waits for you\.'\),\n\s*action: t\('Use Bypass'\),\n\s*danger: true,/);
  assert.match(octo, /if \(needsBypassConfirm\(mode, view\(\)\.mode\) && !\(await confirmBypass\(null\)\)\) \{\n\s*redraw\('mode', 'modes'\);\n\s*return;\n\s*\}\n\s*send\(modeMessage\(mode\)\);/, 'a refusal puts the switch back and sends nothing');
  assert.match(octo, /if \(needsBypassConfirm\(mode \|\| view\(\)\.mode, row\.mode\) && !\(await confirmBypass\(row\.project\)\)\) return;\n\s*send\(projectModeMessage\(row\.project, mode\)\);/, 'also when the default it goes back to is Bypass');
  assert.match(octo, /if \(mode === 'bypass' && !\(await confirmBypass\(null\)\)\) return;\n\s*send\(turnOnMessage\(primary, mode\)\);/, 'and when Octo is turned on straight into it');
});

test('Octo is a pinned tab with its own block in the sidebar, a view of its own and no cost while it is off', async () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<section class="orchestrator">\s*<button id="open-octo" class="orchestrator-head" type="button"[^>]*>\s*<span class="caps" data-i18n="Orchestrator">Orchestrator<\/span>\s*<span id="octo-mode" class="orchestrator-mode"><\/span>\s*<\/button>\s*<nav id="octo-nav" class="orchestrator-nav"[^>]*><\/nav>\s*<\/section>\s*(?:<section id="bots-section"[^>]*>[\s\S]*?<\/section>\s*)?<section class="sessions">/, 'above the sessions');
  assert.match(html, /<section id="octo-view" class="octo" hidden><\/section>/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /const VIEWS = \['overview', 'agent-view', 'help-view', 'settings-view', 'octo-view', 'spend-view', 'connectors-view', 'bots-view'\];/);
  assert.match(main, /state\.version = message\.version;\n\s*send\(viewRequest\(\)\);\n\s*refreshSpendLine\(\);\n\s*askConnectors\(\);\n\s*refreshBots\(true\);\n\s*break;/, 'asked once each time the app connects');
  assert.equal(main.match(/viewRequest\(\)/g).length, 1, 'and never polled');
  assert.match(main, /case 'orchestrator':\n\s*state\.orchestrator = orchestratorView\(message\);\n\s*renderTabs\(\);\n\s*renderOctoNav\(\);\n\s*renderStatusBar\(\);\n\s*if \(state\.active === OCTO_TAB\) renderOcto\(\);\n\s*break;/, 'the page is only painted while it is the one on screen');
  assert.match(main, /case 'orchestratorInstructions':\n\s*showInstructions\(message\);/);
  assert.match(main, /case 'orchestratorActivity':\n\s*showActivity\(message\);/);
  assert.match(main, /\} else if \(state\.active === OCTO_TAB\) \{\n\s*renderOcto\(\);\n\s*\}/, 'a new overview repaints the fleet and the projects');
  assert.match(main, /if \(state\.active === OCTO_TAB\) tickOcto\(\);/, 'the waiting times tick on the clock the app already has');
  assert.match(main, /#statusbar \[data-spin\], #octo-view \[data-spin\]'\)/);
  assert.match(main, /initOcto\(\{ openAgent, openPage \}\);/, 'Open agent goes through the same door as every card');
  const { OCTO_TAB, OVERVIEW_TAB } = await import('../js/format.js');
  assert.equal(OCTO_TAB, 'octo');
  const stored = new Map();
  globalThis.window = { localStorage: { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value), removeItem: (key) => stored.delete(key) } };
  try {
    const fresh = await import('../js/state.js?octo=fresh');
    assert.deepEqual(fresh.state.tabs, [OCTO_TAB, OVERVIEW_TAB]);
    assert.deepEqual([...fresh.state.pinned].sort(), [OCTO_TAB, OVERVIEW_TAB]);
    assert.equal(fresh.state.orchestrator, null);
    assert.equal(stored.get('octo.octoTab'), 'on');
    stored.set('orkai.tabs', JSON.stringify([OVERVIEW_TAB, 4]));
    stored.set('octo.pinnedTabs', JSON.stringify([OVERVIEW_TAB]));
    const closed = await import('../js/state.js?octo=closed');
    assert.deepEqual(closed.state.tabs, [OVERVIEW_TAB, 4], 'closed by the user, it is not brought back');
    stored.delete('octo.octoTab');
    stored.set('orkai.tabs', JSON.stringify([OVERVIEW_TAB, 4, OCTO_TAB]));
    const moved = await import('../js/state.js?octo=moved');
    assert.deepEqual(moved.state.tabs, [OCTO_TAB, OVERVIEW_TAB, 4], 'offered once, and never twice in the strip');
  } finally {
    delete globalThis.window;
  }
  const { ICON_ACTIVITY, ICON_CHAT, ICON_DECISIONS, ICON_OCTO, ICON_PROJECTS } = await import('../js/icons.js');
  for (const icon of [ICON_ACTIVITY, ICON_CHAT, ICON_DECISIONS, ICON_OCTO, ICON_PROJECTS]) assert.match(icon, /^<svg [^>]*width="14" height="14"[^>]*>.*<\/svg>$/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.octo:not\(\[hidden\]\) \{ animation: view-in var\(--motion-slow\) var\(--ease-out\); \}/);
  assert.doesNotMatch(css, /:root\[data-sidebar="collapsed"\] \.orchestrator \{ display: none; \}/, 'the orchestrator stays in the collapsed sidebar');
  assert.match(css, /:root\[data-sidebar="collapsed"\] \.orchestrator-row \{ justify-content: center; gap: 0; width: 32px; height: 32px; padding: 0; \}/, 'the icons of Chat, Decisions, Activity and Projects are shown alone');
  assert.match(css, /:root\[data-sidebar="collapsed"\] \.orchestrator-row \.session-name, :root\[data-sidebar="collapsed"\] \.orchestrator-row \.session-count \{ display: none; \}/);
  const octo = readFileSync(join(REPO, 'desktop/ui/js/octo.js'), 'utf8');
  assert.match(octo, /'aria-label': text, title: text, onclick: \(\) => openOcto\(name\)/, 'a collapsed row still has a name');
  assert.match(css, /\.tab\[data-tab="octo"\] > svg \{ color: var\(--color-accent\); \}/);
  assert.match(css, /\.octo-badge, \.tab-badge \{[^}]*background: var\(--color-waiting\); color: var\(--color-waiting-ink\);/);
  const rules = css.split('\n').filter((line) => /^(\.octo-(?!mark|spin)|\.orchestrator|\.segmented\.octo-mode|\.field\.octo)/.test(line));
  assert.ok(rules.length > 150, `only ${rules.length} rules found`);
  for (const rule of rules) assert.doesNotMatch(rule, /#[0-9a-fA-F]{3,8}\b|rgba?\(/, `only theme tokens, so every theme works: ${rule.slice(0, 60)}`);
});

test('the help explains the three modes of Octo, its engine and its instructions in both languages', async () => {
  const { HELP } = await import('../js/help.js');
  const { MODE_TEXTS } = await import('../js/orchestrator.js');
  const [en, pt] = [HELP.en.octo, HELP['pt-BR'].octo];
  assert.equal(en[0], 'Octo, the orchestrator');
  assert.equal(pt[0], 'Octo, o orquestrador');
  assert.deepEqual(en[1].map(([name]) => name), ['Observe', 'Moderate', 'Bypass', 'Engine', 'OCTO.md']);
  assert.deepEqual(pt[1].map(([name]) => name), ['Observar', 'Moderado', 'Bypass', 'Motor', 'OCTO.md']);
  for (const [, text] of [...en[1], ...pt[1]]) assert.ok(text.length > 30 && text.endsWith('.'), text);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/help.js'), 'utf8'), /h\('div', \{ class: 'help-group help-octo' \}, h\('span', \{ class: 'caps help-group-title' \}, copy\.octo\[0\]\), \.\.\.copy\.octo\[1\]\.map\(shortcut\)\),/);
  assert.deepEqual(MODE_TEXTS, {
    observe: 'Octo watches and reports. It never answers an agent. Every question comes to you, with what it would have said.',
    moderate: 'Octo answers what your rules and the task already settle. Anything truly open, irreversible or outside the task waits for you.',
    bypass: 'Octo decides everything and allows everything, with no limits. Nothing waits for you. You read what it did in Activity.',
  });
});

test('the island counts every agent that is still around and puts who needs you first', async () => {
  const { ISLAND_MAX_ROWS, islandAgents, islandCounts, islandGroups } = await import('../js/islandview.js');
  const fleet = [
    agent({ id: 1, project: 'dev/octo', color: '#fab283', state: 'idle' }),
    agent({ id: 2, project: 'dev/octo', color: '#fab283', state: 'done' }),
    agent({ id: 3, project: 'work/api', color: '#78afff', state: 'working' }),
    agent({ id: 4, project: 'site/landing', color: '#ba8cff', state: 'paused' }),
    agent({ id: 5, project: 'work/api', color: '#78afff', state: 'idle', starting: true }),
    agent({ id: 6, project: 'work/api', color: '#78afff', state: 'exited' }),
    agent({ id: 7, project: 'dev/octo', color: '#fab283', state: 'lost' }),
  ];
  const around = islandAgents(fleet);
  assert.deepEqual(around.map((item) => item.id), [1, 2, 3, 4, 5, 7], 'an agent that ended is not on the island');
  assert.deepEqual(islandCounts(around), { total: 6, needs: 1, working: 2, done: 1, idle: 2 }, 'starting counts as working');
  const layout = islandGroups(around);
  assert.deepEqual(layout.groups.map((group) => group.project), ['site/landing', 'work/api', 'dev/octo'], 'the project with someone waiting comes first');
  assert.deepEqual(layout.groups[2].agents.map((item) => item.id), [2, 1, 7], 'done before idle inside a project');
  assert.equal(layout.groups[1].color, '#78afff');
  assert.deepEqual([layout.more, layout.projects], [0, 3]);
  const many = Array.from({ length: 44 }, (unused, index) => agent({ id: index + 1, project: `team/project-${index % 6}`, state: index === 43 ? 'paused' : 'idle' }));
  const bounded = islandGroups(many);
  assert.equal(bounded.groups.reduce((sum, group) => sum + group.agents.length, 0), ISLAND_MAX_ROWS, 'the panel never grows past its bound');
  assert.equal(bounded.more, 44 - ISLAND_MAX_ROWS);
  assert.equal(bounded.projects, 6, 'the summary still counts every project');
  assert.equal(bounded.groups[0].agents[0].id, 44, 'who needs you is never among the hidden ones');
  assert.deepEqual(islandCounts([]), { total: 0, needs: 0, working: 0, done: 0, idle: 0 });
  assert.deepEqual(islandGroups([]), { groups: [], more: 0, projects: 0 });
});

test('the island counts what is done the way the window title does, leaving out what the focus or a mute silences', async () => {
  const { islandCounts } = await import('../js/islandview.js');
  const { windowTitle } = await import('../js/alerts.js');
  const { focusScope, outsideFocus } = await import('../js/focus.js');
  const { quietHere } = await import('../js/mute.js');
  const agents = [
    agent({ id: 1, state: 'done', project: 'acme/web' }),
    agent({ id: 2, state: 'done', project: 'acme/web' }),
    agent({ id: 3, state: 'done', project: 'lab/infra' }),
    agent({ id: 4, state: 'paused', project: 'lab/infra' }),
  ];
  const overview = { agents, views: [], focus: { on: { kind: 'filter', value: 'project:acme/web' } } };
  const scope = focusScope(overview, agents, [], NOW);
  const quiet = (one) => quietHere([], one, NOW) || outsideFocus(scope, one);
  assert.equal(islandCounts(agents, quiet).done, 2, 'the done agent outside the focus is not counted');
  assert.equal(islandCounts(agents, quiet).needs, 1, 'a question always counts');
  assert.equal(islandCounts(agents, quiet).total, 4);
  assert.equal(islandCounts(agents).done, 3, 'without a focus everything counts');
  assert.equal(windowTitle(agents, quiet), '‖1 ✔2 · Octo', 'the window title counts the same');
  const muted = [{ target: { kind: 'project', value: 'acme/web' } }];
  assert.equal(islandCounts(agents, (one) => quietHere(muted, one, NOW)).done, 1, 'a muted project is left out too');
  const island = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  assert.match(island, /islandCounts\(agents, \(agent\) => quietHere\(rulesOf\(view\.overview\), agent, now\(\)\) \|\| outsideFocus\(scope, agent\)\)/);
});

test('the island grows from the pill to the panel, and under a notch it keeps the pill on top', async () => {
  const { islandShape } = await import('../js/islandview.js');
  const [pill, panel] = [{ width: 132, height: 30 }, { width: 360, height: 331 }];
  const layout = { edge: 'top', offset: 220 };
  const viewport = { width: 440, height: 480 };
  const collapsed = { ...pill, x: 154, y: 0 };
  const expanded = { ...panel, x: 40, y: 0 };
  assert.deepEqual(islandShape(pill, panel, null, false, layout, viewport), { collapsed, expanded, shown: collapsed });
  assert.deepEqual(islandShape(pill, panel, null, true, layout, viewport).shown, expanded);
  const notch = { width: 184, height: 38 };
  const wings = { width: 364, height: 38 };
  const under = islandShape(wings, panel, notch, true, layout, viewport);
  assert.deepEqual(under.expanded, { x: 38, y: 0, width: 364, height: 369 }, 'the panel opens below the notch, as wide as the wings');
  assert.deepEqual(under.shown, under.expanded);
  assert.deepEqual(islandShape(wings, panel, notch, false, layout, viewport).shown, { ...wings, x: 38, y: 0 });
});

test('the island opens inward at all four edges and keeps the panel on screen near a corner', async () => {
  const { islandShape } = await import('../js/islandview.js');
  const pill = { width: 132, height: 30 };
  const panel = { width: 360, height: 331 };
  const viewport = { width: 440, height: 480 };
  const docks = [
    ['top', 414, [308, 0], [80, 0]],
    ['bottom', 100, [34, 450], [0, 149]],
    ['left', 100, [0, 85], [0, 0]],
    ['right', 410, [308, 395], [80, 149]],
  ];
  for (const [edge, offset, [pillX, pillY], [panelX, panelY]] of docks) {
    const shape = islandShape(pill, panel, null, true, { edge, offset }, viewport);
    assert.deepEqual(shape.collapsed, { ...pill, x: pillX, y: pillY }, edge);
    assert.deepEqual(shape.shown, { ...panel, x: panelX, y: panelY }, edge);
  }
});

test('the shared usage rings clamp percentages, keep two windows and preserve the provider icon', () => {
  const source = readFileSync(join(REPO, 'desktop/ui/js/usageview.js'), 'utf8').replace(/^import .*;\n/gm, '').replaceAll('export ', '');
  const context = {
    h: (tag, props, ...children) => ({ tag, props, children }),
    svg: (markup) => ({ markup }),
    providerIcon: () => '<svg data-provider="claude"/>',
    kindColor, kindMark: () => 'C', usageColor,
    ICON_CPU: '<svg/>', ICON_MEMORY: '<svg/>',
  };
  const build = runInNewContext(`${source}\nusageRing;`, context);
  const entry = { kind: 'claude', windows: [{ used: -5 }, { used: 125 }, { used: 40 }] };
  const ring = build(entry);
  const markup = ring.children[0].markup;
  assert.equal((markup.match(/class="ring-fill"/g) || []).length, 2, 'the compact ring is bounded to two windows');
  assert.match(markup, /stroke-dasharray="0 100"/);
  assert.doesNotMatch(markup, /stroke-dasharray="125|stroke-dasharray="100 100"/);
  assert.match(markup, /var\(--color-lost\)/);
  assert.match(ring.children[1].children[0].markup, /data-provider="claude"/);
  assert.equal((build({ ...entry, windows: [] }).children[0].markup.match(/<circle/g) || []).length, 0);
});

test('the island receives plan usage without replacing its fleet or polling another endpoint', () => {
  const page = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  const view = { overview: { agents: [agent({})] }, skew: 0, usage: [] };
  let renders = 0;
  const handler = runInNewContext(`${page.slice(page.indexOf('function onMessage('), page.indexOf('function onStorage('))}\nonMessage;`, { view, render: () => { renders += 1; }, Date });
  const entries = [{ kind: 'claude', windows: [{ label: 'session', used: 42, resetsAt: NOW }] }];
  handler({ type: 'usage', entries });
  assert.equal(view.usage, entries);
  assert.equal(view.overview.agents.length, 1);
  assert.equal(renders, 1);
  handler({ type: 'welcome' });
  assert.equal(renders, 1);
  handler({ type: 'usage', entries: [] });
  assert.equal(view.usage.length, 0);
  assert.equal(renders, 2, 'signed-out providers disappear on the next usage update');
  assert.match(page, /from '\.\/usageview\.js'/);
  assert.match(page, /usageShown\(entries, false\)/, 'the pill uses the same bounded selection as the collapsed sidebar');
});

test('the expanded island keeps only compact usage rings beside its title', () => {
  const page = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  let children;
  const ring = { class: 'island-usage-rings' };
  const render = runInNewContext(`${page.slice(page.indexOf('function renderHead('), page.indexOf('function icon('))}\nrenderHead;`, {
    $: () => ({}),
    paint: (_, signature, build) => { children = build(); },
    h: (tag, props, ...children) => ({ tag, props, children }),
    brand: () => 'O',
    summary: () => 'No agents yet',
    chips: () => [],
    focusPill: () => null,
    usageRings: (entries) => entries.length ? ring : null,
    systemMeters: () => meters,
  });
  const meters = { class: 'system-meters' };
  const entry = { kind: 'codex', windows: [] };
  render({}, 'idle', ['octo'], 0, [entry]);
  const title = children[1].children[0];
  assert.equal(title.props.class, 'island-title-line');
  assert.equal(title.children[0].children[0], 'Octo');
  assert.equal(title.children[1], meters, 'the CPU and the memory right after the name');
  assert.equal(title.children[2], ring);
  assert.doesNotMatch(page, /usageCard|island-usage-cards/);
  render({}, 'idle', ['octo'], 0, []);
  assert.equal(children[1].children[0].children[2], null);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.island-head \.island-mark, \.island-head \.usage-ring \{ width: 28px; height: 28px; \}/);
  for (const root of [':root[data-kai]', ':root[data-theme="old"]']) {
    assert.ok(css.includes(`${root} .island-head .usage-ring`), 'the rings also follow the larger Kai icon');
  }
  assert.match(css, /\.island-head \.usage-ring-icon \{ width: 50%; height: 50%; \}/);
  assert.match(css, /\.island-usage-rings \.usage-ring \{ width: 24px; height: 24px; \}/, 'the collapsed pill keeps its compact size');
});

test('the island is a page of its own that only asks the core for what the core offers', () => {
  const html = readFileSync(join(REPO, 'desktop/ui/island.html'), 'utf8');
  assert.match(html, /<html lang="en" data-island>/);
  assert.match(html, /<link rel="stylesheet" href="styles\.css">/, 'the same tokens and themes as the app');
  assert.deepEqual([...html.matchAll(/<script[^>]*>/g)].map(([tag]) => tag), ['<script type="module" src="js/island.js">'], 'no terminal and no inline script');
  const page = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  const core = rust('desktop/src/island.rs');
  const handlers = rust('desktop/src/link.rs').match(/generate_handler!\[([\s\S]*?)\]/)[1];
  const invoked = [...new Set([...page.matchAll(/invoke\('(\w+)'/g)].map(([, name]) => name))].sort();
  assert.deepEqual(invoked, ['island_attach', 'island_drag', 'island_layout', 'island_notch', 'island_open', 'island_shape']);
  for (const name of invoked) {
    assert.match(core, new RegExp(`pub fn ${name}\\(`), name);
    assert.ok(handlers.includes(`island::${name}`), `${name} is registered`);
  }
  assert.match(core, /const HOVER_EVENT: &str = "island-hover";/);
  assert.match(page, /const HOVER_EVENT = 'island-hover';/);
  assert.match(core, /const OPEN_EVENT: &str = "island-open";/);
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8'), /listen\('island-open', \(event\) => \{\n\s*if \(REMOTE\) switchDevice\(null, event\.payload\);\n\s*else openAgent\(findAgent\(event\.payload\)\);\n\s*\}\);/, 'a click on the island opens that agent in the app, back on this computer when the window is on another one');
  assert.match(core, /const PAGE: &str = "island\.html";/);
  assert.doesNotMatch(page, /from '\.\/(state|settings|main|sidebar|terminal)\.js'/, 'the island loads none of the app');
  assert.match(page, /if \(message\.type !== 'state'\) return;/, 'it only reads the overview');
  assert.match(page, /keepSpinning\(counts\.working > 0\);/, 'no timer spins while nothing works');
  assert.match(page, /setInterval\(\(\) => view\.open && tickTimes\(\), TICK_MS\);/, 'the times only tick while it is open');
  assert.match(page, /if \(languageStale\(\)\) window\.location\.reload\(\);/, 'it follows the language of the app');
  const capability = JSON.parse(readFileSync(join(REPO, 'desktop/capabilities/island.json'), 'utf8'));
  assert.deepEqual([capability.windows, capability.permissions], [['island'], ['core:default']], 'the island gets no window controls and no notifications');
  assert.match(rust('desktop/src/link.rs'), /if webview\.label\(\) == MAIN_WINDOW && payload\.event\(\) == PageLoadEvent::Started/, 'loading the island never closes the terminals of the app');
  assert.match(rust('desktop/src/link.rs'), /if window\.label\(\) == MAIN_WINDOW && matches!\(event, WindowEvent::Destroyed\) \{\n\s+island::close\(window\.app_handle\(\)\);/, 'closing Octo takes the island with it');
});

test('the island is turned on in Appearance, saved with the settings, and only offered where it exists', async () => {
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  assert.match(settings, /kaiRow\(\),\n\s+islandRow\(\),/);
  assert.match(settings, /if \(!current\.islandAvailable\) return null;/);
  assert.match(settings, /toggle\(current\.config\.island, \(on\) => save\(\{ island: on \}\), t\('Island on the screen'\)\)/);
  assert.match(rust('src/config.rs'), /pub island: bool,/);
  assert.match(rust('src/config.rs'), /island: false,/, 'off until someone turns it on');
  assert.match(rust('desktop/src/settings.rs'), /island::apply\(&app, settings\.config\.island\);/, 'saving shows or hides it right away');
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['Island on the screen'], 'Ilha na tela');
  assert.equal(PT['Open Octo'], 'Abrir o Octo');
  assert.equal(PT['{count} idle'], '{count} ociosos');
  assert.equal(PT['and {count} more'], 'e mais {count}');
  const page = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  for (const [, text] of [...page.matchAll(/\bt\('((?:[^'\\]|\\.)+)'/g), ...settings.match(/function islandRow\(\) \{[\s\S]*?\n\}/)[0].matchAll(/\bt\('((?:[^'\\]|\\.)+)'/g)]) {
    assert.ok(Object.hasOwn(PT, text), `in Portuguese: ${text}`);
  }
});

test('the island still attaches and fits when its initial layout request fails', async () => {
  const page = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  const calls = [];
  let layout;
  const context = {
    applyStatic() {}, applyTheme() {}, onStorage() {}, render() {}, open() {}, initDrag() {}, fit() {}, tickTimes() {}, onMessage() {},
    watchSystemUsage: () => calls.push('system'),
    MutationObserver: class { observe() {} },
    document: { documentElement: {}, addEventListener() {} },
    window: {
      innerWidth: 440,
      matchMedia: () => ({ addEventListener() {} }),
      addEventListener() {},
      __TAURI__: { event: { listen: async () => {} } },
    },
    $: () => ({ addEventListener() {} }),
    setInterval: () => calls.push('tick'),
    setLayout: (value) => { layout = value; },
    channel: () => 'channel',
    invoke: async (command) => {
      calls.push(command);
      if (command !== 'island_attach') throw new Error('IPC unavailable');
    },
    HOVER_EVENT: 'island-hover', LAYOUT_EVENT: 'island-layout', TICK_MS: 1000,
    primaryNotch: null,
  };
  await runInNewContext(page.slice(page.indexOf('async function start()')), context);
  assert.deepEqual(JSON.parse(JSON.stringify(layout)), { edge: 'top', offset: 220, notch: true });
  assert.deepEqual(calls, ['island_notch', 'island_layout', 'tick', 'system', 'island_attach']);
});

test('every layout update reports the shape again even if its rectangles have not changed', () => {
  const page = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  const view = { shape: 'previous rectangles' };
  const island = { dataset: {}, hasAttribute: () => false };
  let reports = 0;
  const context = {
    view,
    primaryNotch: null,
    $: () => island,
    document: { documentElement: { toggleAttribute() {} } },
    render: () => { assert.equal(view.shape, ''); reports += 1; view.shape = 'same rectangles'; },
  };
  const setLayout = runInNewContext(`${page.slice(page.indexOf('function setLayout('), page.indexOf('function initDrag('))}\nsetLayout;`, context);
  const layout = { edge: 'top', offset: 220, notch: false };
  setLayout(layout);
  setLayout(layout);
  assert.equal(reports, 2);
});

test('the island outline only hides the line against its screen edge', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  for (const [edge, inset] of [['bottom', '0 0 -1px'], ['left', '0 0 0 -1px'], ['right', '0 -1px 0 0']]) {
    assert.ok(css.includes(`.island[data-edge="${edge}"]::after { inset: ${inset}; }`), edge);
  }
});

test('the island wears the theme, stays flat against its edge and moves like one piece', () => {
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /:root\[data-island\], :root\[data-island\] body \{ background: transparent; \}/, 'only the island is painted on the screen');
  const island = css.split('\n').find((line) => line.startsWith('.island {'));
  assert.match(island, /position: fixed;/);
  assert.match(island, /border-radius: 0 0 var\(--island-radius\) var\(--island-radius\); background: var\(--color-bg\);/, 'flat against the edge, round below, in the color of the theme');
  assert.match(css, /\.island\[data-ready\]\[data-open="true"\] \{[^}]*transition: width 460ms var\(--ease-island\), height 460ms var\(--ease-island\)/, 'it springs open');
  assert.match(css, /\.island\[data-ready\] \{[^}]*transition: width 320ms var\(--ease-out\), height 320ms var\(--ease-out\)/, 'and settles back');
  assert.match(css, /\.island\[data-mood="needs"\]::after \{ animation: island-needs 1\.8s ease-in-out infinite; \}/, 'the edge glows while someone waits for you');
  assert.match(css, /\.island-panel \{[^}]*width: min\(360px, 100vw\); max-height: min\(400px, 100vh\);/, 'a small panel, never a second app');
  const rules = css.split('\n').filter((line) => /^(\.island|:root\[data-(island|notch)\])/.test(line));
  assert.ok(rules.length > 35, `only ${rules.length} rules found`);
  for (const rule of rules) assert.doesNotMatch(rule.replace(/box-shadow: [^;]+;/g, ''), /#[0-9a-fA-F]{3,8}\b|rgba?\(/, `only theme tokens, so every theme works: ${rule.slice(0, 60)}`);
});

test('the sidebar lists the devices below the sessions, with a way to add one', async () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<nav id="session-rail"[^>]*><\/nav>(?:\s*<section id="views-section"[^>]*>[\s\S]*?<\/section>)?\s*<section class="sessions">\s*<span class="caps" data-i18n="Devices">Devices<\/span>\s*<div id="devices" class="session-list"><\/div>\s*<\/section>/, 'right below the sessions');
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT.Devices, 'Dispositivos');
  assert.equal(PT['Add a device'], 'Adicionar dispositivo');
  const devices = readFileSync(join(REPO, 'desktop/ui/js/devices.js'), 'utf8');
  assert.match(devices, /onclick: \(\) => openAddDevice\(\) \},\s*h\('span', \{ class: 'chevron' \}, svg\(ICON_PLUS\)\)/, 'a plus opens the dialog that takes the link');
  assert.match(devices, /invoke\('add_device', \{ pairing \}\)/);
  assert.match(devices, /const device = await adding;\n\s*closeDialog\(\);\n\s*switchDevice\(device\.id\);/, 'an added device always takes the window to it, on its new connection');
  const handlers = rust('desktop/src/link.rs').match(/generate_handler!\[([\s\S]*?)\]/)[1];
  for (const name of ['devices', 'add_device', 'add_server', 'unlock_device', 'rename_device', 'forget_device', 'retry_device']) {
    assert.ok(handlers.includes(`devices::${name}`), `${name} is registered`);
    assert.ok(devices.includes(`invoke('${name}'`), `${name} is used by the window`);
  }
  const core = rust('src/devices.rs');
  assert.doesNotMatch(core.match(/pub struct DeviceInfo \{[\s\S]*?\n\}/)[0], /key|secret/, 'what the window lists never carries the key of a device');
});

test('another Octo connected to this one is listed as a computer, not as a phone in a browser', async () => {
  const { describeDevice } = await import('../js/pair.js');
  const agent = rust('src/remote.rs').match(/format!\("(Octo\/)\{\} \(\{PLATFORM\}\)"/)[1];
  assert.equal(agent, 'Octo/');
  for (const [platform, name] of [['Windows', 'Windows computer'], ['Macintosh', 'macOS computer'], ['Linux', 'Linux computer']]) {
    assert.ok(rust('src/remote.rs').includes(`const PLATFORM: &str = "${platform}";`), platform);
    assert.equal(describeDevice({ agent: `${agent}0.2.45 (${platform})`, model: 'Octo desktop' }).name, name);
  }
  const pair = readFileSync(join(REPO, 'desktop/ui/js/pair.js'), 'utf8');
  assert.match(pair, /const OCTO_AGENT = 'Octo\/';/);
  assert.match(pair, /device\.agent\.startsWith\(OCTO_AGENT\) \? t\('Octo on the desktop'\)/);
});

test('a device says how it is doing in a few words', async () => {
  const { deviceError, deviceNote, deviceTone, linkProblem } = await import('../js/devices.js');
  assert.equal(deviceTone('live'), 'live');
  assert.equal(deviceTone('connecting'), 'pending');
  for (const phase of ['offline', 'unpaired', 'outdated', 'replaced']) assert.equal(deviceTone(phase), 'down', phase);
  assert.equal(deviceNote({ phase: 'live', agents: 3, waiting: 0 }), '3 agents');
  assert.equal(deviceNote({ phase: 'live', agents: 1, waiting: 1 }), '1 agent · 1 waiting for you');
  assert.equal(deviceNote({ phase: 'connecting' }), 'Connecting…');
  assert.equal(deviceNote({ phase: 'offline' }), 'Offline · trying again');
  assert.match(deviceNote({ phase: 'unpaired' }), /paste a new one/);
  assert.equal(linkProblem('unpaired').action, 'link', 'a link that stopped working asks for a new one');
  assert.equal(linkProblem('offline').action, 'link', 'a quick tunnel that restarted has a new address');
  assert.equal(linkProblem('outdated').action, 'retry');
  assert.equal(linkProblem('connecting').action, null);
  const phases = rust('src/remote.rs').match(/pub enum Phase \{([\s\S]*?)\}/)[1].match(/[A-Z]\w+/g).map((name) => name.toLowerCase());
  assert.deepEqual(phases, ['connecting', 'live', 'offline', 'unpaired', 'outdated', 'replaced', 'installing', 'password', 'unsupported', 'changed']);
  for (const phase of phases) assert.ok(deviceNote({ phase, agents: 0, waiting: 0 }) && linkProblem(phase).title, phase);
  assert.match(deviceError('that is not a pairing link of Octo; copy it'), /not an Octo pairing link/);
  assert.match(deviceError('Octo keeps up to 16 devices; forget one first'), /full/);
  assert.equal(deviceError('boom'), 'boom');
  const core = rust('src/devices.rs');
  assert.ok(core.includes('that is not a pairing link of Octo'), 'the text the window looks for is the one the core says');
  assert.ok(core.includes('forget one first'));
});

test('a server is added by ssh with its host, port and user, and the password is never kept by the window', async () => {
  const { deviceError, deviceNote, deviceTone, linkProblem, linkStopped, serverFields } = await import('../js/devices.js');
  assert.deepEqual(serverFields(' 10.0.0.7 ', '', ' root '), { host: '10.0.0.7', port: 22, user: 'root' }, 'an empty port is the port of ssh');
  assert.deepEqual(serverFields('build.example', '2222', 'deploy'), { host: 'build.example', port: 2222, user: 'deploy' });
  for (const [host, port, user] of [['', '22', 'root'], ['host', '22', ''], ['host', '0', 'root'], ['host', '70000', 'root'], ['host', 'ssh', 'root'], ['host', '2.5', 'root']]) {
    assert.equal(serverFields(host, port, user), null, `${host}:${port} ${user}`);
  }
  assert.equal(deviceTone('installing'), 'pending');
  for (const phase of ['password', 'unsupported', 'changed']) {
    assert.equal(deviceTone(phase), 'down', phase);
    assert.ok(linkStopped(phase), `${phase} waits for the person`);
  }
  assert.ok(!linkStopped('offline') && !linkStopped('installing') && !linkStopped('live'));
  assert.equal(deviceNote({ phase: 'password' }), 'Needs the password');
  assert.equal(linkProblem('password', 'ssh').action, 'password');
  assert.match(linkProblem('password', 'ssh').text, /memory only and is never saved/);
  assert.equal(linkProblem('offline', 'ssh').action, 'retry', 'a server has no link to paste');
  assert.equal(linkProblem('offline', 'link').action, 'link');
  assert.match(linkProblem('installing', 'ssh').text, /~\/\.octo\/bin.*SHA-256/);
  assert.match(deviceError('that is not a host name or an address'), /host name/);
  assert.match(deviceError('that is not a user name'), /user name/);
  const stopped = rust('src/remote.rs').match(/pub fn stopped\(self\) -> bool \{[\s\S]*?\n    \}/)[0].match(/Phase::(\w+)/g).map((name) => name.slice(7).toLowerCase());
  for (const phase of stopped) assert.ok(linkStopped(phase), `${phase} stops in the core and in the window`);
  const devices = readFileSync(join(REPO, 'desktop/ui/js/devices.js'), 'utf8');
  assert.match(devices, /const secret = password\.value;\n\s*password\.value = '';\n\s*return invoke\('add_server', \{ \.\.\.server, password: secret \|\| null \}\);/, 'the field is emptied as soon as the password is handed over');
  assert.match(devices, /const password = field\.value;\n\s*if \(!password\) return;\n\s*field\.value = '';\n\s*invoke\('unlock_device', \{ id, password \}\)/);
  assert.match(devices, /type: 'password', autocomplete: 'off'/);
  assert.doesNotMatch(devices, /storage\.set\([^)]*password/i, 'no password in the storage of the window');
  assert.match(devices, /into ~\/\.octo\/bin on that machine, checks its SHA-256 and runs it as your user\. No sudo, nothing outside your home folder\./, 'the dialog says what is installed and where');
  const core = rust('src/ssh.rs');
  assert.match(core, /pub const INSTALL_DIR: &str = "\.octo\/bin";/, 'and that is where the core installs it');
  assert.ok(core.includes('that is not a host name or an address') && core.includes('that is not a user name') && core.includes('that is not a port'));
  const saved = rust('src/devices.rs').match(/struct Saved \{[\s\S]*?\n\}/)[0];
  assert.doesNotMatch(saved, /password/, 'what is written to disk has no password');
  assert.doesNotMatch(rust('src/ssh.rs').match(/pub struct Server \{[\s\S]*?\n\}/)[0], /password/);
  const workflow = readFileSync(join(REPO, '.github/workflows/ci.yml'), 'utf8');
  for (const [key, name] of [...core.matchAll(/pub const ASSET_\w+: &str = "([^"]+)";/g)].map((match) => [match[1], match[1].includes('aarch64') ? 'octo-server-linux-aarch64' : 'octo-server-linux-x86_64'])) {
    assert.ok(workflow.includes(`"${key}": "${name}"`), `the release publishes ${key}`);
  }
});

test('each device keeps its own session, tabs and folders in the window', async () => {
  const { scopedKey, scopedKeysOf } = await import('../js/device.js');
  assert.equal(scopedKey('orkai.tabs', null), 'orkai.tabs', 'this computer keeps the keys it always had');
  assert.equal(scopedKey('orkai.tabs', 'abc'), 'orkai.tabs@abc');
  assert.deepEqual(scopedKeysOf(['orkai.tabs', 'orkai.tabs@abc', 'orkai.session@abc', 'orkai.session@abcd', 'octo.device'], 'abc'), ['orkai.tabs@abc', 'orkai.session@abc']);
  assert.deepEqual(scopedKeysOf(['orkai.tabs'], null), [], 'forgetting nothing never touches this computer');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/state.js'), 'utf8'), /^import \{ deviceStorage as storage \} from '\.\/device\.js';/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /const REMOTE = activeDevice\(\);/);
  assert.match(main, /connect\(onMessage, REMOTE\)\.catch\(\(err\) => \{\n\s*if \(REMOTE\) switchDevice\(null\);/, 'a device that is gone sends the window back to this computer');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/transport.js'), 'utf8'), /invoke\('attach', \{ channel: channel\(onMessage\), device \}\)/);
  assert.match(rust('desktop/src/link.rs'), /fn attach\(link: State<'_, Link>, channel: Channel, device: Option<String>\)/);
});

test('the screen another Octo sends is drawn by the same terminal, row by row', async () => {
  const { screenAnsi, screenFrame, wheelLines } = await import('../js/remoteterm.js');
  const { decodeFrame } = await import('../js/termwire.js');
  const screen = { agent: 7, rows: 30, cols: 300, full: true, cursor: [1, 4], scroll: 0, lines: [[0, [['ab', -1, -1, 0], ['cd', 1, -1, 1]]], [1, [['x', 256 + 0xff5f87, 4, 16 | 8]]]] };
  const ansi = screenAnsi(screen);
  assert.ok(ansi.startsWith('\x1b[?25l\x1b[?7l\x1b[0m\x1b[2J'), 'a full screen starts from a clean one, with no wrap to scroll it');
  assert.ok(ansi.includes('\x1b[1;1H\x1b[0m\x1b[2K\x1b[0mab\x1b[0;1;38;5;1mcd'));
  assert.ok(ansi.includes('\x1b[2;1H\x1b[0m\x1b[2K\x1b[0;4;7;38;2;255;95;135;48;5;4mx'));
  assert.ok(ansi.endsWith('\x1b[0m\x1b[2;5H\x1b[?25h'), 'the cursor ends where the agent has it');
  const full = decodeFrame(screenFrame(screen));
  assert.deepEqual([full.kind, full.rows, full.cols], ['snapshot', 30, 300]);
  assert.equal(new TextDecoder().decode(full.data), ansi);
  const partial = { ...screen, full: false, cursor: null, lines: [[2, [['ç', -1, -1, 0]]]] };
  const frame = decodeFrame(screenFrame(partial));
  assert.equal(frame.kind, 'output', 'a change repaints only its rows');
  assert.equal(new TextDecoder().decode(frame.data), '\x1b[?25l\x1b[?7l\x1b[3;1H\x1b[0m\x1b[2K\x1b[0mç\x1b[0m');
  assert.deepEqual([wheelLines(-120), wheelLines(53), wheelLines(0)], [3, -3, 0], 'the wheel up shows older lines');
  const flags = rust('src/pwa/screen.rs');
  for (const [name, value] of [['BOLD', 1], ['DIM', 2], ['ITALIC', 4], ['UNDERLINE', 8], ['INVERSE', 16]]) assert.match(flags, new RegExp(`pub const ${name}: u8 = ${value};`));
});

test('a terminal on another Octo opens, types, pastes, scrolls and closes through the link', async () => {
  const { RemoteView } = await import('../js/remoteterm.js');
  const sent = [];
  let running = true;
  const view = new RemoteView((message) => sent.push(message), () => running);
  const frames = [];
  const handlers = view.handlers({ copy: 'kept', image: 'kept' });
  assert.equal(handlers.copy, 'kept', 'what does not travel stays as the window had it');
  const first = await handlers.open(7, { rows: 30, cols: 100 }, (frame) => frames.push(frame));
  handlers.input(first, new TextEncoder().encode('ls ção\r'));
  handlers.paste(first, 'two\nlines');
  handlers.resize(first, { rows: 40, cols: 120 });
  handlers.wheel(first, -100);
  handlers.wheel(first, 0);
  assert.deepEqual(sent, [
    { type: 'open', agent: 7, rows: 30, cols: 100 },
    { type: 'keys', data: 'ls ção\r' },
    { type: 'paste', text: 'two\nlines' },
    { type: 'size', rows: 40, cols: 120 },
    { type: 'scroll', lines: 3 },
  ]);
  const screen = { agent: 7, rows: 30, cols: 100, full: true, cursor: null, scroll: 0, lines: [] };
  view.onScreen({ ...screen, agent: 8 });
  assert.equal(frames.length, 0, 'the screen of another agent is not drawn here');
  view.onScreen(screen);
  assert.equal(frames.length, 1);
  running = false;
  view.settle();
  view.settle();
  assert.deepEqual(frames.slice(1).map((frame) => Array.from(frame)), [[2]], 'an agent that stopped ends the terminal once, so it reopens when the agent is back');
  sent.length = 0;
  const second = await handlers.open(9, { rows: 30, cols: 100 }, () => {});
  handlers.input(first, new TextEncoder().encode('late'));
  handlers.close(first);
  assert.deepEqual(sent, [{ type: 'open', agent: 9, rows: 30, cols: 100 }], 'a terminal that was replaced no longer types or closes the new one');
  handlers.close(second);
  assert.deepEqual(sent.at(-1), { type: 'close' });
  const names = [...rust('src/pwa/protocol.rs').matchAll(/^    (Open|Keys|Paste|Size|Scroll|Close)\b/gm)].map((match) => match[1].toLowerCase());
  assert.deepEqual([...new Set(names)].sort(), ['close', 'keys', 'open', 'paste', 'scroll', 'size'], 'every message is one the other Octo knows');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'screen':\n\s*if \(remoteView\) remoteView\.onScreen\(message\);/);
  assert.match(main, /return remoteView \? remoteView\.handlers\(\{ \.\.\.local, image: onlyHere, drops: \(\) => \{\} \}\) : local;/);
});

test('the CPU and the memory read as clamped, rounded percentages in the colors of the plan usage', async () => {
  const { systemReadings } = await import('../js/usageview.js');
  const [cpu, memory] = systemReadings({ cpu: 23.4, memory: 91.6 });
  assert.deepEqual(cpu, { key: 'cpu', used: 23.4, text: '23%', color: usageColor(23.4), tip: 'CPU 23%' });
  assert.deepEqual(memory, { key: 'memory', used: 91.6, text: '92%', color: 'var(--color-lost)', tip: 'Memory 92%' });
  const [low, high] = systemReadings({ cpu: -4, memory: 140 });
  assert.equal(low.used, 0);
  assert.equal(low.text, '0%');
  assert.equal(high.used, 100);
  assert.equal(high.text, '100%');
  assert.equal(systemReadings({}).every((reading) => reading.used === 0), true, 'a missing number reads as zero, never NaN');
  assert.equal(systemReadings({ cpu: USAGE_WARN, memory: 0 })[0].color, 'var(--color-waiting)');
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT.Memory, 'Memória');
});

test('every second the core samples the computer once and every meter on the page follows it in place', () => {
  const source = readFileSync(join(REPO, 'desktop/ui/js/usageview.js'), 'utf8').replace(/^import .*;\n/gm, '').replaceAll('export ', '');
  const meter = () => {
    const fill = { attributes: {}, style: {}, setAttribute(name, value) { this.attributes[name] = value; } };
    const pct = { textContent: '' };
    return { fill, pct, attributes: {}, title: '', setAttribute(name, value) { this.attributes[name] = value; }, querySelector: (selector) => (selector === '.ring-fill' ? fill : pct) };
  };
  const host = () => {
    const meters = { cpu: meter(), memory: meter() };
    return { meters, hidden: true, querySelector: (selector) => meters[selector.match(/data-meter="(\w+)"/)[1]] };
  };
  const hosts = [host(), host()];
  let listener;
  let firsts = 0;
  const context = {
    h: () => ({}), svg: () => ({}), usageColor, t: (text) => text,
    ICON_CPU: '', ICON_MEMORY: '',
    document: { querySelectorAll: (selector) => (selector === '.system-meters' ? hosts : []) },
    window: { __TAURI__: { event: { listen: (name, handler) => { listener = { name, handler }; } } } },
  };
  const watch = runInNewContext(`${source}\nwatchSystemUsage;`, context);
  watch(() => { firsts += 1; });
  assert.equal(listener.name, 'system-usage');
  listener.handler({ payload: { cpu: 12.5, memory: 75 } });
  listener.handler({ payload: { cpu: 95, memory: 40 } });
  assert.equal(firsts, 1, 'the island fits its pill again only when the meters first appear');
  for (const shown of hosts) {
    assert.equal(shown.hidden, false);
    assert.equal(shown.meters.cpu.pct.textContent, '95%');
    assert.equal(shown.meters.cpu.fill.attributes['stroke-dasharray'], '95 100');
    assert.equal(shown.meters.cpu.fill.style.stroke, 'var(--color-lost)');
    assert.equal(shown.meters.memory.pct.textContent, '40%');
    assert.equal(shown.meters.memory.title, 'Memory 40%');
    assert.equal(shown.meters.memory.attributes['aria-label'], 'Memory 40%');
  }
  assert.equal(rust('desktop/src/system_usage.rs').match(/pub const EVENT: &str = "([^"]+)";/)[1], 'system-usage', 'the same event the core emits');
  assert.match(rust('desktop/src/system_usage.rs'), /const EVERY: Duration = Duration::from_secs\(1\);/, 'updated every second');
  assert.match(rust('desktop/src/link.rs'), /system_usage::on_launch\(app\.handle\(\)\);/, 'sampled once for every window, not once per window');
});

test('the meters sit right of the Octo name in the sidebar and the island, only for this computer', () => {
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<span class="wordmark">Octo<\/span>\s*<span id="host" class="host"><\/span>\s*<\/div>\s*<span id="system-meters" class="brand-meters"><\/span>/, 'right of the name and the computer it runs on');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /if \(!REMOTE\) \{\n\s*invoke\('home_dir'\)[\s\S]*?\$\('system-meters'\)\.replaceChildren\(systemMeters\(\)\);\n\s*watchSystemUsage\(\);\n\s*\}/, 'another device shows its own name, so never this computer\'s numbers');
  const island = readFileSync(join(REPO, 'desktop/ui/js/island.js'), 'utf8');
  assert.match(island, /h\('span', \{ class: 'island-mark' \}, brand\(mood\)\),\n\s*systemMeters\(\),\n\s*usageRings\(entries\),/, 'the collapsed pill too');
  assert.match(island, /watchSystemUsage\(fit\);/);
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.system-meters:not\(\[hidden\]\) \{ display: flex;/, 'hidden until the first sample');
  assert.match(css, /\.system-pct \{ min-width: 4ch;[^}]*font-variant-numeric: tabular-nums;/, 'the pill keeps its width from 0% to 100%');
  assert.match(css, /\.system-ring \.ring \{ position: absolute; inset: 0; width: 100%; height: 100%; transform: rotate\(-90deg\); \}/, 'a ring that fills clockwise from the top');
  assert.match(css, /:root\[data-kai\] \.brand, :root\[data-theme="old"\] \.brand \{ flex-wrap: wrap; \}/, 'a large Kai pushes the meters under the name instead of cutting them');
  assert.match(css, /\.brand-meters \.system-ring \{ width: 26px; height: 26px; \}/, 'large enough to read in the sidebar');
  assert.match(css, /\.island-leading \.system-ring \{ width: 24px; height: 24px; \}/, 'the same size as the plan usage rings of the pill');
  assert.match(css, /\.island-head \.system-ring \{ width: 28px; height: 28px; \}/, 'and of the open island');
});

test('a message to an agent that is busy is queued and one to a free agent is typed now', async () => {
  const { holdsMessages, queueFull, queueMessage, queueable, queued } = await import('../js/queue.js');
  for (const state of ['working', 'paused']) assert.equal(holdsMessages(agent({ state })), true, state);
  for (const state of ['idle', 'done']) assert.equal(holdsMessages(agent({ state })), false, state);
  assert.equal(holdsMessages(agent({ state: 'idle', starting: true })), true, 'a launch that has not reported yet is busy');
  for (const state of ['exited', 'lost']) assert.equal(queueable(agent({ state })), false, state);
  assert.equal(queueable(agent({ kind: 'terminal', state: 'working' })), false, 'a shell has no turns to wait for');
  assert.deepEqual(queueMessage(agent({ id: 7, state: 'working' }), '  then add tests \n'), { type: 'enqueue', agent: 7, text: 'then add tests', now: false });
  assert.deepEqual(queueMessage(agent({ id: 7, state: 'done' }), 'go on'), { type: 'enqueue', agent: 7, text: 'go on', now: true });
  assert.equal(queueMessage(agent({ state: 'working' }), '  \n '), null, 'nothing to say');
  assert.equal(queueMessage(agent({ state: 'working' }), 'x'.repeat(4001)), null, 'too long for the core');
  const full = agent({ state: 'working', queue: Array.from({ length: 20 }, (_, id) => ({ id: id + 1, text: 'm', atMs: 1 })) });
  assert.equal(queueFull(full), true);
  assert.equal(queueMessage(full, 'one more'), null, 'the queue is bounded');
  assert.equal(queueMessage({ ...full, state: 'idle' }, 'now').now, true, 'a free agent takes it directly even with a full queue');
  assert.deepEqual(queued(agent({})), [], 'an agent from an older core has no queue');
});

test('the queue limits and messages are the ones of the core, and the window speaks the protocol of the phone', async () => {
  const { MAX_QUEUED, MAX_QUEUED_CHARS } = await import('../js/queue.js');
  const core = rust('src/queue.rs');
  assert.equal(MAX_QUEUED, Number(core.match(/pub const MAX_QUEUED: usize = (\d+);/)[1]));
  assert.equal(MAX_QUEUED_CHARS, Number(core.match(/pub const MAX_QUEUED_CHARS: usize = ([\d_]+);/)[1].replaceAll('_', '')));
  const protocol = rust('src/pwa/protocol.rs');
  for (const name of ['Enqueue', 'QueueEdit', 'QueueMove', 'QueueRemove', 'QueueSendNow']) assert.match(protocol, new RegExp(`\n    ${name} \{`), name);
  const source = readFileSync(join(REPO, 'desktop/ui/js/queue.js'), 'utf8');
  assert.match(source, /type: 'enqueue'/, 'the window still queues for a fix of failing checks');
  assert.match(protocol, /pub queue: Vec<Queued>,/, 'the agents carry their queue');
});

test('the board cards say how many messages wait for an agent', async () => {
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /t\('\{count\} queued', \{ count: queue\.length \}\)/, 'a card says how many wait');
  assert.match(board, /agent\.test, agent\.subagents, agent\.queue,/, 'a card is redrawn when its queue changes');
  assert.match(board, /const queue = queueable\(agent\) \? queued\(agent\) : \[\];/, 'an agent that is gone does not claim queued messages');
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['{count} queued'], '{count} na fila');
});

test('a mute lasts an hour, until 8:00 or until it is lifted', async () => {
  const { MUTE_HOUR_MS, muteUntil } = await import('../js/mute.js');
  const at = (day, hour, minute = 0) => new Date(2026, 11, day, hour, minute).getTime();
  assert.equal(muteUntil('hour', at(5, 10)), at(5, 11));
  assert.equal(MUTE_HOUR_MS, 3_600_000);
  assert.equal(muteUntil('tomorrow', at(5, 23, 30)), at(6, 8), 'at night it lasts until the next morning');
  assert.equal(muteUntil('tomorrow', at(5, 2)), at(5, 8), 'before 8:00 the morning is still today');
  assert.equal(muteUntil('tomorrow', at(5, 8)), at(6, 8), 'at 8:00 sharp the next morning is tomorrow');
  assert.equal(muteUntil('always', at(5, 10)), null);
});

test('the window decides a mute like the core: questions always alert and a rule only counts until it ends', async () => {
  const { DESKTOP_CHANNEL, PHONE_CHANNEL, alertFires } = await import('../js/mute.js');
  const core = rust('src/mute.rs');
  assert.match(core, /alert\.state != AgentState::Done && alert\.cause == Cause::Agent/, 'only a finished agent, or failing checks, can be muted');
  const done = { id: 1, project: 'dev/app', state: 'done' };
  const asking = { ...done, state: 'paused' };
  const rules = (...list) => list.map(([kind, value, until]) => ({ target: { kind, value }, ...(until ? { until } : {}) }));
  assert.equal(alertFires([], done, DESKTOP_CHANNEL, NOW), true);
  assert.equal(alertFires(rules(['agent', 1]), done, DESKTOP_CHANNEL, NOW), false);
  assert.equal(alertFires(rules(['agent', 2]), done, DESKTOP_CHANNEL, NOW), true);
  assert.equal(alertFires(rules(['project', 'dev/app']), done, PHONE_CHANNEL, NOW), false);
  assert.equal(alertFires(rules(['project', 'dev/other']), done, PHONE_CHANNEL, NOW), true);
  assert.equal(alertFires(rules(['channel', 'phone']), done, PHONE_CHANNEL, NOW), false);
  assert.equal(alertFires(rules(['channel', 'phone']), done, DESKTOP_CHANNEL, NOW), true);
  assert.equal(alertFires(rules(['agent', 1], ['project', 'dev/app'], ['channel', 'desktop'], ['channel', 'phone']), asking, DESKTOP_CHANNEL, NOW), true, 'a question is never muted');
  const checks = { ...done, cause: { checks: 7 } };
  assert.equal(alertFires([], checks, DESKTOP_CHANNEL, NOW), true);
  assert.equal(alertFires(rules(['agent', 1]), checks, DESKTOP_CHANNEL, NOW), false, 'failing checks are news: the agent mute silences them');
  assert.equal(alertFires(rules(['project', 'dev/app']), checks, DESKTOP_CHANNEL, NOW), false, 'the project mute too');
  assert.equal(alertFires(rules(['channel', 'desktop']), checks, DESKTOP_CHANNEL, NOW), false, 'and the channel mute');
  assert.equal(alertFires(rules(['channel', 'phone']), checks, DESKTOP_CHANNEL, NOW), true);
  assert.equal(alertFires(rules(['agent', 1]), { ...asking, cause: { checks: 7 } }, DESKTOP_CHANNEL, NOW), false, 'whatever the state it carries, the cause decides');
  const hour = rules(['agent', 1, NOW + 1000]);
  assert.equal(alertFires(hour, done, DESKTOP_CHANNEL, NOW + 999), false);
  assert.equal(alertFires(hour, done, DESKTOP_CHANNEL, NOW + 1000), true, 'it ends at the stated millisecond');
});

test('an agent shows the mute that lasts longer, the project one included, with the time left', async () => {
  const { agentMute, muteLeft, muteNote, muteSignature } = await import('../js/mute.js');
  const mute = { id: 3, project: 'dev/app' };
  const rule = (kind, value, until) => ({ target: { kind, value }, ...(until ? { until } : {}) });
  assert.equal(agentMute([], mute, NOW), null);
  assert.equal(agentMute([rule('agent', 9)], mute, NOW), null);
  assert.equal(agentMute([rule('agent', 3, NOW - 1)], mute, NOW), null, 'an ended mute is gone');
  assert.deepEqual(agentMute([rule('agent', 3, NOW + 5000)], mute, NOW).scope, 'agent');
  assert.equal(agentMute([rule('agent', 3, NOW + 5000), rule('project', 'dev/app')], mute, NOW).scope, 'project', 'always outlasts an hour');
  assert.equal(agentMute([rule('agent', 3, NOW + 9000), rule('project', 'dev/app', NOW + 5000)], mute, NOW).scope, 'agent');
  assert.equal(muteLeft(rule('agent', 3), NOW), 'until you unmute it');
  assert.equal(muteLeft(rule('agent', 3, NOW + 125_000), NOW), '2m05s left');
  assert.equal(muteNote({ rule: rule('agent', 3), scope: 'agent' }, NOW), 'Alerts muted · until you unmute it');
  assert.equal(muteNote({ rule: rule('project', 'p', NOW + 60_000), scope: 'project' }, NOW), 'Alerts muted for the project · 1m00s left');
  assert.equal(muteSignature([], mute, NOW), '');
  assert.notEqual(muteSignature([rule('agent', 3)], mute, NOW), muteSignature([rule('agent', 3, NOW + 5000)], mute, NOW));
});

test('the menu offers the three durations, or only the way back when the target is already muted', async () => {
  const { agentTarget, muteChoices, muteMessage, projectTarget } = await import('../js/mute.js');
  const target = agentTarget({ id: 3 });
  assert.deepEqual(muteChoices(target, [], NOW).map((entry) => entry.choice), ['hour', 'tomorrow', 'always']);
  const muted = [{ target }];
  assert.deepEqual(muteChoices(target, muted, NOW), [{ text: 'Unmute alerts', choice: null }]);
  assert.deepEqual(muteChoices(projectTarget('dev/app'), muted, NOW).length, 3, 'another target is not muted');
  assert.deepEqual(muteMessage(target, 'hour', NOW), { type: 'mute', target: { kind: 'agent', value: 3 }, until: NOW + 3_600_000 });
  assert.deepEqual(muteMessage(projectTarget('dev/app'), 'always', NOW), { type: 'mute', target: { kind: 'project', value: 'dev/app' }, until: null });
  assert.deepEqual(muteMessage(target, null, NOW), { type: 'unmute', target: { kind: 'agent', value: 3 } });
});

test('an alert carries its project and the title does not count what a mute silenced', async () => {
  const { detectAlerts, windowTitle } = await import('../js/alerts.js');
  const { quietHere } = await import('../js/mute.js');
  const { alerts } = detectAlerts(new Map([[1, 'working']]), [agent({ id: 1, state: 'done', project: 'dev/app' })], null, NOW, new Map());
  assert.equal(alerts[0].project, 'dev/app');
  const agents = [agent({ id: 1, state: 'done', project: 'dev/app' }), agent({ id: 2, state: 'done', project: 'dev/web' }), agent({ id: 3, state: 'paused', project: 'dev/app' })];
  const rules = [{ target: { kind: 'project', value: 'dev/app' } }];
  assert.equal(windowTitle(agents, (one) => quietHere(rules, one, NOW)), '‖1 ✔1 · Octo', 'the question still counts');
  assert.equal(windowTitle(agents, (one) => quietHere([{ target: { kind: 'channel', value: 'desktop' } }], one, NOW)), '‖1 · Octo');
  assert.equal(windowTitle(agents), '‖1 ✔2 · Octo');
});

test('the menus of the card, the row, the tab, the sidebar and the project header mute alerts through the protocol', async () => {
  const source = (file) => readFileSync(join(REPO, 'desktop/ui/js', file), 'utf8');
  const menu = source('mutemenu.js');
  assert.match(menu, /export const canMute = \(\) => !activeDevice\(\);/, 'another computer keeps its own rules');
  assert.match(source('sidebar.js'), /\.\.\.agentMuteItems\(agent\)/);
  assert.match(source('tabs.js'), /\.\.\.\(findAgent\(id\) \? agentMuteItems\(findAgent\(id\)\) : \[\]\)/);
  assert.match(source('board.js'), /oncontextmenu: \(event\) => openAgentMuteMenu\(event, agent\)/);
  assert.match(source('board.js'), /muteSignature\(rulesOf\(state\.overview\), agent, now\(\)\)\]\);/, 'a card is redrawn when its mute changes');
  assert.match(source('list.js'), /oncontextmenu: \(event\) => openAgentMuteMenu\(event, agent\)/);
  assert.match(source('list.js'), /openProjectMuteMenu\(event, group\.project\)/, 'the project header offers it too');
  assert.match(source('tabs.js'), /findAgent\(id\) \? muteFlag\(rulesOf\(state\.overview\), findAgent\(id\), now\(\)\) : null,/, 'the tab of a muted agent shows the bell too');
  assert.match(source('tabs.js'), /agent\.starting, muteSignature\(rulesOf\(state\.overview\), agent, now\(\)\)\] : null/, 'and is redrawn when the mute changes');
  assert.match(source('main.js'), /remote: Boolean\(REMOTE\)/, 'alerts of another computer are told apart');
  assert.match(source('island.js'), /muteFlag\(rulesOf\(view\.overview\), agent, now\(\)\)/, 'the island shows the bell');
  assert.match(source('main.js'), /alertFires\(rules, alert, DESKTOP_CHANNEL, now\(\), outside\)/, 'a muted agent raises no toast');
  assert.match(source('pair.js'), /muteMessage\(PHONE_TARGET, muted \? null : 'always', now\(\)\)/, 'the pairing panel mutes the phone push');
  assert.match(source('mute.js'), /import \{ ICON_BELL_OFF \} from '\.\/icons\.js';/, 'the indicator is the existing bell-off icon');
  const core = rust('src/pwa/protocol.rs');
  assert.match(core, /Mute \{\n\s+target: Target,/);
  assert.match(core, /Unmute \{\n\s+target: Target,/);
  assert.match(core, /pub mutes: Vec<Rule>,/, 'the overview carries the rules');
  assert.match(rust('src/pwa/bridge.rs'), /pub const VERSION: u32 = \d+;/);
});

const planEntry = (kind, used, resetsAt = NOW + 3_600_000, extra = {}) => ({ kind, windows: [{ label: '5h', used, resetsAt }], credits: null, problem: null, ...extra });

test('an agent warns once the plan of its kind passes the threshold, with the peak of the windows that have not reset', async () => {
  const { DEFAULT_WARN, planUsed, planWarning, warnPercent, warningText } = await import('../js/handoff.js');
  const claude = agent({ id: 3, kind: 'claude', state: 'working' });
  const usage = [planEntry('claude', 86), planEntry('codex', 10)];
  assert.deepEqual(planWarning(claude, usage, 80, NOW), { kind: 'claude', used: 86 });
  assert.equal(warningText(planWarning(claude, usage, 80, NOW)), 'claude plan at 86%');
  assert.equal(planWarning(claude, usage, 87, NOW), null, 'under the threshold there is no warning');
  assert.deepEqual(planWarning(claude, [planEntry('claude', 80)], 80, NOW), { kind: 'claude', used: 80 }, 'the threshold itself warns');
  assert.equal(planWarning(agent({ kind: 'codex' }), usage, 80, NOW), null, 'each agent follows its own kind');
  assert.equal(planWarning(agent({ kind: 'terminal' }), [planEntry('terminal', 99)], 80, NOW), null, 'a terminal has no plan');
  assert.equal(planWarning(agent({ kind: 'claude', state: 'exited' }), usage, 80, NOW), null, 'a stopped agent is not warned');
  assert.equal(planWarning(claude, null, 80, NOW), null, 'no usage yet');
  const both = { kind: 'claude', windows: [{ used: 40, resetsAt: NOW + 5 }, { used: 91, resetsAt: NOW + 5 }, { used: 99, resetsAt: NOW - 5 }] };
  assert.equal(planUsed(both, NOW), 91, 'a window that already reset is stale');
  assert.equal(planUsed({ kind: 'claude', windows: [] }, NOW), null);
  assert.equal(planUsed(undefined, NOW), null);
  assert.equal(warnPercent({ planWarn: 65 }), 65);
  assert.equal(warnPercent({ planWarn: 0 }), DEFAULT_WARN);
  assert.equal(warnPercent(null), DEFAULT_WARN, 'an older hub sends none');
});

test('the agents to continue in are the ranking of the core, so the menu and the backend never disagree', async () => {
  const { handoffChoices } = await import('../js/handoff.js');
  const claude = agent({ kind: 'claude' });
  const overview = { handoff: { claude: [{ kind: 'kimi', used: 10 }, { kind: 'codex', used: 40 }, { kind: 'opencode', used: null }, { kind: 'qwen' }], codex: [] } };
  assert.deepEqual(handoffChoices(claude, overview), [{ kind: 'kimi', used: 10 }, { kind: 'codex', used: 40 }, { kind: 'opencode', used: null }, { kind: 'qwen', used: null }], 'a kind without a usage entry is offered when the core offers it');
  assert.deepEqual(handoffChoices(agent({ kind: 'codex' }), overview), [], 'nothing with room means no items');
  assert.deepEqual(handoffChoices(agent({ kind: 'kimi' }), overview), [], 'a kind the core did not rank has none');
  assert.deepEqual(handoffChoices(claude, null), [], 'an older hub sends no ranking');
  assert.deepEqual(handoffChoices(claude, {}), []);
  assert.deepEqual(handoffChoices(agent({ kind: 'terminal' }), { handoff: { terminal: [{ kind: 'codex', used: null }] } }), [], 'a terminal cannot be continued');
});

test('an agent that already has a live continuation shows no warning and offers no second continuation', async () => {
  const { handoffChoices, handoffSignature, liveContinuation, planWarning } = await import('../js/handoff.js');
  const old = agent({ id: 3, kind: 'claude', state: 'working', continuedIn: 8 });
  const overview = { handoff: { claude: [{ kind: 'codex', used: 10 }] } };
  const usage = [planEntry('claude', 90)];
  const running = [old, agent({ id: 8, kind: 'codex', state: 'working' })];
  const stopped = [old, agent({ id: 8, kind: 'codex', state: 'exited' })];
  assert.equal(liveContinuation(old, running), true);
  assert.equal(liveContinuation(old, stopped), false, 'a stopped continuation does not count');
  assert.equal(liveContinuation(old, [old]), false, 'nor one that was removed');
  assert.equal(liveContinuation(agent({ id: 3 }), running), false);
  assert.equal(planWarning(old, usage, 80, NOW, running), null);
  assert.deepEqual(planWarning(old, usage, 80, NOW, stopped), { kind: 'claude', used: 90 });
  assert.deepEqual(planWarning(old, usage, 80, NOW), { kind: 'claude', used: 90 }, 'without the agents nothing is known');
  assert.deepEqual(handoffChoices(old, overview, running), []);
  assert.equal(handoffChoices(old, overview, stopped).length, 1);
  assert.notDeepEqual(handoffSignature(old, usage, 80, NOW, running), handoffSignature(old, usage, 80, NOW, stopped), 'a card is redrawn when its continuation stops');
});

test('the plan threshold typed in the settings stays between 1 and 100 and shows what was kept', async () => {
  const { clampWarn, DEFAULT_WARN } = await import('../js/handoff.js');
  assert.equal(clampWarn('0'), 1);
  assert.equal(clampWarn('-5'), 1);
  assert.equal(clampWarn('1'), 1);
  assert.equal(clampWarn('65'), 65);
  assert.equal(clampWarn('99.6'), 100);
  assert.equal(clampWarn('250'), 100);
  assert.equal(clampWarn(''), DEFAULT_WARN, 'blank goes back to the default');
  assert.equal(clampWarn('abc'), DEFAULT_WARN);
  assert.equal(clampWarn('  '), DEFAULT_WARN);
});

test('the menu names the agent and its usage and sends the continue message of the protocol', async () => {
  const { choiceText, continueMessage, continuedNotes, handoffSignature } = await import('../js/handoff.js');
  assert.equal(choiceText({ kind: 'codex', used: 39.6 }), 'Continue in codex · 40% used');
  assert.equal(choiceText({ kind: 'qwen', used: null }), 'Continue in qwen');
  assert.deepEqual(continueMessage(agent({ id: 7 }), 'codex'), { type: 'continue', agent: 7, kind: 'codex' });
  assert.deepEqual(continuedNotes(agent({ continuedIn: 9 })), ['Continued in #9']);
  assert.deepEqual(continuedNotes(agent({ continuedFrom: 4 })), ['Continued from #4']);
  assert.deepEqual(continuedNotes(agent({ continuedFrom: 0, continuedIn: 2 })), ['Continued in #2', 'Continued from #0']);
  assert.deepEqual(continuedNotes(agent({})), []);
  const claude = agent({ kind: 'claude', state: 'working' });
  assert.notDeepEqual(handoffSignature(claude, [planEntry('claude', 86)], 80, NOW), handoffSignature(claude, [planEntry('claude', 10)], 80, NOW), 'a card is redrawn when the warning appears');
});

test('the plan warning stays off the card, the row and the tab, and the way to continue is in the menus', () => {
  const source = (file) => readFileSync(join(REPO, 'desktop/ui/js', file), 'utf8');
  for (const file of ['board.js', 'list.js', 'tabs.js']) assert.doesNotMatch(source(file), /planFlag|planSignature/, `${file} shows no plan badge`);
  assert.match(source('board.js'), /tokenFlag\(agent\),\n\s+continuedNotes\(agent\)\.length/, 'the card shows both ends of a handoff');
  assert.match(source('board.js'), /agent\.continuedIn, agent\.continuedFrom, prSignature\(agent\)/, 'and is redrawn when they change');
  assert.match(source('tabs.js'), /\.\.\.\(findAgent\(id\) \? handoffItems\(findAgent\(id\)\) : \[\]\)/, 'the tab menu offers it');
  assert.match(source('sidebar.js'), /\.\.\.handoffItems\(agent\)/);
  assert.match(source('mutemenu.js'), /\[\.\.\.agentMuteItems\(agent\), \.\.\.handoffItems\(agent\), \.\.\.prItems\(agent\)\]/, 'the card and the row menus offer it');
  assert.match(source('island.js'), /planChip\(warning, \{ short: true \}\)/, 'the island shows the warning');
  assert.match(source('handoffmenu.js'), /export const canContinue = \(\) => !activeDevice\(\);/, 'another computer keeps its own usage');
  assert.match(source('main.js'), /case 'usage':\n\s+state\.usage = message\.entries;\n\s+state\.usageAt = Date\.now\(\);\n\s+render\(\);/, 'a new usage redraws the warnings');
  const settings = source('settings.js');
  assert.match(settings, /save\(\{ plan_warn_percent: clampWarn\(value\) \}\)/, 'the threshold is a setting');
  assert.match(settings, /save\(\{ plan_auto_continue: on \}\)/, 'and so is the automatic handoff');
});

test('the core and the window rank the agents to continue in the same way', async () => {
  const { DEFAULT_WARN } = await import('../js/handoff.js');
  assert.match(rust('src/config.rs'), new RegExp(`DEFAULT_PLAN_WARN_PERCENT: u8 = ${DEFAULT_WARN};`));
  const core = rust('src/pwa/protocol.rs');
  assert.match(core, /Continue \{\n\s+agent: AgentId,\n\s+#\[serde\(default\)\]\n\s+kind: Option<AgentKind>,/, 'the phone can ask for it too');
  assert.match(core, /pub plan_warn: u8,/, 'the overview carries the threshold');
  assert.match(core, /pub handoff: BTreeMap<AgentKind, Vec<HandoffView>>,/, 'and the ranking of who can take over');
  assert.match(readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8'), /\.card > \.plan-flag \{[^}]*text-overflow: ellipsis;/, 'the chip fits the card in any language');
});

const withPr = (pr, overrides) => agent({ branch: 'octo/fix', changes: { files: 2, insertions: 3, deletions: 1 }, pr, ...overrides });
const PR = { number: 42, url: 'https://github.com/acme/app/pull/42', state: 'open', checks: null, failing: [] };

test('a pull request can be opened from an agent in a worktree with work on its branch, and only once', async () => {
  const { canOpenPr, defaultFiles, hasWork, hasPr, openPrMessage, reviewedPrMessage } = await import('../js/pr.js');
  assert.equal(canOpenPr(withPr(undefined)), true);
  assert.equal(canOpenPr(withPr(null)), true, 'the hub sends null before there is one');
  assert.equal(canOpenPr(withPr(PR)), false, 'it already has one');
  const continued = withPr(undefined, { id: 3, continuedIn: 8 });
  assert.equal(canOpenPr(continued, [continued, agent({ id: 8, state: 'working' })]), false, 'the live continuation opens it');
  assert.equal(canOpenPr(continued, [continued, agent({ id: 8, state: 'exited' })]), true, 'a stopped continuation does not count');
  assert.equal(canOpenPr(agent({ branch: null, changes: { files: 2 } })), false, 'not in a worktree');
  assert.equal(canOpenPr(agent({ branch: 'octo/fix', changes: { files: 0 } })), false, 'nothing on the branch');
  assert.equal(canOpenPr(agent({ branch: 'octo/fix' })), false, 'changes not read yet');
  assert.equal(hasWork(null), false);
  assert.equal(hasPr(withPr(PR)), true);
  assert.deepEqual(openPrMessage(agent({ id: 7 })), { type: 'openPr', agent: 7 });
  assert.deepEqual(openPrMessage(agent({ id: 7 }), 'Fix it'), { type: 'openPr', agent: 7, commit: 'Fix it' });
  const files = [{ path: 'a.rs', untracked: false, sensitive: false }, { path: 'notes.txt', untracked: true, sensitive: false }, { path: '.env', untracked: true, sensitive: true }];
  assert.deepEqual(defaultFiles(files), ['a.rs', 'notes.txt'], 'a secret-looking file is never checked by default');
  assert.deepEqual(reviewedPrMessage(agent({ id: 7 }), { title: 'T', body: 'B', commit: 'C', files: ['a.rs'] }), { type: 'openPr', agent: 7, title: 'T', body: 'B', files: ['a.rs'], commit: 'C' });
  assert.deepEqual(reviewedPrMessage(agent({ id: 7 }), { title: 'T', body: 'B', commit: 'C', files: [] }), { type: 'openPr', agent: 7, title: 'T', body: 'B', files: [] }, 'nothing checked, nothing to commit');
});

test('the pull request shows its checks as pending, passing, failing, merged or closed', async () => {
  const { prSignature, prTitle, prTone } = await import('../js/pr.js');
  assert.equal(prTone(null), null);
  assert.equal(prTone(PR), 'none', 'no checks reported');
  assert.equal(prTone({ ...PR, checks: 'pending' }), 'wait');
  assert.equal(prTone({ ...PR, checks: 'passing' }), 'pass');
  assert.equal(prTone({ ...PR, checks: 'failing' }), 'fail');
  assert.equal(prTone({ ...PR, state: 'merged', checks: 'failing' }), 'merged', 'a merged pull request is done, whatever its checks said');
  assert.equal(prTone({ ...PR, state: 'closed' }), 'closed');
  assert.equal(prTitle(PR), 'Pull request #42');
  assert.equal(prTitle({ ...PR, checks: 'failing', failing: ['build', 'lint'] }), 'Pull request #42 · checks failing: build, lint');
  assert.equal(prTitle({ ...PR, checks: 'failing' }), 'Pull request #42 · checks failing');
  assert.equal(prTitle({ ...PR, checks: 'pending' }), 'Pull request #42 · checks running');
  assert.equal(prTitle({ ...PR, state: 'merged' }), 'Pull request #42 · merged');
  assert.equal(prSignature(agent({})), null);
  assert.notDeepEqual(prSignature(withPr(PR)), prSignature(withPr({ ...PR, checks: 'failing' })), 'a card is redrawn when the checks change');
});

test('failing checks alert once per failing state and ask the agent to fix them through the queue', async () => {
  const { checksAlert, checksNotice, detectChecksAlerts, failingSignature, fixMessage, fixText } = await import('../js/pr.js');
  const failing = (names) => withPr({ ...PR, checks: 'failing', failing: names }, { state: 'idle' });
  const passing = withPr({ ...PR, checks: 'passing' }, { state: 'idle' });
  let seen = detectChecksAlerts(new Map(), [passing]);
  assert.deepEqual(seen.alerts, [], 'nothing fails');
  seen = detectChecksAlerts(seen.signatures, [failing(['build'])]);
  assert.equal(seen.alerts.length, 1, 'the checks start failing');
  seen = detectChecksAlerts(seen.signatures, [failing(['build'])]);
  assert.deepEqual(seen.alerts, [], 'the next polls of the same failure are quiet');
  seen = detectChecksAlerts(seen.signatures, [failing(['build', 'lint'])]);
  assert.equal(seen.alerts.length, 1, 'another failure is news');
  seen = detectChecksAlerts(seen.signatures, [passing]);
  seen = detectChecksAlerts(seen.signatures, [failing(['build'])]);
  assert.equal(seen.alerts.length, 1, 'failing again after passing alerts again');
  assert.deepEqual(detectChecksAlerts(new Map(), [failing(['build'])]).alerts, [], 'what already fails when the window opens is not news');
  assert.deepEqual(detectChecksAlerts(new Map([[1, '']]), [withPr({ ...PR, state: 'merged', checks: 'failing', failing: ['x'] })]).alerts, [], 'a merged pull request alerts nobody');
  assert.deepEqual(detectChecksAlerts(new Map([[1, '']]), [{ ...failing(['x']), kind: 'terminal' }]).alerts, [], 'a terminal is not asked to fix anything');
  assert.equal(failingSignature(passing), '');
  assert.equal(failingSignature(failing([])), 'failing');

  const one = failing(['build', 'lint']);
  assert.deepEqual(checksAlert(one), { id: 1, name: 'physics-merge', kind: 'claude', state: 'done', cause: { checks: 42 }, session: 'default', project: undefined, cwd: undefined, activity: 'Checks failing on pull request #42' }, 'news, not a question: it never says the agent is waiting, and the mute rules can silence it');
  assert.equal(checksNotice(one), 'physics-merge: checks failing on PR #42 · build, lint');
  assert.equal(fixText(one), 'The checks of pull request #42 are failing: build, lint. Look at why they fail, fix it and push the fix to the same branch.');
  assert.deepEqual(fixMessage(one), { type: 'enqueue', agent: 1, text: fixText(one), now: true }, 'an idle agent gets it at once');
  assert.equal(fixMessage({ ...one, state: 'working' }).now, false, 'a working agent gets it after its turn');
  assert.equal(fixMessage({ ...one, state: 'exited' }), null, 'a stopped agent cannot');
  assert.equal(fixMessage(agent({})), null);
});

test('an alert already given for a failing state is remembered, so a restart does not give it again', async () => {
  const { detectChecksAlerts } = await import('../js/pr.js');
  const failing = (names, alerted) => withPr({ ...PR, checks: 'failing', failing: names, ...(alerted === undefined ? {} : { alerted }) }, { state: 'idle' });
  const unknown = withPr({ ...PR, checks: null }, { state: 'idle' });
  let seen = detectChecksAlerts(new Map(), [unknown]);
  seen = detectChecksAlerts(seen.signatures, [failing(['build'], 'build')]);
  assert.deepEqual(seen.alerts, [], 'the app restarted: the hub had already told you about this failure');
  seen = detectChecksAlerts(seen.signatures, [failing(['build', 'lint'], 'build')]);
  assert.equal(seen.alerts.length, 1, 'a different failure is news');
  assert.deepEqual(seen.remember, [{ agent: 1, signature: 'build\nlint' }], 'and is remembered on the agent');
  seen = detectChecksAlerts(seen.signatures, [failing(['build', 'lint'], 'build')], seen.remembered);
  assert.deepEqual([seen.alerts, seen.remember], [[], []], 'the stale view of the agent does not repeat it or the message');
  const passing = withPr({ ...PR, checks: 'passing', alerted: 'build\nlint' }, { state: 'idle' });
  seen = detectChecksAlerts(seen.signatures, [passing], seen.remembered);
  assert.deepEqual(seen.remember, [{ agent: 1, signature: '' }], 'passing forgets it');
  seen = detectChecksAlerts(seen.signatures, [passing], seen.remembered);
  assert.deepEqual(seen.remember, [], 'once');
  seen = detectChecksAlerts(seen.signatures, [failing(['build', 'lint'], 'build\nlint')], seen.remembered);
  assert.equal(seen.alerts.length, 1, 'failing again after passing alerts even while the view is a step behind');
  const fresh = detectChecksAlerts(new Map([[1, '']]), [failing(['x'], 'x')]);
  assert.deepEqual([fresh.alerts, fresh.remember], [[], []]);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /for \(const item of failing\.remember\) send\(\{ type: 'prAlerted', agent: item\.agent, signature: item\.signature \}\);/);
  assert.match(main, /detectChecksAlerts\(alerting\.checks, agents, alerting\.remembered\)/);
  const core = rust('src/pwa/protocol.rs');
  assert.match(core, /PrAlerted \{\n\s+agent: AgentId,\n\s+signature: String,/);
  assert.match(core, /pub alerted: Option<String>,/);
});

test('the pull request is on the card, the tab, the menus, the /pr command and the alerts, and the core speaks the same protocol', async () => {
  const source = (file) => readFileSync(join(REPO, 'desktop/ui/js', file), 'utf8');
  assert.match(source('board.js'), /prFlag\(agent\),\n\s+text,\n/, 'the card shows it');
  assert.match(source('board.js'), /agent\.continuedFrom, prSignature\(agent\)/, 'and is redrawn when it changes');
  assert.match(source('tabs.js'), /findAgent\(id\) \? prFlag\(findAgent\(id\), true\) : null,/, 'the tab shows it');
  assert.match(source('tabs.js'), /\.\.\.\(findAgent\(id\) \? prItems\(findAgent\(id\)\) : \[\]\)/, 'the tab menu offers it');
  assert.match(source('sidebar.js'), /\.\.\.prItems\(agent\)/);
  assert.match(source('prmenu.js'), /export const canPr = \(\) => !activeDevice\(\);/, 'another computer opens its own');
  assert.match(source('prmenu.js'), /invoke\('open_link', \{ url \}\)/, 'the link opens through the existing path');
  assert.match(source('commands.js'), /\['\/pr', t\('Open a pull request from the agent branch'\)\]/);
  assert.match(source('commands.js'), /case 'pr':\n\s+agentCommand\(openPullRequest\);/);
  assert.match(source('main.js'), /case 'prPreview':\n\s+askPrPreview\(message\);/, 'what would be published is shown first');
  assert.doesNotMatch(source('main.js'), /prOffer/, 'a pick already merged the work here, so it does not offer a pull request of it');
  assert.doesNotMatch(rust('src/pwa/actions.rs'), /PrOffer/);
  assert.match(source('main.js'), /label: t\('Ask the agent to fix'\), run: \(\) => askToFix\(agent\)/);
  assert.match(source('main.js'), /alertFires\(rules, checksAlert\(agent\), DESKTOP_CHANNEL, now\(\), outside\)/, 'a muted agent raises no toast for its checks either');
  const core = rust('src/pwa/protocol.rs');
  assert.match(core, /OpenPr \{\n\s+agent: AgentId,\n\s+#\[serde\(default\)\]\n\s+commit: Option<String>,/);
  assert.match(core, /PrPreview \{\n\s+agent: AgentId,\n\s+message: String,\n\s+title: String,\n\s+body: String,\n\s+files: Vec<PendingFile>,/);
  assert.doesNotMatch(core, /PrOffer/);
  assert.match(core, /pub pr: Option<PrView>,/);
});

test('the pull request is reviewed in a dialog with the files, the title and the description, and the fix request uses the queue of the app', async () => {
  const menu = readFileSync(join(REPO, 'desktop/ui/js/prmenu.js'), 'utf8');
  assert.match(menu, /export function askPrPreview\(message\)/);
  assert.match(menu, /value: message\.title,/, 'the title starts as the one the hub proposed and can be edited');
  assert.match(menu, /body\.value = message\.body;/, 'so does the description');
  assert.match(menu, /checked: wanted\.has\(file\.path\)/, 'every file has its own checkbox, and the secret-looking ones start unchecked');
  assert.match(menu, /file\.untracked \? t\('new file'\)/, 'new files are flagged');
  assert.match(menu, /done\(reviewedPrMessage\(agent, \{ title: title\.value\.trim\(\), body: body\.value, commit: commit\.value\.trim\(\), files \}\)\);/);
  assert.doesNotMatch(menu, /offerPr|askPrCommit/);
  assert.match(menu, /const message = fixMessage\(agent\);\n\s+if \(!message\) return toast/);
  const toast = readFileSync(join(REPO, 'desktop/ui/js/toast.js'), 'utf8');
  assert.match(toast, /onclick: \(\) => \{ dismiss\(node\); action\.run\(\); \}/, 'the toast offers its action once');
});

test('the pull request texts read in Portuguese and the hub notices of the flow are translated', async () => {
  const { translate, translateHub } = await import('../js/i18n.js');
  assert.equal(translate('pt-BR', 'Ask the agent to fix'), 'Pedir ao agente para corrigir');
  assert.equal(translate('pt-BR', 'Pull request #{number} · checks failing: {names}', { number: 3, names: 'build' }), 'Pull request #3 · checks falhando: build');
  assert.equal(translateHub('pt-BR', 'pull request #42 opened for octo/fix'), 'pull request #42 aberto para octo/fix');
  assert.equal(translateHub('pt-BR', 'octo/fix already has pull request #42'), 'octo/fix já tem o pull request #42');
  assert.equal(translate('pt-BR', 'Files to commit'), 'Arquivos a commitar');
  assert.equal(translate('pt-BR', 'new file'), 'arquivo novo');
  assert.equal(translateHub('pt-BR', 'the pull request needs a title'), 'o pull request precisa de um título');
  assert.equal(translateHub('pt-BR', 'could not open a pull request: 501 files have changes that are not committed; commit them in the agent folder first'), 'não foi possível abrir o pull request: 501 arquivos têm mudanças não commitadas; commite-as na pasta do agente primeiro');
  assert.match(translateHub('pt-BR', 'the GitHub CLI is not logged in; run `gh auth login` in a terminal'), /gh auth login/);
  assert.match(translateHub('pt-BR', 'the GitHub CLI (gh) is not installed; install it from https://cli.github.com and run `gh auth login`'), /não está instalado/);
});

test('a view can be saved only with a filter or a sort and is told apart from one that was changed since', async () => {
  const { emptyFilter, parseFilter } = await import('../js/filter.js');
  const { canSaveView, sameSetup, viewStatus } = await import('../js/views.js');
  const views = [
    { id: 1, name: 'Waiting', filter: 'is:waiting', sort: 'waiting' },
    { id: 2, name: 'Codex', filter: 'agent:codex', sort: 'manual' },
  ];
  assert.equal(canSaveView(emptyFilter(), 'manual'), false);
  assert.equal(canSaveView(emptyFilter(), 'name'), true);
  assert.equal(canSaveView(parseFilter('is:done'), 'manual'), true);
  assert.deepEqual(viewStatus(views, null, emptyFilter(), 'manual'), { view: null, modified: false });
  assert.deepEqual(viewStatus(views, 1, parseFilter('is:needs'), 'waiting'), { view: views[0], modified: false }, 'the same filter written another way is the same view');
  assert.deepEqual(viewStatus(views, 1, parseFilter('is:waiting agent:claude'), 'waiting'), { view: views[0], modified: true });
  assert.deepEqual(viewStatus(views, 1, parseFilter('is:waiting'), 'name'), { view: views[0], modified: true }, 'a new sort modifies it too');
  assert.deepEqual(viewStatus(views, null, parseFilter('agent:codex'), 'manual'), { view: views[1], modified: false }, 'a filter typed by hand that equals a view highlights it');
  assert.deepEqual(viewStatus(views, 9, parseFilter('agent:codex'), 'manual'), { view: views[1], modified: false }, 'a deleted view falls back to the one that matches');
  assert.deepEqual(viewStatus(views, 1, emptyFilter(), 'manual'), { view: null, modified: false }, 'clearing everything leaves no view');
  assert.ok(sameSetup({ filter: 'agent:codex', sort: 'nope' }, parseFilter('agent:codex'), 'manual'), 'an unknown sort counts as manual');
});

test('the count of a view is the number of agents of the session that match it, computed in one pass', async () => {
  const { viewCounts } = await import('../js/views.js');
  const { filterAgents, parseFilter } = await import('../js/filter.js');
  const list = [
    agent({ id: 1, kind: 'claude', state: 'paused' }),
    agent({ id: 2, kind: 'codex', state: 'paused', race: 7, branch: 'a' }),
    agent({ id: 3, kind: 'codex', state: 'working', race: 7, branch: 'b' }),
    agent({ id: 4, kind: 'claude', state: 'done' }),
  ];
  const views = [
    { id: 10, name: 'Waiting', filter: 'is:waiting', sort: 'manual' },
    { id: 11, name: 'Codex', filter: 'agent:codex', sort: 'name' },
    { id: 12, name: 'Races', filter: 'race:open', sort: 'manual' },
    { id: 13, name: 'Hot', filter: 'usage:>50%', sort: 'manual' },
    { id: 14, name: 'Nothing', filter: 'project:nope', sort: 'manual' },
  ];
  const usage = [{ kind: 'claude', windows: [{ used: 70 }] }];
  const counts = viewCounts(views, list, usage, list);
  assert.deepEqual([...counts], [[10, 2], [11, 2], [12, 2], [13, 2], [14, 0]]);
  for (const view of views) assert.equal(counts.get(view.id), filterAgents(list, parseFilter(view.filter), usage, list).length, view.name);
  assert.deepEqual([...viewCounts([], list)], []);
});

test('applying a view sets the filter and sort of the session and editing it afterwards shows it as modified', async () => {
  const { state, applyViewSetup, currentFilter, currentSort, currentView, setFilter, setSort, visible } = await import('../js/state.js');
  const { emptyFilter, formatFilter, parseFilter } = await import('../js/filter.js');
  state.session = 'default';
  state.overview = {
    agents: [agent({ id: 1, name: 'b', state: 'paused' }), agent({ id: 2, name: 'a', state: 'paused' }), agent({ id: 3, name: 'c', state: 'working' })],
    views: [{ id: 5, name: 'Waiting', filter: 'is:waiting', sort: 'name' }],
  };
  setFilter(emptyFilter());
  setSort('manual');
  assert.deepEqual(currentView(), { view: null, modified: false });
  applyViewSetup(state.overview.views[0]);
  assert.equal(formatFilter(currentFilter()), 'is:waiting');
  assert.equal(currentSort(), 'name');
  assert.deepEqual(visible().map((a) => a.id), [2, 1]);
  assert.deepEqual(currentView(), { view: state.overview.views[0], modified: false });
  setFilter(parseFilter('is:waiting agent:claude'));
  assert.deepEqual(currentView(), { view: state.overview.views[0], modified: true });
  setFilter(parseFilter('is:waiting'));
  assert.equal(currentView().modified, false, 'editing it back makes it the saved one again');
  setFilter(emptyFilter());
  setSort('manual');
  assert.deepEqual(currentView(), { view: null, modified: false });
  assert.equal(state.appliedViews.default, undefined, 'clearing forgets which view was applied');
  state.overview = { agents: [] };
});

test('the messages that change the saved views carry what the core expects', async () => {
  const { canMoveView, deleteMessage, moveMessage, renameMessage, saveMessage, updateMessage, viewsOf } = await import('../js/views.js');
  const { parseFilter } = await import('../js/filter.js');
  const filter = parseFilter('agent:codex is:needs "login bug"');
  assert.deepEqual(saveMessage('Codex', filter, 'name'), { type: 'saveView', name: 'Codex', filter: 'is:waiting agent:codex "login bug"', sort: 'name' });
  assert.deepEqual(updateMessage(3, filter, 'manual'), { type: 'updateView', id: 3, filter: 'is:waiting agent:codex "login bug"', sort: 'manual' });
  assert.deepEqual(renameMessage(3, 'x'), { type: 'renameView', id: 3, name: 'x' });
  assert.deepEqual(moveMessage(3, -1), { type: 'moveView', id: 3, by: -1 });
  assert.deepEqual(deleteMessage(3), { type: 'deleteView', id: 3 });
  const views = [{ id: 1 }, { id: 2 }, { id: 3 }];
  assert.deepEqual([canMoveView(views, 1, -1), canMoveView(views, 1, 1), canMoveView(views, 3, 1), canMoveView(views, 3, -1), canMoveView(views, 9, 1)], [false, true, false, true, false]);
  assert.deepEqual(viewsOf(null), []);
  assert.deepEqual(viewsOf({ agents: [] }), [], 'an older core sends no views');
  assert.deepEqual(viewsOf({ views }), views);
});

test('the saved views have their place in the sidebar and the filter bar and the limits match the core', async () => {
  const { MAX_VIEWS, MAX_VIEW_NAME } = await import('../js/views.js');
  const core = rust('src/views.rs');
  assert.equal(Number(/pub const MAX_VIEWS: usize = (\d+);/.exec(core)[1]), MAX_VIEWS);
  assert.equal(Number(/pub const MAX_NAME_CHARS: usize = (\d+);/.exec(core)[1]), MAX_VIEW_NAME);
  const sorts = /pub const SORTS: \[&str; \d+\] = \[([^\]]+)\]/.exec(core)[1].replaceAll('"', '').split(', ');
  assert.deepEqual(sorts, (await import('../js/format.js')).SORTS);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  for (const id of ['views-section', 'saved-views', 'view-save', 'view-update']) assert.match(html, new RegExp(`id="${id}"`), id);
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /renderViews\(\);\n\s*renderTrash\(\);\n\s*renderUsage\(\);/, 'the sidebar redraws the views with everything else');
  assert.match(sidebar, /onclick: \(\) => chooseView\(view\)/, 'a click applies the view');
  assert.match(sidebar, /oncontextmenu: \(event\) => openViewMenu\(event, view\)/, 'a right click opens the menu');
});

test('every message of the saved views has a pt-BR text and the new words are translated', async () => {
  const { PT, translateHub } = await import('../js/i18n.js');
  const messages = [...rust('src/views.rs').matchAll(/^const (?!LOCK_FILE)[A-Z_]+: &str = "([^"]+)";$/gm)].map((found) => found[1]);
  assert.ok(messages.length >= 8, 'the messages of the core were found');
  for (const message of messages) assert.notEqual(translateHub('pt-BR', message), message, message);
  assert.match(translateHub('pt-BR', 'could not keep the saved views: disk full'), /disk full/);
  for (const text of ['Views', 'Save view', 'Update view', 'view name', 'Rename the view', 'Delete the view {name}?', 'Changed since it was saved']) assert.ok(Object.hasOwn(PT, text), text);
});

test('the shared vectors give the same answer in the UI matcher and in the core matcher', async () => {
  const { filterContext, focusFacts, matchesFilter, parseFilter } = await import('../js/filter.js');
  const vectors = JSON.parse(rust('tests/focus-vectors.json'));
  assert.ok(vectors.cases.length >= 20);
  const agents = vectors.agents.map((entry) => ({ id: entry.id, ...entry.agent }));
  const contexts = new Map(vectors.agents.map((entry) => {
    const { racing, usage } = entry.context;
    const agent = entry.agent;
    return [entry.id, { racing: new Set(racing ? [agent.race] : []), usage: new Map(usage === null ? [] : [[agent.kind, usage]]) }];
  }));
  for (const entry of vectors.agents) {
    const agent = agents.find((one) => one.id === entry.id);
    assert.deepEqual(focusFacts(agent, contexts.get(entry.id)), entry.alert.facts, `the facts of ${entry.id}`);
  }
  for (const found of vectors.cases) {
    const filter = parseFilter(found.filter);
    const matched = agents.filter((agent) => matchesFilter(agent, filter, contexts.get(agent.id))).map((agent) => agent.id);
    assert.deepEqual(matched, found.matches, `filter "${found.filter}"`);
  }
  assert.ok(filterContext([], []).racing instanceof Set);
});

const focusOverview = (focus, views = []) => ({ focus, views });

test('a focus follows its filter or its view, ends on time and means nothing when its view is gone', async () => {
  const { focusScope, inFocus, outsideFocus } = await import('../js/focus.js');
  const mine = agent({ id: 1, project: 'dev/app', state: 'done' });
  const other = agent({ id: 2, project: 'dev/other', state: 'done' });
  const filter = { on: { kind: 'filter', value: 'project:dev/app' } };
  const scope = focusScope(focusOverview(filter), [mine, other], [], NOW);
  assert.equal(inFocus(scope, mine), true);
  assert.equal(inFocus(scope, other), false);
  assert.equal(outsideFocus(scope, other), true);
  assert.equal(outsideFocus(null, other), false, 'without a focus nothing is outside');
  assert.equal(focusScope(focusOverview(null), [mine], [], NOW), null);
  assert.equal(focusScope(null, [mine], [], NOW), null);
  assert.equal(focusScope(focusOverview({ ...filter, until: NOW + 1000 }), [mine], [], NOW + 999) !== null, true);
  assert.equal(focusScope(focusOverview({ ...filter, until: NOW + 1000 }), [mine], [], NOW + 1000), null, 'it ends at the stated millisecond');
  const view = { on: { kind: 'view', value: 5 } };
  const views = [{ id: 5, name: 'Work', filter: 'project:dev/other', sort: 'manual' }];
  const followed = focusScope(focusOverview(view, views), [mine, other], [], NOW);
  assert.equal(followed.text, 'project:dev/other');
  assert.equal(inFocus(followed, other), true, 'the later edits of the view count');
  assert.equal(focusScope(focusOverview(view, []), [mine], [], NOW), null, 'a deleted view is no focus');
});

test('focus is turned on from the current filter or the applied view, with the durations of a mute', async () => {
  const { clearFocusMessage, focusChoices, focusMessage, focusTarget } = await import('../js/focus.js');
  const { emptyFilter, parseFilter } = await import('../js/filter.js');
  assert.equal(focusTarget(emptyFilter(), { view: null, modified: false }), null, 'nothing to focus on without a filter');
  assert.deepEqual(focusTarget(parseFilter('is:done project:app'), { view: null, modified: false }), { kind: 'filter', value: 'is:done project:app' });
  assert.deepEqual(focusTarget(parseFilter('is:done'), { view: { id: 4 }, modified: false }), { kind: 'view', value: 4 }, 'an applied view is followed by id');
  assert.deepEqual(focusTarget(parseFilter('is:done'), { view: { id: 4 }, modified: true }), { kind: 'filter', value: 'is:done' }, 'an edited view is just a filter');
  assert.deepEqual(focusChoices().map((entry) => entry.choice), ['hour', 'tomorrow', 'always']);
  const target = { kind: 'filter', value: 'is:done' };
  assert.deepEqual(focusMessage(target, 'hour', NOW), { type: 'setFocus', on: target, until: NOW + 3_600_000 });
  assert.deepEqual(focusMessage(target, 'always', NOW), { type: 'setFocus', on: target, until: null });
  assert.deepEqual(clearFocusMessage(), { type: 'clearFocus' });
});

test('outside the focus a finished agent raises no toast and no count in the title, while a question still does', async () => {
  const { alertFires, quietHere } = await import('../js/mute.js');
  const { windowTitle } = await import('../js/alerts.js');
  const { focusScope, outsideFocus } = await import('../js/focus.js');
  const inside = agent({ id: 1, project: 'dev/app', state: 'done' });
  const outside = agent({ id: 2, project: 'dev/other', state: 'done' });
  const asking = agent({ id: 3, project: 'dev/other', state: 'paused' });
  const agents = [inside, outside, asking];
  const scope = focusScope(focusOverview({ on: { kind: 'filter', value: 'project:dev/app' } }), agents, [], NOW);
  const byId = new Map(agents.map((one) => [one.id, one]));
  const away = (alert) => outsideFocus(scope, byId.get(alert.id));
  const alert = (one, extra = {}) => ({ id: one.id, state: one.state, project: one.project, ...extra });
  assert.equal(alertFires([], alert(inside), 'desktop', NOW, away), true);
  assert.equal(alertFires([], alert(outside), 'desktop', NOW, away), false);
  assert.equal(alertFires([], alert(asking), 'desktop', NOW, away), true, 'a question always comes');
  assert.equal(alertFires([], alert(outside, { cause: { checks: 4 } }), 'desktop', NOW, away), false, 'failing checks outside the focus stay quiet');
  assert.equal(alertFires([], alert(inside, { cause: { checks: 4 } }), 'desktop', NOW, away), true);
  assert.equal(alertFires([], alert(outside), 'desktop', NOW), true, 'no focus, no change');
  const quiet = (one) => quietHere([], one, NOW) || outsideFocus(scope, one);
  assert.equal(windowTitle(agents, quiet), '‖1 ✔1 · Octo');
  assert.equal(windowTitle(agents), '‖1 ✔2 · Octo');
});

test('the alerts sent to the core carry the facts the core needs to apply the focus', () => {
  const main = rust('desktop/ui/js/main.js');
  assert.match(main, /const facts = \(alert\) => \(\{ \.\.\.alert, facts: focusFacts\(byId\.get\(alert\.id\) \|\| alert, context\) \}\);/);
  assert.match(main, /outsideFocus\(scope, agent\)\);/, 'the title leaves out what the focus silences');
  const core = rust('desktop/src/alerts.rs');
  assert.match(core, /pub facts: Facts,/);
  assert.match(core, /mutes\.deliver\(hub\.store\(\)\.home\(\), &everything, Channel::Desktop, remote, now_ms\(\)\)/);
  const notify = rust('src/notify.rs');
  for (const field of ['worktree: bool', 'diff: bool', 'test_failed: bool', 'race_open: bool', 'usage: Option<u32>']) assert.ok(notify.includes(`pub ${field},`), field);
});

test('the filter bar has a Focus toggle that shows its state and tells how many agents are inside', async () => {
  const { focusNote } = await import('../js/focus.js');
  const { PT } = await import('../js/i18n.js');
  const html = rust('desktop/ui/index.html');
  assert.match(html, /<button id="focus-toggle" class="filter" type="button" aria-pressed="false" hidden><\/button>/);
  const bar = rust('desktop/ui/js/filterbar.js');
  assert.match(bar, /button\.setAttribute\('aria-pressed', String\(Boolean\(scope\)\)\);/, 'the button shows on and off');
  assert.match(bar, /button\.disabled = !scope && \(!isFiltered\(filter\) \|\| searching\);/, 'it needs a filter to capture, and a text search is not one the core can follow');
  assert.match(bar, /button\.title = focusNote\(scope, agents\(\), now\(\)\)/);
  assert.match(bar, /renderViewButtons\(filter\);\n\s*renderFocus\(filter\);/, 'it is redrawn with the bar');
  const menu = rust('desktop/ui/js/focusmenu.js');
  assert.match(menu, /export const canFocus = \(\) => !activeDevice\(\);/, 'another computer keeps its own focus');
  assert.match(menu, /send\(clearFocusMessage\(\)\)/);
  const agents = [agent({ id: 1, project: 'dev/app' }), agent({ id: 2, project: 'dev/other' }), agent({ id: 3, project: 'dev/app' })];
  const { focusScope } = await import('../js/focus.js');
  const scope = focusScope(focusOverview({ on: { kind: 'filter', value: 'project:dev/app' }, until: NOW + 125_000 }), agents, [], NOW);
  const note = focusNote(scope, agents, NOW).split('\n');
  assert.equal(note[1], '2 of 3 agents in the focus');
  assert.equal(note[2], 'project:dev/app');
  assert.equal(note[3], '2m05s left');
  assert.equal(focusNote(focusScope(focusOverview({ on: { kind: 'filter', value: 'is:done' } }), agents, [], NOW), agents, NOW).split('\n').pop(), 'until you turn it off');
  for (const text of ['Focus', 'Focus for 1 hour', 'Focus until tomorrow 8:00', 'Focus until I turn it off', 'until you turn it off', 'Focus on · only these agents alert you, questions always do', '{inside} of {total} agents in the focus', 'Focus on this filter: only its agents alert you, questions always do', 'Set a filter to focus on it']) {
    assert.ok(Object.hasOwn(PT, text), text);
  }
});

test('the island shows a Focus pill with the count in its tooltip, and the core speaks setFocus and clearFocus', async () => {
  const { translateHub } = await import('../js/i18n.js');
  const island = rust('desktop/ui/js/island.js');
  assert.match(island, /focusScope\(view\.overview, agents, view\.usage, now\(\)\)/);
  assert.match(island, /h\('span', \{ class: 'island-focus', title: focus\.title \}, svg\(ICON_EYE\), t\('Focus'\)\)/);
  assert.match(island, /\[focusPill\(focus\), \.\.\.chips\(counts\)\]/, 'both the pill and the head carry it');
  assert.match(rust('desktop/ui/styles.css'), /\.island-focus \{/);
  const protocol = rust('src/pwa/protocol.rs');
  assert.match(protocol, /SetFocus \{\n\s+on: FocusOn,/);
  assert.match(protocol, /ClearFocus,/);
  assert.match(protocol, /pub focus: Option<Focus>,/, 'the overview carries the focus');
  const messages = [...rust('src/mute.rs').matchAll(/^const (FOCUS_[A-Z_]+): &str = "([^"]+)";$/gm)].map((found) => found[2]);
  assert.equal(messages.length, 3);
  for (const message of messages) assert.notEqual(translateHub('pt-BR', message), message, message);
});

const routineForm = (over = {}) => ({
  name: 'Nightly', folder: '/work/app', agent: 'claude', instruction: 'Update the dependencies', kind: 'daily', time: '09:00', days: [1, 2, 3], hours: 6, missed: 'skip', ...over,
});

test('the routine editor refuses what the core would refuse, and says which field is wrong', async () => {
  const { MAX_ROUTINE_INSTRUCTION, MAX_ROUTINE_NAME, MAX_ROUTINES, validateForm } = await import('../js/routines.js');
  assert.equal(validateForm(routineForm()), null);
  const field = (over, routines, editing) => (validateForm(routineForm(over), routines, editing) || {}).field;
  assert.equal(field({ name: '  ' }), 'name');
  assert.equal(field({ name: 'x'.repeat(MAX_ROUTINE_NAME + 1) }), 'name');
  assert.equal(field({ name: 'x'.repeat(MAX_ROUTINE_NAME) }), undefined);
  assert.equal(field({ folder: '' }), 'folder');
  assert.equal(field({ agent: '' }), 'agent');
  assert.equal(field({ instruction: ' ' }), 'instruction');
  assert.equal(field({ instruction: 'x'.repeat(MAX_ROUTINE_INSTRUCTION + 1) }), 'instruction');
  assert.equal(field({ kind: 'daily', time: '25:00' }), 'time');
  assert.equal(field({ kind: 'daily', time: '' }), 'time');
  assert.equal(field({ kind: 'weekdays', days: [] }), 'days');
  assert.equal(field({ kind: 'weekdays', days: [0] }), undefined);
  for (const hours of [0, 25, 1.5, 'x', '']) assert.equal(field({ kind: 'every', hours }), 'hours', String(hours));
  for (const hours of [1, 24, '12']) assert.equal(field({ kind: 'every', hours }), undefined, String(hours));
  const existing = [{ id: 3, name: 'nightly' }];
  assert.equal(field({}, existing, null), 'name', 'names are unique without regard to case');
  assert.equal(field({}, existing, 3), undefined, 'a routine may keep its own name');
  const full = Array.from({ length: MAX_ROUTINES }, (_, id) => ({ id, name: `r${id}` }));
  assert.equal(field({ name: 'one more' }, full, null), 'name');
  assert.equal(field({ name: 'r1' }, full, 1), undefined, 'editing is allowed at the limit');
});

test('the routine editor builds the messages the core reads and loads a saved routine back', async () => {
  const { deleteRoutineMessage, draftOf, formOf, runRoutineMessage, saveRoutineMessage, toggleRoutineMessage, updateRoutineMessage } = await import('../js/routines.js');
  assert.deepEqual(saveRoutineMessage(routineForm({ name: ' Nightly ', instruction: ' go ' })), {
    type: 'saveRoutine', routine: { name: 'Nightly', folder: '/work/app', agent: 'claude', instruction: 'go', schedule: { kind: 'daily', at: 540 }, missed: 'skip' },
  });
  assert.deepEqual(draftOf(routineForm({ kind: 'weekdays', days: [3, 1, 3], time: '07:30', missed: 'runOnOpen' })).schedule, { kind: 'weekdays', days: [1, 3], at: 450 });
  assert.deepEqual(draftOf(routineForm({ kind: 'every', hours: '4' })).schedule, { kind: 'every', hours: 4 });
  assert.equal(updateRoutineMessage(7, routineForm()).id, 7);
  assert.equal(updateRoutineMessage(7, routineForm()).type, 'updateRoutine');
  assert.deepEqual(deleteRoutineMessage(7), { type: 'deleteRoutine', id: 7 });
  assert.deepEqual(toggleRoutineMessage(7, false), { type: 'toggleRoutine', id: 7, enabled: false });
  assert.deepEqual(runRoutineMessage(7), { type: 'runRoutine', id: 7 });
  const routine = { id: 1, name: 'Nightly', folder: '/w', agent: 'codex', instruction: 'go', schedule: { kind: 'weekdays', days: [1, 5], at: 75 }, missed: 'runOnOpen' };
  assert.deepEqual(formOf(routine), { name: 'Nightly', folder: '/w', agent: 'codex', instruction: 'go', kind: 'weekdays', time: '01:15', days: [1, 5], hours: 6, missed: 'runOnOpen' });
});

test('the routine list shows when it runs next and how the last run went', async () => {
  const { lastResultText, nextRunText, resultTone, scheduleText } = await import('../js/routines.js');
  const at = (day, hour, minute = 0) => new Date(2026, 11, day, hour, minute).getTime();
  const now = at(5, 10);
  const routine = (over) => ({ enabled: true, nextDue: null, history: [], ...over });
  assert.equal(nextRunText(routine({ nextDue: at(5, 23, 5) }), now), 'Today at 23:05');
  assert.equal(nextRunText(routine({ nextDue: at(6, 9) }), now), 'Tomorrow at 09:00');
  assert.match(nextRunText(routine({ nextDue: at(8, 9) }), now), / at 09:00$/);
  assert.equal(nextRunText(routine({ nextDue: at(5, 9) }), now), 'Starting soon');
  assert.equal(nextRunText(routine({ enabled: false, nextDue: at(6, 9) }), now), 'Off');
  assert.equal(nextRunText(routine({ nextDue: null }), now), 'Off');
  assert.equal(lastResultText(routine({}), now), 'Never ran');
  assert.equal(lastResultText(routine({ history: [{ at: at(5, 8), agent: 4, result: 'testsFailed' }] }), now), 'Tests failed · Today at 08:00');
  assert.equal(scheduleText({ kind: 'daily', at: 540 }), 'Every day at 09:00');
  assert.equal(scheduleText({ kind: 'every', hours: 1 }), 'Every hour');
  assert.equal(scheduleText({ kind: 'every', hours: 6 }), 'Every 6 hours');
  assert.equal(scheduleText({ kind: 'weekdays', days: [0, 3, 1], at: 75 }), 'Mon, Wed, Sun at 01:15');
  assert.deepEqual(['testsFailed', 'failed', 'passed', 'done', 'running', 'skippedRunning'].map((result) => resultTone(result)), ['bad', 'bad', 'good', 'good', 'busy', 'quiet']);
  assert.equal(resultTone('running', true), 'waiting');
});

test('the routine list reads the short summary of the overview and says when a run waits for you', async () => {
  const { fieldToFocus, lastResultText, resultText, routinesOf, summaryStamp, waitingForYou } = await import('../js/routines.js');
  const at = (hour) => new Date(2026, 11, 5, hour).getTime();
  const summary = { id: 1, name: 'Nightly', agent: 'claude', enabled: true, schedule: { kind: 'daily', at: 540 }, nextDue: at(23), last: { at: at(8), agent: 4, result: 'testsFailed' }, running: false };
  assert.equal(lastResultText(summary, at(10)), 'Tests failed · Today at 08:00');
  assert.equal(lastResultText({ ...summary, last: null }, at(10)), 'Never ran');
  assert.equal(lastResultText({ ...summary, last: { at: at(8), agent: 4, result: 'running' } }, at(10)), 'Running · Today at 08:00');
  assert.equal(lastResultText({ ...summary, last: { at: at(8), agent: 4, result: 'running' } }, at(10), true), 'Waiting for you · Today at 08:00');
  assert.equal(resultText('running', true), 'Waiting for you');
  assert.equal(resultText('failed', true), 'Failed');
  const run = { at: at(8), agent: 4, result: 'running' };
  assert.equal(waitingForYou(run, { state: 'paused' }), true);
  assert.equal(waitingForYou(run, { state: 'working' }), false);
  assert.equal(waitingForYou(run, null), false, 'an agent that is gone is not waiting');
  assert.equal(waitingForYou({ ...run, result: 'failed' }, { state: 'paused' }), false, 'only a run in progress waits');
  assert.notEqual(summaryStamp(summary), summaryStamp({ ...summary, last: { ...summary.last, result: 'passed' } }));
  assert.notEqual(summaryStamp(summary), summaryStamp({ ...summary, running: true }));
  assert.equal(summaryStamp(summary), summaryStamp({ ...summary, name: 'Renamed' }), 'a rename does not change the history');
  assert.deepEqual(routinesOf({ routines: [summary] }), [summary]);
  const first = { focused: false, focus() { this.focused = true; } };
  const group = { querySelector: (selector) => (selector === 'button' ? first : null) };
  const input = { querySelector: () => null };
  const dialog = { querySelector: (selector) => ({ '[data-field="days"]': group, '[data-field="name"]': input }[selector] || null) };
  assert.equal(fieldToFocus(dialog, 'days'), first, 'the group of weekdays focuses its first day');
  assert.equal(fieldToFocus(dialog, 'name'), input, 'a plain control is focused itself');
  assert.equal(fieldToFocus(dialog, 'nothing'), null);
});

test('the routine editor focuses the first weekday when no day is chosen and the list fetches a routine only when it needs it', async () => {
  const { validateForm } = await import('../js/routines.js');
  assert.deepEqual(validateForm({ name: 'a', folder: '/w', agent: 'claude', instruction: 'go', kind: 'weekdays', time: '09:00', days: [], hours: 6, missed: 'skip' }), { field: 'days', message: 'Choose at least one day' });
});

const profileForm = (over = {}) => ({ name: 'Reviewer', agent: 'claude', model: 'claude-opus-5-5', effort: 'high', instructions: 'Review the diff', ...over });

test('the profile editor refuses what the core would refuse, and says which field is wrong', async () => {
  const { MAX_PROFILE_INSTRUCTIONS, MAX_PROFILE_NAME, MAX_PROFILES, validateForm } = await import('../js/profiles.js');
  assert.equal(validateForm(profileForm()), null);
  const field = (over, profiles, editing) => (validateForm(profileForm(over), profiles, editing) || {}).field;
  assert.equal(field({ name: '  ' }), 'name');
  assert.equal(field({ name: 'x'.repeat(MAX_PROFILE_NAME + 1) }), 'name');
  assert.equal(field({ name: 'é'.repeat(MAX_PROFILE_NAME) }), undefined, 'the limit counts characters');
  assert.equal(field({ name: 'a,b' }), 'name');
  assert.equal(field({ agent: '' }), 'agent');
  assert.equal(field({ instructions: '' }), undefined, 'a profile may only choose a model and an effort');
  assert.equal(field({ instructions: 'x'.repeat(MAX_PROFILE_INSTRUCTIONS + 1) }), 'instructions');
  assert.equal(field({ instructions: 'x'.repeat(MAX_PROFILE_INSTRUCTIONS) }), undefined);
  const existing = [{ id: 3, name: 'Code Reviewer' }];
  assert.equal(field({ name: 'code reviewer' }, existing, null), 'name', 'names are unique without regard to case');
  assert.equal(field({ name: 'code-reviewer' }, existing, null), 'name', 'and by the handle a race types');
  assert.equal(field({ name: 'Code Reviewer' }, existing, 3), undefined, 'a profile may keep its own name');
  const full = Array.from({ length: MAX_PROFILES }, (_, id) => ({ id, name: `p${id}` }));
  assert.equal(field({ name: 'one more' }, full, null), 'name');
  assert.equal(field({ name: 'p1' }, full, 1), undefined, 'editing is allowed at the limit');
  assert.equal(validateForm(profileForm({ name: '' })).message, 'Give the profile a name');
});

test('the profile editor builds the messages the core reads, leaves the effort out where the agent has none and loads a saved profile back', async () => {
  const { deleteProfileMessage, draftOf, formOf, profileKinds, profileMessage, saveProfileMessage, takesEffort, updateProfileMessage } = await import('../js/profiles.js');
  assert.deepEqual(saveProfileMessage(profileForm({ name: ' Reviewer ', instructions: ' go ' })), {
    type: 'saveProfile', profile: { name: 'Reviewer', agent: 'claude', model: 'claude-opus-5-5', effort: 'high', instructions: 'go' },
  });
  assert.deepEqual(draftOf(profileForm({ model: '', effort: '' })), { name: 'Reviewer', agent: 'claude', model: null, effort: null, instructions: 'Review the diff' });
  assert.equal(draftOf(profileForm({ agent: 'kilo', effort: 'high' })).effort, null, 'an agent without an effort setting never carries one');
  assert.equal(updateProfileMessage(7, profileForm()).type, 'updateProfile');
  assert.equal(updateProfileMessage(7, profileForm()).id, 7);
  assert.deepEqual(deleteProfileMessage(7), { type: 'deleteProfile', id: 7 });
  assert.deepEqual(profileMessage(7), { type: 'profile', id: 7 });
  assert.deepEqual(formOf({ id: 1, name: 'Tests', agent: 'codex', model: null, effort: null, instructions: 'Only tests' }), { name: 'Tests', agent: 'codex', model: '', effort: '', instructions: 'Only tests' });
  assert.deepEqual(profileKinds(['claude', 'terminal', 'codex']), ['claude', 'codex'], 'a terminal has no profile');
  assert.deepEqual(profileKinds(undefined), []);
  const launch = rust('src/launch.rs');
  const rustKinds = [...launch.match(/pub fn takes_effort\(kind: AgentKind\) -> bool \{\n    matches!\(kind, ([^)]*)\)/)[1].matchAll(/AgentKind::(\w+)/g)].map((match) => match[1].toLowerCase());
  for (const kind of ['claude', 'codex', 'kilo', 'opencode', 'antigravity', 'grok', 'qwen', 'kimi', 'pi', 'cursor', 'kiro', 'terminal']) assert.equal(takesEffort(kind), rustKinds.includes(kind), kind);
});

test('the profile list is read from the short summary of the overview and says what each profile sets', async () => {
  const { profileHandle, profileLine, profilesOf } = await import('../js/profiles.js');
  const reviewer = { id: 1, name: 'Reviewer', agent: 'claude', model: 'claude-opus-5-5', effort: 'high', hasInstructions: true };
  const tests = { id: 2, name: 'Tests', agent: 'codex', model: null, effort: null, hasInstructions: false };
  const kilo = { id: 3, name: 'Docs', agent: 'kilo', model: 'x/y', effort: null, hasInstructions: true };
  assert.deepEqual(profilesOf({ profiles: [reviewer, null] }), [reviewer], 'a hole in the list is ignored');
  assert.deepEqual(profilesOf({}), []);
  assert.deepEqual(profilesOf(null), []);
  assert.equal(profileLine(reviewer), 'claude-opus-5-5 · high · With instructions');
  assert.equal(profileLine(tests), 'Default model · Default effort · No instructions');
  assert.equal(profileLine(kilo), 'x/y · With instructions', 'no effort is shown for an agent without one');
  assert.equal(profileHandle('  Code   Reviewer '), 'code-reviewer');
  const view = readFileSync(join(REPO, 'desktop/ui/js/profilesview.js'), 'utf8');
  assert.match(view, /send\(profileMessage\(profile\.id\)\)/, 'the instructions are fetched only to edit');
  assert.match(view, /export function onProfile\(profile\) \{\n  if \(!profile \|\| profile\.id === undefined\) return;/, 'a reply without a profile is ignored');
  assert.match(view, /takesEffort\(form\.agent\) \? field\(t\('Effort'\)/, 'the effort is only offered where the agent takes one');
  assert.match(view, /askModelsOf\(form\.agent\)/, 'the models of the chosen agent are asked for');
});

test('choosing a profile pre-fills the agent, model and effort of the task box and the start carries only a profile that fits the agent', async () => {
  const { prefillOf, profileFor } = await import('../js/profiles.js');
  const { applyProfile, currentProfile, currentWho, setWho, state } = await import('../js/state.js');
  const reviewer = { id: 1, name: 'Reviewer', agent: 'claude', model: 'claude-opus-5-5', effort: 'high', hasInstructions: true };
  const tests = { id: 2, name: 'Tests', agent: 'codex', model: null, effort: null, hasInstructions: true };
  assert.deepEqual(prefillOf(reviewer), { kind: 'claude', model: 'claude-opus-5-5', effort: 'high' });
  assert.deepEqual(prefillOf({ ...reviewer, agent: 'kilo' }), { kind: 'kilo', model: 'claude-opus-5-5', effort: null });
  assert.equal(profileFor([reviewer, tests], 1, 'claude'), reviewer);
  assert.equal(profileFor([reviewer, tests], 1, 'codex'), null, 'a profile of another agent is not used');
  assert.equal(profileFor([reviewer], 9, 'claude'), null);
  state.overview = { kinds: ['claude', 'codex', 'terminal'], profiles: [reviewer, tests], agents: [] };
  state.model.claude = 'my-model';
  state.effort.claude = 'low';
  applyProfile(reviewer);
  assert.equal(currentWho(), 'claude');
  assert.equal(state.model.claude, 'claude-opus-5-5');
  assert.equal(state.effort.claude, 'high');
  assert.equal(currentProfile(), reviewer);
  setWho('codex');
  assert.equal(currentProfile(), null, 'another agent leaves the profile aside');
  setWho('claude');
  assert.equal(currentProfile(), reviewer, 'and coming back brings it again');
  applyProfile(reviewer);
  assert.equal(state.model.claude, 'claude-opus-5-5', 'picking the same profile again keeps the saved defaults');
  applyProfile(tests);
  assert.deepEqual([state.model.claude, state.effort.claude], ['my-model', 'low'], 'moving to a profile of another agent gives the first one its own choices back');
  assert.equal(currentWho(), 'codex');
  assert.equal(state.model.codex, undefined, 'a profile without a model starts with the default one');
  assert.equal(state.effort.codex, undefined);
  assert.equal(state.profile, 2);
  state.overview = { kinds: ['claude', 'codex'], profiles: [reviewer], agents: [] };
  assert.equal(currentProfile(), null, 'a deleted profile is no longer used');
  applyProfile(null);
  assert.equal(state.profile, null);
  assert.deepEqual(state.held, {}, 'nothing is held without a profile');
  applyProfile(reviewer);
  assert.equal(state.model.claude, 'claude-opus-5-5');
  applyProfile(null);
  assert.deepEqual([state.model.claude, state.effort.claude], ['my-model', 'low'], 'no profile gives back what was chosen before it');
  delete state.model.claude;
  delete state.effort.claude;
  state.overview = null;
  const composer = readFileSync(join(REPO, 'desktop/ui/js/composer.js'), 'utf8');
  assert.match(composer, /profile: ai \? currentProfile\(\)\?\.id \?\? null : null,/, 'a terminal never starts with a profile');
  assert.match(composer, /button\.hidden = profiles\.length === 0;/, 'without profiles the picker is not there');
  const state_ = readFileSync(join(REPO, 'desktop/ui/js/state.js'), 'utf8');
  assert.match(state_, /const PROFILE_KEY = 'octo\.profile';/, 'the last profile is remembered by the device in use');
  assert.match(state_, /const HELD_KEY = 'octo\.profileHeld';/, 'the defaults a profile covers survive a reload');
});

test('the card of an agent opened with a profile names it, and the race and the settings know the profiles', async () => {
  const { agentTip } = await import('../js/format.js');
  assert.equal(agentTip({ name: 'one', kind: 'claude', model: 'claude-opus-5-5', profile: { id: 1, name: 'Reviewer' } }), 'one · claude · claude-opus-5-5 · @Reviewer');
  assert.equal(agentTip({ name: 'two', kind: 'claude', profile: null }), 'two · claude');
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /title: agent\.profile \? agentTip\(agent\) : null/);
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'profile':\n      onProfile\(message\);/);
  assert.match(main, /onModelsHeard\(message\.kind\);/);
  const protocol = rust('src/pwa/protocol.rs');
  for (const kind of ['SaveProfile', 'UpdateProfile', 'DeleteProfile', 'Profile']) assert.match(protocol, new RegExp(`${kind} \\{`), kind);
  const { translateHub, PT } = await import('../js/i18n.js');
  assert.equal(translateHub('pt-BR', 'usage: /race <agent,agent…|@profile…> <task>, 2 to 4 AI agents'), 'uso: /race <agente,agente…|@perfil…> <tarefa>, de 2 a 4 agentes de IA');
  assert.equal(translateHub('pt-BR', 'the profile Reviewer is for claude, not codex'), 'o perfil Reviewer é para claude, não para codex');
  assert.equal(translateHub('pt-BR', 'there is no profile called @nobody'), 'não existe um perfil chamado @nobody');
  assert.equal(translateHub('pt-BR', 'that profile no longer exists'), 'esse perfil não existe mais');
  assert.equal(translateHub('en', 'that profile no longer exists'), 'that profile no longer exists');
  for (const text of ['Profiles', 'New profile', 'No profile', 'Profile the agent starts with']) assert.ok(Object.hasOwn(PT, text), text);
});

test('a view that was just saved becomes the active one and the previous view is no longer offered for an update', async () => {
  const { SAVE_WAIT_MS, savedViewOf } = await import('../js/views.js');
  const { applyViewSetup, currentView, expectSavedView, setFilter, setSort, state } = await import('../js/state.js');
  const { emptyFilter, parseFilter } = await import('../js/filter.js');
  const waiting = { id: 1, name: 'Waiting', filter: 'is:waiting', sort: 'manual' };
  const claude = { id: 2, name: 'Claude', filter: 'agent:claude', sort: 'manual' };
  assert.equal(savedViewOf([waiting, claude], { name: 'claude', at: 1000, before: [1] }, 2000), claude);
  assert.equal(savedViewOf([waiting, claude], { name: 'claude', at: 1000, before: [1, 2] }, 2000), null, 'a view that already existed is not the new one');
  assert.equal(savedViewOf([waiting, claude], { name: 'claude', at: 1000, before: [1] }, 1000 + SAVE_WAIT_MS + 1), null, 'it stops waiting after a while');
  assert.equal(savedViewOf([waiting], { name: 'claude', at: 1000, before: [1] }, 2000), null, 'the core has not answered yet');
  assert.equal(savedViewOf([waiting, claude], null, 1), null);
  state.session = 'saving';
  state.overview = { agents: [], views: [waiting] };
  applyViewSetup(waiting);
  setFilter(parseFilter('agent:claude'));
  assert.deepEqual(currentView(), { view: waiting, modified: true }, 'before saving, the applied view is modified');
  expectSavedView('Claude');
  assert.deepEqual(currentView(), { view: waiting, modified: true }, 'until the core answers nothing changes');
  state.overview = { agents: [], views: [waiting, { ...claude, filter: 'agent:claude' }] };
  assert.deepEqual(currentView(), { view: claude, modified: false }, 'the new view is the active one');
  assert.equal(state.savingViews.saving, undefined);
  assert.deepEqual(currentView(), { view: claude, modified: false });
  const twin = { id: 3, name: 'Claude too', filter: 'agent:claude', sort: 'manual' };
  expectSavedView('Claude too');
  state.overview = { agents: [], views: [waiting, claude, twin] };
  assert.equal(currentView().view, twin, 'two views with the same setup: the saved one wins');
  setFilter(emptyFilter());
  setSort('manual');
  delete state.appliedViews.saving;
  const viewmenu = readFileSync(join(REPO, 'desktop/ui/js/viewmenu.js'), 'utf8');
  assert.match(viewmenu, /expectSavedView\(name\);\n  send\(saveMessage\(name, filter, sort\)\);/);
});

test('a routine run raises one done alert, a failed one an alert that mutes and focus cannot hide', async () => {
  const { detectRoutineAlerts, routineAlert, runsAgent } = await import('../js/routines.js');
  const { detectAlerts } = await import('../js/alerts.js');
  const { DESKTOP_CHANNEL, alertFires } = await import('../js/mute.js');
  const agent = (result, state = 'done') => ({ id: 9, name: 'nightly 2026-12-05', kind: 'claude', state, session: 'default', project: 'dev/app', cwd: '/w', activity: 'Finished', routine: result ? { id: 1, result } : undefined });
  assert.equal(runsAgent(agent('running')), true);
  assert.equal(runsAgent(agent('passed')), false);
  assert.equal(runsAgent(agent(null)), false);
  const working = detectRoutineAlerts(new Map(), [agent('running', 'working')]);
  assert.equal(working.alerts.length, 0);
  assert.equal(working.results.get(9), 'running');
  assert.equal(detectRoutineAlerts(working.results, [agent('running')]).alerts.length, 0, 'still running');
  const passed = detectRoutineAlerts(working.results, [agent('passed')]);
  assert.equal(passed.alerts.length, 1);
  assert.equal(routineAlert(passed.alerts[0]).cause, undefined);
  assert.equal(detectRoutineAlerts(passed.results, [agent('passed')]).alerts.length, 0, 'it is raised once');
  const failed = detectRoutineAlerts(working.results, [agent('testsFailed')]);
  assert.equal(failed.alerts.length, 0, 'a failure comes from the core, so the window raises none of its own');
  assert.equal(detectRoutineAlerts(working.results, [agent('failed')]).alerts.length, 0);
  const { failedRoutineAlert, failedRoutineNotice, freshRoutineFailures } = await import('../js/routines.js');
  const item = { seq: 4, id: 9, name: 'nightly 2026-12-05', kind: 'claude', session: 'default', project: 'dev/app', cwd: '/w', activity: 'the tests failed' };
  const alert = failedRoutineAlert(item, (text) => text.toUpperCase());
  assert.equal(alert.cause, 'routine');
  assert.equal(alert.state, 'done');
  assert.equal(alert.activity, 'THE TESTS FAILED');
  assert.equal(failedRoutineAlert({ ...item, activity: '' }, (text) => text).activity, 'Routine failed');
  assert.equal(failedRoutineNotice(item).text, 'nightly 2026-12-05: routine failed · alt+n opens it');
  assert.equal(failedRoutineNotice({ ...item, id: 0 }).text, 'nightly 2026-12-05: routine failed', 'a run that never got an agent has nothing to open');
  assert.equal(failedRoutineNotice(item).tone, 'error');
  const everything = [{ target: { kind: 'agent', value: 9 } }, { target: { kind: 'project', value: 'dev/app' } }, { target: { kind: 'channel', value: DESKTOP_CHANNEL } }];
  assert.equal(alertFires(everything, alert, DESKTOP_CHANNEL, 1, () => true), true, 'a failed routine is never muted');
  assert.equal(alertFires(everything, routineAlert(passed.alerts[0]), DESKTOP_CHANNEL, 1), false, 'a passing one can be');
  const overview = (...seqs) => ({ routineAlerts: seqs.map((seq) => ({ ...item, seq })) });
  const first = freshRoutineFailures(null, overview(1, 2));
  assert.deepEqual(first.fresh, [], 'what was stored before the window loaded is already seen, so a reload does not alert again');
  assert.equal(first.seen, 2);
  assert.deepEqual(freshRoutineFailures(first.seen, overview(1, 2)).fresh, [], 'each alert is shown once');
  assert.deepEqual(freshRoutineFailures(first.seen, overview(1, 2, 3)).fresh.map((one) => one.seq), [3], 'a failure after the load still alerts');
  assert.deepEqual(freshRoutineFailures(5, overview(1, 2)).fresh, [], 'a restarted core that counts from one again is not replayed');
  assert.deepEqual(freshRoutineFailures(5, overview(1, 2)).seen, 2);
  assert.deepEqual(freshRoutineFailures(null, {}), { fresh: [], seen: null }, 'nothing is seen before the first overview');
  assert.deepEqual(freshRoutineFailures(null, { routineAlerts: [] }), { fresh: [], seen: 0 });
  assert.deepEqual(freshRoutineFailures(3, { routineAlerts: [null, { ...item, seq: 4 }] }).fresh.map((one) => one.seq), [4], 'a hole in the list is ignored');
  const { readRoutineSeen, routinesOf, routineAlertsOf } = await import('../js/routines.js');
  const store = new Map([['a', '7'], ['b', ''], ['c', 'x']]);
  const fake = { getItem: (key) => (store.has(key) ? store.get(key) : null) };
  assert.equal(readRoutineSeen(fake, 'a'), 7, 'the last seen number survives a reload');
  assert.equal(readRoutineSeen(fake, 'none'), null);
  assert.equal(readRoutineSeen(fake, 'b'), null);
  assert.equal(readRoutineSeen(fake, 'c'), null);
  assert.equal(readRoutineSeen({ getItem: () => { throw new Error('blocked'); } }, 'a'), null);
  assert.deepEqual(routinesOf({ routines: [null, { id: 1 }, undefined] }), [{ id: 1 }]);
  assert.deepEqual(routineAlertsOf({ routineAlerts: [undefined] }), []);
  const generic = detectAlerts(new Map([[9, 'working']]), [agent('running')], null, 1, new Map());
  assert.equal(generic.alerts.length, 0, 'the generic finished alert waits for the routine verdict');
});

test('the routine limits, messages and words match the core and have pt-BR texts', async () => {
  const limits = await import('../js/routines.js');
  const core = rust('src/routines.rs');
  const number = (name) => Number(new RegExp(`const ${name}: (?:usize|u8|u16) = ([\\d_]+);`).exec(core)[1].replaceAll('_', ''));
  assert.equal(number('MAX_ROUTINES'), limits.MAX_ROUTINES);
  assert.equal(number('MAX_NAME_CHARS'), limits.MAX_ROUTINE_NAME);
  assert.equal(number('MAX_FOLDER_CHARS'), limits.MAX_ROUTINE_FOLDER);
  assert.equal(number('MAX_INSTRUCTION_CHARS'), limits.MAX_ROUTINE_INSTRUCTION);
  assert.equal(number('MAX_EVERY_HOURS'), limits.MAX_EVERY_HOURS);
  assert.equal(number('MAX_HISTORY'), limits.MAX_ROUTINE_HISTORY);
  assert.equal(number('KEEP_AGENTS'), limits.KEEP_ROUTINE_AGENTS);
  const { PT, translateHub } = await import('../js/i18n.js');
  const messages = [...core.matchAll(/^(?:pub )?const (?!LOCK_FILE|FILE)[A-Z_]+: &str = "([^"]+)";$/gm)].map((found) => found[1]);
  assert.ok(messages.length >= 20, 'the messages of the core were found');
  for (const message of messages) assert.notEqual(translateHub('pt-BR', message), message, message);
  assert.match(translateHub('pt-BR', 'could not keep the routines: disk full'), /disk full/);
  assert.equal(translateHub('pt-BR', 'that routine is still running'), 'essa rotina ainda está rodando', 'the specific rule comes before the generic one');
  assert.equal(translateHub('pt-BR', 'nightly is still running'), 'nightly ainda está rodando');
  assert.equal(translateHub('pt-BR', 'could not start the agent: /work/app is not inside a git repository'), 'não foi possível iniciar o agente: /work/app não está dentro de um repositório git');
  assert.equal(translateHub('pt-BR', 'could not start the agent: /work/app is not a folder'), 'não foi possível iniciar o agente: /work/app não é uma pasta');
  assert.equal(translateHub('pt-BR', 'still running after 6h'), 'ainda rodando após 6 h');
  for (const text of ['Routines', 'New routine', 'Run now', 'Never ran', 'Routine failed', 'Starting soon', 'Tests failed']) assert.ok(Object.hasOwn(PT, text), text);
});

test('the routines have their own section in the settings and the overview redraws it', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /if \(state\.active === 'settings'\) showProfiles\(\);/);
  assert.match(main, /for \(const item of ended\.alerts\)/);
  assert.match(main, /case 'bots':\n      onBots\(message\);/);
  const protocol = rust('src/pwa/protocol.rs');
  for (const kind of ['SaveRoutine', 'UpdateRoutine', 'DeleteRoutine', 'ToggleRoutine', 'RunRoutine', 'Routine']) assert.match(protocol, new RegExp(`${kind} \\{`), kind);
});

test('token counts are compact, the cache rate counts reads against everything read and the usage sort puts the biggest spender first', async () => {
  const { compactCount, cacheHitRate, freshTokens, sortAgents } = await import('../js/format.js');
  assert.deepEqual([0, 7, 999, 1_000, 1_234, 12_345, 999_499, 999_500, 1_200_000, 15_000_000, 2_500_000_000].map(compactCount), ['0', '7', '999', '1k', '1.2k', '12k', '999k', '1M', '1.2M', '15M', '2.5B']);
  assert.equal(compactCount(undefined), '0');
  assert.equal(freshTokens({ input: 10, output: 5, cacheRead: 1_000, cacheWrite: 20 }), 35, 'cache reads are not fresh tokens');
  assert.equal(cacheHitRate({ input: 10, cacheRead: 90, cacheWrite: 0 }), 90);
  assert.equal(cacheHitRate({ input: 10, cacheRead: 0, cacheWrite: 5 }), null, 'no cache reads, no rate');
  const spent = (id, input, extra) => agent({ id, tokens: input === null ? undefined : { total: { input, output: 0, cacheRead: 0, cacheWrite: 0 }, models: [], ...extra } });
  const list = [spent(1, 5), spent(2, null), spent(3, 500), spent(4, 50)];
  assert.deepEqual(sortAgents(list, 'usage').map((item) => item.id), [3, 4, 1, 2], 'an agent without data counts as zero');
});

test('an agent card says its share of the 5h window or its tokens, with the total and the model in the tip, and nothing when there is no data', async () => {
  const { tokenReading } = await import('../js/usageview.js');
  const tokens = { total: { input: 400_000, output: 800_000, cacheRead: 9_000_000, cacheWrite: 0 }, model: 'claude-opus', planShare: 12 };
  const reading = tokenReading(agent({ tokens }));
  assert.equal(reading.text, '≈12% of 5h', 'short enough for the narrowest card');
  assert.equal(reading.fresh, 1_200_000);
  assert.match(reading.tip, /1\.2M tok in total/, 'the lifetime total is in the tip, not mixed with the window');
  assert.match(reading.tip, /claude-opus/);
  assert.match(reading.tip, /in 400k · out 800k/);
  assert.match(reading.tip, /cache 9M read · 0 written/);
  assert.match(reading.tip, /Estimate/);
  const plain = tokenReading(agent({ tokens: { ...tokens, planShare: null } }));
  assert.equal(plain.text, '1.2M tok');
  assert.doesNotMatch(plain.tip, /Estimate/);
  assert.ok(reading.text.length <= 14 && plain.text.length <= 14, 'it fits a card at 1100 px');
  assert.equal(tokenReading(agent({})), null, 'qwen, pi, cursor and old cores send nothing');
  assert.equal(tokenReading(agent({ tokens: { total: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } } })), null);
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /tokenFlag\(agent\),\n/, 'the card shows it');
  assert.match(board, /prSignature\(agent\), agent\.tokens,/, 'and redraws when it changes');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/list.js'), 'utf8'), /tokenReading\(agent\)/, 'the list row carries it in its name tip');
});

test('a text filter is parsed, written back and narrows the agents once the core answered, and not before', async () => {
  const { emptyFilter, facetCounts, filterAgents, formatFilter, parseFilter, rememberTextMatches, forgetTextMatches, toggleFacet } = await import('../js/filter.js');
  const filter = parseFilter('text:"stripe webhook" is:waiting fix text: text:"stripe webhook"');
  assert.deepEqual(filter.text, ['stripe webhook']);
  assert.deepEqual(filter.words, ['fix']);
  assert.equal(formatFilter(filter), 'is:waiting text:"stripe webhook" fix');
  assert.deepEqual(parseFilter(formatFilter(filter)), filter);
  assert.deepEqual(toggleFacet(filter, 'text', 'stripe webhook').text, []);
  const list = [agent({ id: 1, name: 'alpha', state: 'paused' }), agent({ id: 2, name: 'beta', state: 'paused' }), agent({ id: 3, name: 'gamma', state: 'working' })];
  const only = parseFilter('text:"stripe webhook"');
  forgetTextMatches('stripe webhook');
  assert.deepEqual(filterAgents(list, only).map((a) => a.id), [1, 2, 3], 'while nothing came back the board is not emptied');
  rememberTextMatches('stripe webhook', [2, 3]);
  assert.deepEqual(filterAgents(list, only).map((a) => a.id), [2, 3]);
  assert.deepEqual(filterAgents(list, parseFilter('text:"stripe webhook" is:waiting')).map((a) => a.id), [2], 'it combines with the other facets');
  rememberTextMatches('stripe webhook', [2], [1, 2]);
  assert.deepEqual(filterAgents(list, only).map((a) => a.id), [2, 3], 'an agent that was not searched stays visible');
  rememberTextMatches('stripe webhook', [2, 3]);
  rememberTextMatches('other thing', [1]);
  assert.deepEqual(filterAgents(list, parseFilter('text:"stripe webhook" text:"other thing"')).map((a) => a.id), [1, 2, 3], 'two texts are either one');
  assert.deepEqual(filterAgents(list, parseFilter('text:"other thing"')).map((a) => a.id), [1]);
  forgetTextMatches('other thing');
  assert.equal(facetCounts(list, only).text['stripe webhook'], 2);
  assert.ok(Array.isArray(emptyFilter().text));
  forgetTextMatches('stripe webhook');
});

test('the search is asked once per query, answered by id, cached for a while and the board remembers the agents of a text', async () => {
  const { AGENTS, HITS, MAX_CACHED_SEARCHES, MIN_SEARCH_CHARS, SEARCH_DELAY_MS, SEARCH_TTL_MS, answerSearch, askSearch, cachedSearch, newBook, searchMessage, searchQuery, textQueries } = await import('../js/search.js');
  const { emptyFilter, filterAgents, parseFilter } = await import('../js/filter.js');
  assert.equal(SEARCH_DELAY_MS, 300);
  assert.equal(MIN_SEARCH_CHARS, 3);
  assert.equal(searchQuery(parseFilter('stripe  webhook is:done')), 'stripe webhook');
  assert.equal(searchQuery(parseFilter('ab')), '', 'too short to search');
  assert.equal(searchQuery(emptyFilter()), '');
  assert.deepEqual(textQueries(parseFilter('text:ab text:"stripe"')), ['stripe']);
  const book = newBook();
  const first = askSearch(book, 'stripe', HITS, 1000);
  assert.deepEqual(first, searchMessage(1, 'stripe', 'hits'));
  assert.equal(askSearch(book, 'stripe', HITS, 1100), null, 'the same question is not asked while it is on its way');
  const second = askSearch(book, 'stripe w', HITS, 1200);
  assert.equal(second.id, 2);
  assert.equal(answerSearch(book, { id: 1, hits: [{ agent: 1 }], truncated: false }, 1300), null, 'a newer search leaves the older answer out');
  assert.equal(cachedSearch(book, 'stripe', HITS), null);
  const entry = answerSearch(book, { id: 2, hits: [{ agent: 1, source: 'log', snippet: 'a' }, { agent: 2, source: 'log', snippet: 'b' }], truncated: true }, 1400);
  assert.deepEqual([...entry.agents], [1, 2]);
  assert.equal(entry.truncated, true);
  assert.equal(cachedSearch(book, 'stripe w', HITS), entry);
  assert.equal(askSearch(book, 'stripe w', HITS, 1400 + SEARCH_TTL_MS - 1), null, 'a fresh answer is reused');
  assert.equal(askSearch(book, 'stripe w', HITS, 1400 + SEARCH_TTL_MS).id, 3, 'an old one is asked again');
  assert.equal(answerSearch(book, { id: 99, hits: [] }, 1), null, 'an answer nobody asked for is ignored');
  const text = askSearch(book, 'stripe webhook', AGENTS, 2000);
  assert.equal(text.want, 'agents');
  assert.equal(askSearch(book, 'stripe w', AGENTS, 2000).id, text.id + 1, 'hits and agents are separate questions');
  const list = [agent({ id: 1 }), agent({ id: 2, name: 'b' }), agent({ id: 3, name: 'c' })];
  assert.equal(answerSearch(book, { id: text.id, hits: [{ agent: 3 }, { agent: 3 }], truncated: false }, 2100).want, 'agents');
  assert.deepEqual(filterAgents(list, parseFilter('text:"stripe webhook"')).map((a) => a.id), [3]);
  for (let at = 0; at < MAX_CACHED_SEARCHES + 5; at += 1) {
    const message = askSearch(book, `query ${at}`, HITS, 3000);
    answerSearch(book, { id: message.id, hits: [] }, 3000);
  }
  assert.ok(book.cache.size <= MAX_CACHED_SEARCHES, 'the cache is bounded');
  const bounded = newBook();
  askSearch(bounded, 'lost', HITS, 0);
  assert.equal(askSearch(bounded, 'lost', HITS, SEARCH_TTL_MS).id, 2, 'a question that was never answered is asked again');
  const partial = newBook();
  const cut = askSearch(partial, 'cut text', AGENTS, 0);
  const cutEntry = answerSearch(partial, { id: cut.id, hits: [{ agent: 1 }], truncated: true }, 1);
  assert.deepEqual([...cutEntry.searched], [], 'a cut answer without coverage leaves every agent unknown');
  assert.deepEqual(filterAgents(list, parseFilter('text:"cut text"')).map((a) => a.id), [1, 2, 3], 'so a cut search hides nobody');
  const covered = askSearch(partial, 'covered', AGENTS, 0);
  answerSearch(partial, { id: covered.id, hits: [{ agent: 1 }], truncated: true, searched: [1, 2] }, 1);
  assert.deepEqual(filterAgents(list, parseFilter('text:covered')).map((a) => a.id), [1, 3], 'only what was searched and had no match is hidden');
  const whole = askSearch(partial, 'whole', AGENTS, 0);
  answerSearch(partial, { id: whole.id, hits: [{ agent: 2 }], truncated: false }, 1);
  assert.deepEqual(filterAgents(list, parseFilter('text:whole')).map((a) => a.id), [2], 'a complete answer is trusted');
});

test('a hit shows its agent, is marked where the words are and never turns the text into markup', async () => {
  const { MAX_SHOWN_HITS, highlightParts, hitTarget, lineTop, visibleHits } = await import('../js/search.js');
  const marked = (parts) => parts.map((part) => (part.mark ? `[${part.text}]` : part.text)).join('');
  assert.equal(marked(highlightParts('the Stripe webhook failed', 'stripe WEBHOOK')), 'the [Stripe] [webhook] failed');
  assert.equal(marked(highlightParts('stripestripe', 'stripe')), '[stripestripe]');
  assert.equal(marked(highlightParts('Ação de cobrança', 'ação')), '[Ação] de cobrança');
  assert.equal(marked(highlightParts('nothing', 'zzz')), 'nothing');
  assert.equal(marked(highlightParts('Ação de cobrança', 'acao')), '[Ação] de cobrança', 'accents are ignored');
  for (const vector of JSON.parse(readFileSync(join(REPO, 'tests/search-vectors.json'), 'utf8'))) {
    const parts = highlightParts(vector.text, vector.query);
    if (vector.matches) assert.equal(marked(parts), vector.marked, `${vector.query} in ${vector.text}`);
  }
  assert.equal(marked(highlightParts('anything', '')), 'anything');
  const hostile = '<img src=x onerror=alert(1)> stripe <b>';
  const parts = highlightParts(hostile, 'stripe');
  assert.equal(parts.map((part) => part.text).join(''), hostile, 'the text comes back untouched, to be placed as text');
  assert.deepEqual(parts.filter((part) => part.mark).map((part) => part.text), ['stripe']);
  const view = readFileSync(join(REPO, 'desktop/ui/js/searchview.js'), 'utf8');
  assert.match(view, /part\.mark \? h\('mark', null, part\.text\) : part\.text/, 'a part is a text node or a mark with a text node');
  assert.doesNotMatch(view, /innerHTML|html:/, 'nothing is parsed as markup');
  const entry = { hits: [{ agent: 1, source: 'scrollback', snippet: 'a', line: 12 }, { agent: 9, source: 'log', snippet: 'gone' }, { agent: 2, source: 'log', snippet: 'b' }] };
  const shown = visibleHits(entry, [agent({ id: 1, name: 'alpha', kind: 'codex' }), agent({ id: 2, name: 'beta' })]);
  assert.deepEqual(shown.map((hit) => [hit.agent, hit.agentName, hit.kind]), [[1, 'alpha', 'codex'], [2, 'beta', 'claude']], 'an agent of another session is left out');
  assert.deepEqual(visibleHits(null, []), []);
  const many = { hits: Array.from({ length: 80 }, () => ({ agent: 1, source: 'log', snippet: 's' })) };
  assert.equal(visibleHits(many, [agent({ id: 1 })]).length, MAX_SHOWN_HITS);
  assert.deepEqual(hitTarget({ agent: 1, source: 'scrollback', line: 12 }), { agent: 1, line: 12 });
  assert.deepEqual(hitTarget({ agent: 1, source: 'scrollback' }), { agent: 1, line: null });
  assert.deepEqual(hitTarget({ agent: 2, source: 'log', line: 5 }), { agent: 2, line: null }, 'a log hit just opens the agent');
  assert.equal(lineTop(100, 40), 80);
  assert.equal(lineTop(3, 40), 0);
});

test('typing waits 300 ms, one click opens the agent at the line, a text filter asks for agents and the terminal scrolls once the history is in', async () => {
  const view = readFileSync(join(REPO, 'desktop/ui/js/searchview.js'), 'utf8');
  assert.match(view, /clearTimeout\(timer\);\n\s*const query = searchQuery\(currentFilter\(\)\);[\s\S]*timer = setTimeout\(run, SEARCH_DELAY_MS\);/, 'every keystroke restarts the wait');
  assert.match(view, /if \(current\) ask\(current, HITS\);/);
  assert.match(view, /for \(const query of textQueries\(filter\)\) ask\(query, AGENTS\);/);
  assert.match(view, /onclick: \(\) => choose\(hit\)/);
  assert.match(view, /openHit\(hitTarget\(hit\)\);/);
  assert.match(view, /return entry\.want === AGENTS;/, 'only a text filter makes the board redraw');
  const filterbar = readFileSync(join(REPO, 'desktop/ui/js/filterbar.js'), 'utf8');
  assert.match(filterbar, /setFilter\(parseFilter\(input\.value\)\);\n\s*change\(\);\n\s*queueSearch\(\);/);
  assert.match(filterbar, /watchTextSearches\(filter\);/);
  assert.match(filterbar, /if \(!\$\('search-hits'\)\.hidden\) dismissSearch\(\);\n\s*else if \(input\.value\) apply\(emptyFilter\(\)\);/, 'escape closes the results before it clears the filter');
  assert.match(filterbar, /filter\.text\.map\(\(query\) => entry\('text', query,/, 'a text filter shows as a chip that removes it');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'searchResults':\n\s*if \(onSearchResults\(message\)\) render\(\);/);
  assert.match(main, /initSearchView\(\(\{ agent, line \}\) => openAgent\(findAgent\(agent\), line\)\);/);
  assert.match(main, /terminal\.open\(agent\.id, true, line\)/);
  assert.match(main, /else if \(line !== null\) \{\n\s*terminal\.scrollToLine\(line\);/, 'an agent already open scrolls at once');
  const terminal = readFileSync(join(REPO, 'desktop/ui/js/terminal.js'), 'utf8');
  assert.match(terminal, /this\.xterm\.write\(frame\.data, \(\) => \{\n\s*this\.shown\(\);\n\s*this\.reveal\(\);/, 'the scroll waits for the snapshot');
  assert.match(terminal, /this\.xterm\.scrollToLine\(lineTop\(line, this\.xterm\.rows\)\)/);
  assert.match(terminal, /this\.open\(this\.agent, false, this\.line\)/, 'a retry keeps the line');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div id="search-hits" class="search-hits" role="listbox"[^>]*hidden><\/div>/);
  const { PT, translate } = await import('../js/i18n.js');
  for (const key of ['In sessions', 'Terminal', 'Session', 'first matches', 'Text “{query}”', 'A text search cannot be focused on']) assert.ok(Object.hasOwn(PT, key), key);
  assert.equal(translate('pt-BR', 'Text “{query}”', { query: 'stripe' }), 'Texto “stripe”');
  const protocol = rust('src/pwa/protocol.rs');
  assert.match(protocol, /Search \{\n\s*id: u64,\n\s*query: String,/);
  assert.match(protocol, /SearchResults \{\n\s*id: u64,\n\s*hits: Vec<Hit>,\n\s*truncated: bool,/);
  assert.match(rust('src/search.rs'), /pub const MAX_HITS: usize = 50;/);
});

test('the sidebar search matches titles at once and conversations of every session, from one engine', async () => {
  const { MAX_SHOWN_HITS, TITLE, findResults, titleMatches, visibleHits } = await import('../js/search.js');
  const list = [agent({ id: 1, session: 'default', name: 'Stripe-Webhook' }), agent({ id: 2, session: 'weekend', name: 'cobrança', kind: 'codex' }), agent({ id: 3, session: 'weekend', name: 'docs' })];
  assert.deepEqual(titleMatches(list, 'stripe web').map((a) => a.id), [1], 'every word has to be in the title');
  assert.deepEqual(titleMatches(list, 'COBRANCA').map((a) => a.id), [2], 'case and accents are ignored');
  assert.deepEqual(titleMatches(list, '  '), []);
  assert.deepEqual(titleMatches(list, 'zzz'), []);
  const entry = { hits: [{ agent: 2, source: 'scrollback', snippet: 'webhook failed', line: 7 }, { agent: 1, source: 'log', snippet: 'a webhook' }, { agent: 99, source: 'log', snippet: 'gone' }] };
  const found = findResults(list, 'webhook', entry);
  assert.deepEqual(found.map((hit) => [hit.agent, hit.source, hit.session]), [[1, TITLE, 'default'], [2, 'scrollback', 'weekend'], [1, 'log', 'default']], 'titles first, then the conversations, from any session');
  assert.deepEqual(visibleHits(entry, list).map((hit) => hit.session), ['weekend', 'default']);
  assert.deepEqual(findResults(list, 'docs', null).map((hit) => hit.agent), [3], 'a title shows before the core has answered');
  const many = { hits: Array.from({ length: 80 }, () => ({ agent: 1, source: 'log', snippet: 's' })) };
  assert.equal(findResults(list, 'xyz', many).length, MAX_SHOWN_HITS, 'the list is bounded');
  const view = readFileSync(join(REPO, 'desktop/ui/js/searchview.js'), 'utf8');
  assert.match(view, /function typeFind\(\) \{[\s\S]*findTimer = setTimeout\(runFind, SEARCH_DELAY_MS\);\n\s*renderFind\(\);/, 'the core is asked after the wait, the titles at once');
  assert.match(view, /if \(query\) ask\(query, HITS\);/, 'one Search request through the shared book, so a newer answer drops the older');
  assert.match(view, /findResults\(agents\(\), finding, entry\)/, 'every session, not only the open one');
  assert.match(view, /event\.key === 'Escape'[\s\S]*event\.stopPropagation\(\);\n\s*closeFind\(\);/);
  assert.match(view, /event\.key === 'ArrowDown' \|\| event\.key === 'ArrowUp'/);
  assert.match(view, /event\.key === 'Enter' && shown\.length[\s\S]*chooseFound\(shown\[cursor\]\);/, 'enter opens the highlighted hit, the first by default');
  assert.match(view, /onclick: \(\) => chooseFound\(hit\)/);
  assert.match(view, /function chooseFound\(hit\) \{\n\s*closeFind\(\);\n\s*openHit\(hitTarget\(hit\)\);\n\}/, 'choosing a result closes the panel before focus moves to the terminal');
  assert.match(view, /'keydown',\n\s*\(event\) => \{\n\s*if \(event\.key === 'Escape' && findOpen\(\) && !event\.target\.closest\('#sessions-find'\)\) \{\n\s*event\.stopPropagation\(\);\n\s*closeFind\(\);[\s\S]*?true,/, 'escape closes an open panel wherever focus is, and is left to the terminal when it is closed');
  assert.match(rust('desktop/src/settings.rs'), /island::apply\(&app, current\.island\);\n\s*transcribe::apply\(&app\);\n\s*let _ = app\.emit\(CHANGED_EVENT, \(\)\);/, 'a setting changed outside the window is applied like a saved one');
  assert.match(readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8'), /listen\('settings-changed', \(\) => \{\n\s*if \(dragging\) return;\n\s*load\(\)\.then\(render\)/, 'the open Settings screen reads the new values');
  assert.match(view, /if \(entry\.want === HITS\) \{\n\s*renderSearchHits\(\);\n\s*renderFind\(\);/);
  assert.doesNotMatch(view, /innerHTML|html:/);
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /paintFlyout\(\);\n\s*renderFind\(\);\n\}/, 'a renamed or new agent shows up in an open search');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<div class="sessions-head">\s*<span class="caps" data-i18n="Sessions">Sessions<\/span>\s*<button id="sessions-search" class="icon-button"[^>]*aria-expanded="false"/);
  assert.match(html, /<div id="sessions-find" class="sessions-find" hidden>/);
  const { PT } = await import('../js/i18n.js');
  for (const key of ['Search agents', 'Search agents and what they said', 'Search results', 'Searching…', 'No agents or conversations match']) assert.ok(Object.hasOwn(PT, key), key);
  assert.equal(readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8').includes('.find-hit'), true);
});

test('the trash keeps what the core says for as long as the core says and shows what each item keeps', async () => {
  const { KEEP_DAYS, emptyMessage, expiresIn, isSession, itemLines, purgeMessage, restoreMessage, trashCount, trashMessage, trashSignature, trashedNotice } = await import('../js/trash.js');
  const trash = rust('src/trash.rs');
  assert.equal(KEEP_DAYS, Number(trash.match(/pub const KEEP_DAYS: u64 = (\d+);/)[1]), 'same days as the core');
  assert.equal(trashCount(null), 0);
  assert.equal(trashCount({ trash: 3 }), 3);
  assert.equal(trashCount({}), 0, 'an overview from an older core has no trash');
  assert.deepEqual(trashMessage(), { type: 'trash' });
  assert.deepEqual(restoreMessage(4), { type: 'restoreTrash', id: 4 });
  assert.deepEqual(purgeMessage(4), { type: 'purgeTrash', id: 4 });
  assert.deepEqual(emptyMessage(), { type: 'emptyTrash' });
  const day = 86_400_000;
  const item = { id: 4, kind: 'agent', name: 'api', agent: 'claude', project: 'me/app', session: 'work', agents: 1, trashedAt: NOW, expiresAt: NOW + KEEP_DAYS * day, worktrees: 1, branch: 'octo/api', changed: 3 };
  assert.equal(expiresIn(item, NOW), '7d00h left');
  assert.equal(expiresIn(item, NOW + 6 * day + 3_600_000), '23h00m left');
  assert.equal(expiresIn(item, NOW + KEEP_DAYS * day), 'Deleting soon');
  const lines = itemLines(item, NOW + day);
  assert.deepEqual([lines.title, lines.meta, lines.keeps, lines.expires], ['api', 'claude · me/app · in work', 'Worktree · octo/api · 3 files changed', '6d00h left']);
  assert.equal(itemLines({ ...item, worktrees: 0, branch: null, changed: null }, NOW).keeps, '', 'no worktree, nothing to keep besides the history');
  assert.equal(itemLines({ ...item, changed: 1 }, NOW).keeps, 'Worktree · octo/api · 1 file changed');
  const session = { id: 9, kind: 'session', name: 'nightly', agent: null, project: 'me/app', session: 'nightly', agents: 3, trashedAt: NOW, expiresAt: NOW + KEEP_DAYS * day, worktrees: 2, branch: null, changed: null };
  assert.ok(isSession(session) && !isSession(item));
  assert.deepEqual([itemLines(session, NOW).meta, itemLines(session, NOW).keeps, itemLines(session, NOW).color], ['Session · me/app · 3 agents', 'Worktree · 2 worktrees', null]);
  assert.notEqual(trashSignature([item], NOW), trashSignature([item], NOW + day), 'the time left changes what is shown');
  assert.deepEqual(trashedNotice({ item: 4, name: 'api', agents: 1 }), { text: 'Moved to trash · api', action: { label: 'Undo', message: { type: 'restoreTrash', id: 4 } } });
  assert.equal(trashedNotice({ item: 9, name: 'nightly', agents: 3 }).text, 'Moved to trash · session nightly, 3 agents');
});

test('removing an agent or a session sends it to the trash, with an undo, and the trash has a place in the sidebar', async () => {
  const board = readFileSync(join(REPO, 'desktop/ui/js/board.js'), 'utf8');
  assert.match(board, /function removeAgent\(agent\) \{\n\s*send\(\{ type: 'remove', agent: agent\.id \}\);\n\}/, 'one agent goes at once, the undo is in the toast');
  assert.match(board, /t\('They move to the trash for \{days\} days, with their worktrees and history\.', \{ days: KEEP_DAYS \}\)/, 'removing many still asks, and says where they go');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /case 'trashed': \{\n\s*const trashed = trashedNotice\(message\);\n\s*toast\(trashed\.text, 'info', \{ label: trashed\.action\.label, run: \(\) => send\(trashed\.action\.message\) \}\);/, 'the toast offers to undo');
  assert.match(main, /case 'trash':\n\s*onTrash\(message\);/);
  const sidebar = readFileSync(join(REPO, 'desktop/ui/js/sidebar.js'), 'utf8');
  assert.match(sidebar, /section\.hidden = count === 0;/, 'an empty trash takes no room');
  assert.match(sidebar, /onclick: openTrash/);
  const commands = readFileSync(join(REPO, 'desktop/ui/js/commands.js'), 'utf8');
  assert.match(commands, /Its agents are stopped and move to the trash with the session for \{days\} days\./, 'deleting a session no longer needs it empty');
  const view = readFileSync(join(REPO, 'desktop/ui/js/trashview.js'), 'utf8');
  assert.match(view, /onclick: \(\) => send\(restoreMessage\(item\.id\)\)/);
  assert.match(view, /if \(sure\) send\(purgeMessage\(item\.id\)\);/, 'deleting for good asks first');
  assert.match(view, /if \(sure\) send\(emptyMessage\(\)\);/, 'so does emptying');
  const protocol = rust('src/pwa/protocol.rs');
  for (const message of ['Trash,', 'RestoreTrash {', 'PurgeTrash {', 'EmptyTrash,', 'Erase {', 'Trash {\n        items: Vec<trash::Item>,', 'Trashed {']) assert.ok(protocol.includes(message), message);
  assert.match(protocol, /pub trash: usize,/, 'the overview carries only the count');
  const { PT, translate, translateHub } = await import('../js/i18n.js');
  for (const key of ['Trash', 'Undo', 'Restore', 'Delete forever', 'Empty trash', 'The trash is empty.', 'Moved to trash · {name}', 'Moved to trash · session {name}, {agents}', '{time} left', 'Deleting soon']) assert.ok(Object.hasOwn(PT, key), key);
  assert.equal(translate('pt-BR', 'Moved to trash · {name}', { name: 'api' }), 'Movido para a lixeira · api');
  assert.equal(translateHub('pt-BR', 'api restored'), 'api restaurado');
  assert.equal(translateHub('pt-BR', 'that item is no longer in the trash'), 'esse item não está mais na lixeira');
  assert.equal(translateHub('pt-BR', 'could not delete api from the trash: busy'), 'não foi possível apagar api da lixeira: busy');
  assert.equal(translateHub('pt-BR', 'could not delete the worktree of api: busy'), 'não foi possível apagar o worktree de api: busy');
  assert.equal(translateHub('pt-BR', 'could not restore api: busy'), 'não foi possível restaurar api: busy');
  assert.equal(translateHub('en', 'api restored'), 'api restored');
});

test('the transcription choices match the Rust library and carry Portuguese', async () => {
  const { ENGINES, MODELS, COMPUTES, LANGS, DEFAULT_MODEL, modelsFor, shortcutLabel, tokenOf, chordOf, keycaps } = await import('../js/transcribe.js');
  const lib = rust('src/transcribe.rs');
  const models = /pub const MODELS: \[&str; \d+\] = \[([^\]]+)\]/.exec(lib)[1].replaceAll('"', '').split(',').map((piece) => piece.trim());
  assert.deepEqual(MODELS['faster-whisper'], models, 'Faster Whisper offers the core model list');
  assert.ok(MODELS['whisper-cpp'].length > 0, 'whisper.cpp has its own model list');
  assert.equal(DEFAULT_MODEL, /pub const DEFAULT_MODEL: &str = "([^"]+)"/.exec(lib)[1], 'the default model matches the core');
  for (const engine of ENGINES) assert.ok(modelsFor(engine[0]).length > 0, engine[0]);
  assert.deepEqual(ENGINES.map((entry) => entry[0]), ['faster-whisper', 'whisper-cpp']);
  for (const engine of ENGINES) assert.ok(lib.includes(`"${engine[0]}"`), engine[0]);
  assert.deepEqual(COMPUTES.map((entry) => entry[0]), ['auto', 'gpu', 'cpu']);
  for (const compute of COMPUTES) assert.ok(lib.includes(`"${compute[0]}"`), compute[0]);
  assert.ok(LANGS.length >= 2 && LANGS.every((entry) => /^[a-z]{2}$/.test(entry[0])), 'the languages are two-letter codes');
  assert.equal(shortcutLabel('<ctrl>+<shift>+<space>'), 'Ctrl + Shift + Space');
  assert.equal(shortcutLabel('<ctrl>+<shift>+space'), 'Ctrl + Shift + Space', 'an old saved shortcut still reads well');
  const mac = /Mac|iPhone|iPad/.test(globalThis.navigator?.platform || globalThis.navigator?.userAgent || '');
  assert.equal(shortcutLabel('<ctrl>+<alt>+d'), mac ? 'Ctrl + Option + D' : 'Ctrl + Alt + D', 'Alt reads as Option on a Mac');
  assert.deepEqual(keycaps('<ctrl>+<cmd>'), ['Ctrl', mac ? 'Cmd' : 'Win'], 'each key of the chord gets its own keycap, named as on that keyboard');
  assert.deepEqual(keycaps(''), []);
  assert.equal(tokenOf({ key: 'Control', code: 'ControlLeft' }), '<ctrl>');
  assert.equal(tokenOf({ key: 'Meta', code: 'MetaLeft' }), '<cmd>');
  assert.equal(tokenOf({ key: '!', code: 'Digit1' }), '1', 'Shift+1 still names the 1 key');
  assert.equal(tokenOf({ key: 'D', code: 'KeyD' }), 'd');
  assert.equal(tokenOf({ key: 'F9', code: 'F9' }), '<f9>');
  assert.equal(tokenOf({ key: ' ', code: 'Space' }), '<space>', 'the space bar is named, so Ctrl + Space works');
  assert.equal(chordOf(['<ctrl>', '<space>']), '<ctrl>+<space>');
  assert.equal(tokenOf({ key: 'Space', code: 'Space' }), '<space>');
  assert.equal(chordOf(['<cmd>', '<ctrl>']), '<ctrl>+<cmd>', 'two modifiers alone make a chord, modifiers in a fixed order');
  assert.equal(chordOf(['d', '<shift>', '<ctrl>']), '<ctrl>+<shift>+d');
  assert.equal(chordOf(['d']), null, 'a bare letter is refused so typing never fires it');
  assert.equal(chordOf(['5']), null, 'a bare digit is refused');
  assert.equal(chordOf(['<space>']), null, 'the space bar alone is refused');
  assert.equal(chordOf(['<enter>']), null, 'Enter alone is refused');
  assert.equal(chordOf(['<ctrl>']), '<ctrl>', 'one modifier alone is a shortcut');
  assert.equal(chordOf(['<cmd>', '<cmd>']), '<cmd>', 'a repeated key counts once');
  assert.equal(chordOf(['<f9>']), '<f9>', 'one function key alone is a shortcut');
  assert.equal(chordOf(['<f24>']), '<f24>');
  assert.equal(chordOf(['<f25>']), null);
  assert.equal(chordOf(['<ctrl>', 'a', 'b']), null, 'two plain keys are refused');
  assert.equal(chordOf(['a', '<f9>']), null, 'two keys without a modifier are refused');
  assert.deepEqual(keycaps('<f9>'), ['F9']);
  assert.equal(shortcutLabel('<ctrl>'), 'Ctrl');
  const { PT } = await import('../js/i18n.js');
  assert.ok(Object.hasOwn(PT, 'Transcription') && Object.hasOwn(PT, 'Default microphone'));
});

test('the microphone list shows each device once with a readable name', async () => {
  const { micChoices } = await import('../js/transcribe.js');
  const headset = 'Headset (@System32\\drivers\\bthhfenum.sys,#2;%1 Hands-Free%0\r\n;(WH-1000XM4))';
  const choices = micChoices([
    { index: 1, name: 'Microphone (Realtek)' },
    { index: 7, name: 'Microphone (Realtek)' },
    { index: 9, name: headset },
    { index: 11, name: '' },
    null,
  ], 'Default');
  assert.deepEqual(choices.map(([value]) => value), ['', 'Microphone (Realtek)', headset], 'the default first, then each name once');
  assert.equal(choices[2][1], 'Headset (Hands-Free (WH-1000XM4))', 'the driver string and the line break are gone from the label');
  assert.equal(choices[2][0], headset, 'the value stays the exact name the sidecar matches');
  assert.deepEqual(micChoices(undefined, 'Default'), [['', 'Default']], 'no list still offers the default');
});

test('the dictation pill bars follow the latest microphone levels', async () => {
  const { BARS, pushLevel, barHeights } = await import('../js/transcribe.js');
  let levels = [];
  for (const level of [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 2, -1, Number.NaN]) levels = pushLevel(levels, level);
  assert.equal(levels.length, BARS, 'only one level per bar is kept');
  assert.deepEqual(levels, [0.5, 0.6, 1, 0, 0], 'levels are clamped and the newest is last');
  const heights = barHeights([]);
  assert.equal(heights.length, BARS);
  assert.ok(heights.every((height) => height > 0), 'silence still shows the bars');
  assert.equal(barHeights([1])[BARS - 1], 1, 'a full level fills the bar');
});

test('the dictation pill is dragged by Octo and every command it calls exists', () => {
  const page = rust('desktop/ui/dictate.html');
  assert.ok(!page.includes('data-tauri-drag-region'), 'the pill does not use the native drag, which cannot snap');
  assert.match(page, /id="pill-bars"/);
  const script = rust('desktop/ui/js/dictate.js');
  assert.match(script, /invoke\('transcribe_pill_drag'/);
  assert.match(script, /addEventListener\('contextmenu', \(event\) => event\.preventDefault\(\)\)/, 'no right-click menu on the pill');
  const link = rust('desktop/src/link.rs');
  assert.match(link, /dictate::transcribe_pill_drag/);
  assert.match(script, /invoke\('transcribe_pill_fit'/);
  assert.match(link, /dictate::transcribe_pill_fit/);
  assert.match(page, /class="octo-mark pill-mark"/, 'the idle pill is the Octo mark in the accent color');
  assert.match(script, /if \(info\.wide !== wasWide \|\| \(info\.wide && info\.tone !== wasTone\)\) morph\(info\.wide\);/, 'a wide pill is measured again when listening turns into transcribing, so the spinning mark and the longer text are never cut');
});

test('the transcription settings show the microphone level, keycaps and copy buttons', () => {
  const settings = rust('desktop/ui/js/settings.js');
  const link = rust('desktop/src/link.rs');
  assert.match(settings, /invoke\('transcribe_meter'/);
  assert.match(link, /transcribe::transcribe_meter/);
  assert.match(settings, /'transcribe-meter'/);
  assert.match(settings, /navigator\.clipboard\s*\.writeText\(text\)/, 'each transcription can be copied');
  assert.match(settings, /action: 'pause'/, 'the shortcut is deaf while a new one is recorded');
  assert.match(settings, /action: 'resume'/);
  const demo = rust('site-next/app/demo.js');
  for (const command of ['transcribe_meter', 'transcribe_pill_fit', 'transcribe_pill_drag']) assert.ok(demo.includes(`${command}:`), command);
});

test('a release builds while the tests run, and publishes only once they pass', () => {
  const workflow = readFileSync(join(REPO, '.github/workflows/ci.yml'), 'utf8').replace(/\r\n/g, '\n');
  const job = (name) => workflow.match(new RegExp(`\n  ${name}:\n[\\s\\S]*?(?=\n  [\\w-]+:\n|$)`))[0];
  for (const build of ['desktop-build', 'server-build']) {
    assert.match(job(build), /\n    needs: version\n/, `${build} does not wait for the tests`);
  }
  const publish = job('publish');
  assert.match(publish, /needs: \[test, desktop, version, desktop-build, server-build\]/);
  assert.match(publish, /needs\.version\.outputs\.publish == 'true' && needs\.test\.result != 'failure' && needs\.desktop\.result == 'success'/, 'nothing is published before the tests pass');
  assert.match(job('desktop-build'), /cargo build --release --locked -p orkai-desktop "\$\{targets\[@\]\}"/, 'both Mac slices build in one cargo run, side by side');
  assert.match(job('test'), /needs: changes\n    if: needs\.changes\.outputs\.core == 'true'/);
  assert.match(job('changes'), /grep -qvE '\^\(desktop\|mobile\|site\|site-next\|relay\|docs\)\/'/, 'the core tests are skipped only when nothing outside these folders changed');
  assert.match(job('changes'), /! git cat-file -e "\$BASE\^\{commit\}"/, 'with no commit to compare with, everything is tested');
});

test('every icon of the interface comes from the animated set of lucide and nothing draws one by hand', async () => {
  const icons = readFileSync(join(REPO, 'desktop/ui/js/icons.js'), 'utf8');
  assert.doesNotMatch(icons, /tabler/);
  for (const line of icons.split('\n').filter((entry) => /^export const ICON_/.test(entry) && !/ICON_OCTO =/.test(entry))) assert.match(line, /= lucide(Static)?\(/, line.slice(0, 40));
  const offenders = [];
  for (const file of readdirSync(join(REPO, 'desktop/ui/js'))) {
    if (file === 'icons.js' || file === 'pair.js' || file === 'usageview.js' || file === 'mascot.js' || file === 'connectoricons.js') continue;
    if (/<svg/.test(readFileSync(join(REPO, 'desktop/ui/js', file), 'utf8'))) offenders.push(file);
  }
  assert.deepEqual(offenders, [], 'only the QR code, the usage rings and the bot mascots are drawn outside the set');
  assert.ok(existsSync(join(REPO, 'desktop/ui/vendor/lucide-animated/LICENSE')), 'the icon set keeps its MIT notice');
  assert.match(readFileSync(join(REPO, 'desktop/ui/vendor/lucide-animated/LICENSE'), 'utf8'), /Copyright \(c\) 2024-2026 pqoqubbw/);
  for (const page of ['index.html', 'island.html']) assert.match(readFileSync(join(REPO, 'desktop/ui', page), 'utf8'), /<link rel="stylesheet" href="icons\.css">/, page);
});

test('each animated icon plays on hover and on focus of its button, and reduced motion keeps them still', () => {
  const icons = readFileSync(join(REPO, 'desktop/ui/js/icons.js'), 'utf8');
  const css = readFileSync(join(REPO, 'desktop/ui/icons.css'), 'utf8');
  const names = [...new Set([...icons.matchAll(/= lucide\('([\w-]+)'/g)].map((match) => match[1]))];
  assert.ok(names.length >= 30, 'the animated icons in use');
  for (const name of names) {
    assert.match(css, new RegExp(`\\.lai-${name}[ ,:{]`), `${name} has its animation`);
    assert.match(css, new RegExp(`:is\\(button, a, \\[role="button"\\][^)]*\\):is\\(:hover, :focus-visible\\) \\.lai-${name}[ ,]`), `${name} plays on hover and focus of the button around it`);
  }
  const media = css.indexOf('@media (prefers-reduced-motion: no-preference) {');
  assert.ok(media > 0, 'the animations only exist for people who accept motion');
  assert.equal(css.indexOf('@keyframes'), css.indexOf('@keyframes', media), 'no keyframes outside that block');
  assert.ok(css.indexOf('animation:', 0) > media && css.indexOf('transition:', 0) > media, 'nothing moves outside that block');
});

const SPEND_COUNTS = { input: 2_000_000, output: 500_000, cacheRead: 17_800_000, cacheWrite: 1_300_000 };
const spendUse = (overrides) => ({ tokens: { input: 1_000_000, output: 100_000, cacheRead: 0, cacheWrite: 0 }, cost: 0, unpriced: false, runs: 1, ...overrides });

function spendReport(overrides) {
  return {
    from: '2026-12-06',
    to: '2026-12-08',
    totals: { ...spendUse({ tokens: SPEND_COUNTS, cost: 11_200_000, runs: 4 }), lines: 9, skipped: 0, unpricedModels: ['qwen3-coder'] },
    days: [
      { day: '2026-12-06', ...spendUse({ cost: 2_000_000 }) },
      { day: '2026-12-08', ...spendUse({ cost: 9_200_000, unpriced: true, runs: 3 }) },
    ],
    models: {
      rows: [{ model: 'claude-opus-4', ...spendUse({ cost: 7_400_000 }) }, { model: 'qwen3-coder', ...spendUse({ unpriced: true }) }],
      others: null,
    },
    projects: { rows: [{ project: 'acme/web', ...spendUse({ cost: 5_200_000 }) }], others: null },
    agents: {
      rows: [
        { id: 1, name: 'checkout-redesign', kind: 'claude', project: 'acme/web', deleted: false, ...spendUse({ cost: 5_200_000 }) },
        { id: 2, name: 'old-refactor', kind: 'claude', project: 'lab/infra', deleted: true, ...spendUse({ cost: 845_000 }) },
      ],
      others: null,
    },
    bots: { rows: [], others: null },
    devices: { rows: [{ device: 'lucas-desktop', ...spendUse({ cost: 11_200_000 }) }], others: null },
    ...overrides,
  };
}

test('spend money comes from micro-dollars with two decimals, more under a cent, and tokens are abbreviated', async () => {
  const { money, sidebarMoney, tokenCount } = await import('../js/spendview.js');
  assert.equal(money(185_900_000, 'en'), '$185.90');
  assert.equal(money(0, 'en'), '$0.00');
  assert.equal(money(1_234_560_000, 'en'), '$1,234.56');
  assert.equal(money(4_200, 'en'), '$0.0042', 'a value under a cent keeps its digits');
  assert.equal(money(40, 'en'), '<$0.0001');
  assert.equal(money(10_000, 'en'), '$0.01');
  assert.equal(money(185_900_000, 'pt-BR'), '$185.90', 'the same string whatever the language of the app');
  assert.equal(money(1_005_000), '$1.01', 'half up in micro-dollars, not a float');
  for (const [micro, shown] of JSON.parse(rust('tests/money-vectors.json'))) assert.equal(money(micro), shown, String(micro));
  assert.equal(sidebarMoney(12_345_000_000, 'pt-BR'), '$12,345');
  assert.equal(sidebarMoney(185_900_000, 'en'), '$186');
  assert.equal(sidebarMoney(4_500_000, 'en'), '$4.50');
  assert.equal(tokenCount(412_800_000, 'en'), '412.8M');
  assert.equal(tokenCount(1_200_000, 'en'), '1.2M');
  assert.equal(tokenCount(5_800, 'en'), '5.8k');
  assert.equal(tokenCount(999, 'en'), '999');
  assert.equal(tokenCount(999_970, 'en'), '1.0M');
  assert.equal(tokenCount(undefined, 'en'), '0');
});

test('the tip of a day lists its models by cost, with "(unknown)", "no price" and the others folded in', async () => {
  const { dayTip, spendDays } = await import('../js/spendview.js');
  const dayModels = [{ day: '2026-12-08', rows: [{ model: 'claude-opus-4', cost: 8_200_000, unpriced: false }, { model: '', cost: 0, unpriced: true }], others: { keys: 3, cost: 1_300_000, unpriced: false } }];
  const days = spendDays(spendReport({ dayModels }));
  assert.equal(days[0].models, null);
  const tip = dayTip(days[2]);
  assert.deepEqual(tip.lines, [['claude-opus-4', '$8.20'], ['(unknown)', 'no price'], ['3 more', '$1.30']]);
  assert.equal(tip.unpriced, false, 'each model says it already');
  assert.equal(dayTip(days[0]).lines.length, 4, 'a core without the breakdown keeps the token lines');
});

test('the agent rows show their project and a share bar, and the Spend page waits for a remote that knows it', async () => {
  const { spendCapable, SPEND_SINCE } = await import('../js/spendview.js');
  assert.equal(SPEND_SINCE, '0.2.63');
  assert.equal(spendCapable('0.2.62', true), false);
  assert.equal(spendCapable('0.2.63', true), true);
  assert.equal(spendCapable('0.3.0', true), true);
  assert.equal(spendCapable('', true), false);
  assert.equal(spendCapable('0.1.0', false), true, 'this computer always has it');
  assert.match(rust('desktop/ui/js/main.js'), /capable: \(\) => spendCapable\(state\.version, REMOTE\)/);
});

test('spend days are filled with zeros between the first and the last day of the period', async () => {
  const { spendDays, periodLength } = await import('../js/spendview.js');
  const days = spendDays(spendReport());
  assert.deepEqual(days.map((day) => [day.day, day.cost, day.unpriced]), [['2026-12-06', 2_000_000, false], ['2026-12-07', 0, false], ['2026-12-08', 9_200_000, true]]);
  assert.equal(periodLength({ from: '2026-11-09', to: '2026-12-08' }), 30);
  assert.equal(periodLength({ from: '2026-12-31', to: '2027-01-02' }), 3, 'across a year');
  assert.equal(spendDays(spendReport({ from: '2026-12-08', to: '2026-12-08', days: [] })).length, 1);
});

test('the spend chart rounds its axis to a step of 1, 2 or 5, sizes bars to it and finds the peak', async () => {
  const { spendChart, spendDays } = await import('../js/spendview.js');
  const days = [2_000_000, 13_600_000, 0, 1_000].map((cost, index) => ({ day: `2026-12-0${index + 1}`, tokens: {}, cost, unpriced: false, runs: 1 }));
  const chart = spendChart(days);
  assert.equal(chart.axisMax, 15_000_000);
  assert.deepEqual(chart.ticks.map((tick) => tick.text), ['$15', '$10', '$5', '$0']);
  assert.deepEqual(chart.bars.map((bar) => bar.height), [17, 117, 0, 2], 'a day with use is never invisible, a day without it has no bar');
  assert.equal(chart.peak.day, '2026-12-02');
  assert.equal(chart.labels.length, 4);
  const quiet = spendChart(spendDays(spendReport({ from: '2026-12-08', to: '2026-12-08', days: [] })));
  assert.equal(quiet.peak, null);
  assert.equal(quiet.axisMax, 3_000_000);
  const month = spendChart(Array.from({ length: 30 }, (_, index) => ({ day: `2026-11-${String(index + 1).padStart(2, '0')}`, tokens: {}, cost: 1, unpriced: false, runs: 0 })));
  assert.deepEqual(month.labels.map((label) => label.index), [0, 7, 15, 22, 29]);
});

test('a long period starts on its first day with use, shows the year when it crosses one and averages over those days', async () => {
  const { activeDays, spendDays, spendView, spendChart, dayLabel } = await import('../js/spendview.js');
  const long = spendReport({ from: '2025-11-04', to: '2026-12-08', days: [{ day: '2026-12-06', ...spendUse({ cost: 2_000_000 }) }, { day: '2026-12-08', ...spendUse({ cost: 9_200_000 }) }] });
  const days = spendDays(long);
  assert.equal(days.length, 400);
  assert.deepEqual(activeDays(days).map((day) => day.day), ['2026-12-06', '2026-12-07', '2026-12-08']);
  assert.equal(activeDays(days.slice(-1)).length, 1);
  assert.equal(activeDays(days.slice(0, 5)).length, 5, 'no use at all keeps the days');
  assert.equal(spendView(long, 'all').costNote, '$3.73 a day · 1 model has no price', 'a period older than the first use does not dilute the average');
  assert.equal(spendView(long, 'all').subtitle, 'Nov 4, 2025 – Dec 8, 2026 · valued at API prices, not what your plan charges');
  assert.equal(spendChart(days).labels[0].text, 'Nov 4, 2025');
  assert.equal(spendChart(activeDays(days)).withYear, false);
  assert.equal(dayLabel('2026-12-08', 'en'), 'Dec 8');
});

test('the tip of a day shows its cost, its tokens and "no price" when the day has unpriced use', async () => {
  const { dayTip } = await import('../js/spendview.js');
  const priced = dayTip({ day: '2026-12-01', tokens: SPEND_COUNTS, cost: 13_600_000, unpriced: true, runs: 4 });
  assert.equal(priced.head, 'Tue · Dec 1');
  assert.equal(priced.cost, '$13.60');
  assert.equal(priced.unpriced, true, 'a priced day with unpriced use says its cost is a floor');
  assert.deepEqual(priced.lines.map((line) => line[1]), ['2.0M', '500.0k', '17.8M', '1.3M']);
  assert.equal(priced.foot, '4 agents · 21.6M tokens');
  assert.equal(dayTip({ day: '2026-12-01', tokens: SPEND_COUNTS, cost: 0, unpriced: true, runs: 1 }).cost, 'no price', 'never $0 for a model without price');
  const quiet = dayTip({ day: '2026-12-02', tokens: {}, cost: 0, unpriced: false, runs: 0 });
  assert.deepEqual([quiet.cost, quiet.lines, quiet.foot], ['$0.00', [], 'no usage']);
});

test('the spend rows keep the biggest ones and fold the rest, with the core others row, into "N more"', async () => {
  const { foldRows, barShare, unpricedRow } = await import('../js/spendview.js');
  const row = (name, cost) => ({ name, tokens: { input: 10 }, cost, unpriced: false });
  const cut = { rows: [row('a', 400), row('b', 300), row('c', 200), row('d', 100)], others: { keys: 5, tokens: { input: 7 }, cost: 50, unpriced: true, runs: 3 } };
  const fold = foldRows(cut, 2);
  assert.deepEqual(fold.rows.map((entry) => entry.name), ['a', 'b']);
  assert.deepEqual(fold.more, { count: 7, cost: 350, tokens: 27, unpriced: true });
  assert.equal(foldRows({ rows: [row('a', 1)], others: null }, 5).more, null);
  assert.deepEqual(foldRows(undefined, 5), { rows: [], more: null });
  assert.equal(barShare(400, fold.rows, fold.more), 100);
  assert.equal(barShare(200, fold.rows, fold.more), 50);
  assert.equal(barShare(0, fold.rows, fold.more), 0);
  assert.equal(unpricedRow({ unpriced: true, cost: 0 }), true);
  assert.equal(unpricedRow({ unpriced: true, cost: 5 }), false, 'partly priced use shows its floor, not the pill');
});

test('the spend totals read as cost at API prices, a floor notice for unpriced models, and deleted agents', async () => {
  const { spendView } = await import('../js/spendview.js');
  const view = spendView(spendReport(), 'week');
  assert.equal(view.empty, false);
  assert.equal(view.cost, '$11.20');
  assert.equal(view.costNote, '$3.73 a day · 1 model has no price');
  assert.equal(view.tokens, '21.6M');
  assert.equal(view.tokensNote, 'in 2.0M · out 500.0k · cache r 17.8M · w 1.3M');
  assert.equal(view.agents, '4');
  assert.equal(view.agentsNote, 'distinct agents that ran, 1 since deleted');
  assert.equal(view.subtitle, 'Dec 6 – Dec 8 · valued at API prices, not what your plan charges');
  assert.deepEqual(view.notice, { title: 'No price for 1 model.', text: 'qwen3-coder counts in tokens but not in cost, so the total above is a floor.' });
  const two = spendView(spendReport({ totals: { ...spendReport().totals, unpricedModels: ['a', 'b', 'c', 'd', 'e'] } }), 'week');
  assert.equal(two.notice.title, 'No price for 5 models.');
  assert.match(two.notice.text, /^a, b, c \+2 count in tokens/);
  const today = spendView(spendReport({ from: '2026-12-08' }), 'today');
  assert.equal(today.subtitle, 'Today, Dec 8 · valued at API prices, not what your plan charges');
  assert.equal(today.agentsNote, 'distinct agents that ran today, 1 since deleted');
  const cut = spendView(spendReport({ agents: { rows: spendReport().agents.rows, others: { keys: 3, ...spendUse() } } }), 'week');
  assert.equal(cut.agentsNote, 'distinct agents that ran', 'with agents folded in "others" the deleted count would be partial, so it is left out');
  const clean = spendView(spendReport({ totals: { ...spendReport().totals, unpricedModels: [] } }), 'week');
  assert.equal(clean.notice, null);
});

test('an empty period says nothing was recorded instead of showing zeros', async () => {
  const { spendView } = await import('../js/spendview.js');
  const empty = spendReport({ totals: { ...spendUse(), tokens: {}, lines: 0, skipped: 0, unpricedModels: [] }, days: [], models: { rows: [], others: null } });
  const view = spendView(empty, 'month');
  assert.equal(view.empty, true);
  assert.equal(view.subtitle, 'Nothing recorded yet · valued at API prices');
});

class FakeNode {}
class FakeElement extends FakeNode {
  constructor(tag) {
    super();
    this.tag = tag;
    this.children = [];
    this.attributes = new Map();
    this.dataset = {};
    this.style = { cssText: '' };
    this.listeners = new Map();
    this.className = '';
    this.hidden = false;
    this.classList = { toggle: () => {} };
  }
  setAttribute(name, value) {
    this.attributes.set(name, value);
  }
  addEventListener(name, listener) {
    this.listeners.set(name, listener);
  }
  append(...nodes) {
    this.children.push(...nodes);
  }
  replaceChildren(...nodes) {
    this.children = nodes;
  }
  set textContent(value) {
    this.children = [new FakeText(value)];
  }
  get text() {
    return this.children.map((child) => child.text).join('');
  }
  all(match, found = []) {
    for (const child of this.children) {
      if (child instanceof FakeElement) {
        if (match(child)) found.push(child);
        child.all(match, found);
      }
    }
    return found;
  }
}
class FakeText extends FakeNode {
  constructor(text) {
    super();
    this.text = String(text);
  }
}

async function paintSpend(context, report) {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const view = new FakeElement('section');
  const line = new FakeElement('button');
  const asked = [];
  globalThis.Node = FakeNode;
  globalThis.window = {
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    __TAURI__: { core: { invoke: (_, args) => (asked.push(args.message), Promise.resolve()) } },
  };
  globalThis.document = {
    createElement: (tag) => {
      const created = new FakeElement(tag);
      if (tag === 'template') Object.defineProperty(created, 'innerHTML', { set: (markup) => (created.content = { firstElementChild: new FakeElement(markup.slice(1, markup.indexOf(' '))) }) });
      return created;
    },
    createTextNode: (text) => new FakeText(text),
    getElementById: (id) => ({ 'spend-view': view, 'open-spend': line })[id],
  };
  context.after(() => {
    delete globalThis.Node;
    delete globalThis.window;
    delete globalThis.document;
  });
  const spend = await import('../js/spendview.js');
  spend.forgetSpend();
  spend.onSpend(report);
  return { spend, view, line, asked, byClass: (name) => view.all((node) => node.className.split(' ').includes(name)) };
}

test('the Spend screen draws the totals, the notice, the unpriced pill, the deleted tag, the bars and the others row', async (context) => {
  const report = spendReport({
    from: '2026-12-06',
    to: '2026-12-08',
    models: { rows: spendReport().models.rows, others: { keys: 3, ...spendUse({ cost: 1_000_000 }) } },
  });
  const { spend, view, byClass } = await paintSpend(context, report);
  spend.showSpend();
  assert.equal(view.children.length, 1, 'the period of 30 days is not here yet, so nothing but a head is drawn');
  const week = spendReport({ from: '2026-11-09', to: '2026-12-08', models: report.models });
  spend.onSpend(week);
  spend.renderSpend();
  assert.equal(byClass('spend-title')[0].text, 'Spend');
  assert.deepEqual(byClass('spend-figure').map((node) => node.text), ['$11.20', '21.6M', '4']);
  assert.match(byClass('spend-notice')[0].text, /No price for 1 model\. qwen3-coder counts in tokens/);
  assert.equal(byClass('spend-pill').length, 1, 'only the model with no price at all');
  assert.equal(byClass('spend-pill')[0].text, 'no price');
  assert.deepEqual(byClass('spend-tag').map((node) => node.text), ['deleted']);
  assert.deepEqual(byClass('spend-project').map((node) => node.text), ['acme/web', 'lab/infra']);
  assert.equal(byClass('spend-share').filter((node) => node.className.includes('narrow')).length, 2, 'each agent has its share bar');
  assert.equal(byClass('spend-row').filter((node) => node.className.includes('deleted')).length, 1);
  assert.deepEqual(byClass('more').map((node) => node.text), ['3 more']);
  assert.equal(byClass('spend-col-bar').length, 30);
  assert.equal(byClass('spend-bar').length, 2, 'only the two days with use have a bar');
  assert.equal(byClass('spend-bars')[0].attributes.get('tabindex'), '0', 'the chart can be reached by keyboard');
  assert.deepEqual(byClass('spend-cost').map((node) => node.text).slice(0, 2), ['$7.40', 'no price']);
});

test('the Spend screen draws the empty state with a way to start a session, and no chart', async (context) => {
  const empty = spendReport({ totals: { ...spendUse(), tokens: {}, lines: 0, skipped: 0, unpricedModels: [] }, days: [] });
  const { spend, view, byClass } = await paintSpend(context, empty);
  const created = [];
  spend.initSpend({ newSession: () => created.push(1) });
  spend.onSpend({ ...empty, from: '2026-11-09', to: '2026-12-08' });
  spend.renderSpend();
  assert.equal(byClass('spend-empty-title')[0].text, 'No usage yet');
  assert.equal(byClass('spend-chart').length, 0);
  assert.equal(byClass('spend-figure').length, 0);
  byClass('button')[0].listeners.get('click')();
  assert.equal(created.length, 1);
  assert.match(view.all((node) => node.className === 'spend-subtitle')[0].text, /Nothing recorded yet/);
});

test('the Spend screen asks for its period on opening, shows a notice when no answer comes, and keeps the sidebar line apart', async (context) => {
  const { spend, view, line, asked, byClass } = await paintSpend(context, spendReport({ from: '2026-11-09', to: '2026-12-08' }));
  spend.renderSpendLine();
  assert.equal(line.children[2].text, '$11 · 30d');
  assert.equal(line.attributes.get('aria-label'), 'Spend · $11.20 at API prices');
  spend.forgetSpend();
  spend.renderSpendLine();
  assert.equal(line.children[2].text, '–', 'no figure yet');
  spend.showSpend();
  assert.deepEqual(asked, [{ type: 'spend', days: 30 }]);
  assert.equal(byClass('spend-notice').length, 0, 'waiting is not an error');
  const realNow = Date.now;
  Date.now = () => realNow() + spend.SPEND_WAIT_MS + 100;
  context.after(() => {
    Date.now = realNow;
  });
  spend.renderSpend();
  assert.equal(byClass('spend-notice')[0].className, 'spend-notice error');
  assert.equal(byClass('spend-retry').length, 1);
  spend.refreshSpendLine();
  assert.deepEqual(asked.at(-1), { type: 'spend', days: 30 });
  assert.ok(view.children.length > 0);
});

test('the Spend screen is a page of the app: a tab, a sidebar line above the plan usage, a core message and Portuguese', async () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  assert.match(main, /spend: \{ label: t\('Spend'\), icon: ICON_SPEND, render: showSpend \}/);
  assert.match(main, /const VIEWS = \[[^\]]*'spend-view'[^\]]*\]/);
  assert.match(main, /case 'spend':\n\s*onSpend\(message\);/);
  assert.match(main, /\$\('open-spend'\)\.addEventListener\('click', \(\) => openPage\(SPEND_TAB\)\);/);
  assert.match(main, /send\(viewRequest\(\)\);\n\s*refreshSpendLine\(\);/, 'the sidebar figure is asked for as soon as the core says hello');
  assert.match(main, /setInterval\(\(\) => state\.overview && refreshSpendLine\(\), SPEND_REFRESH_MS\)/);
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(html, /<\/div>\s*<button id="open-connectors"[^>]*><\/button>\s*<button id="open-spend" class="session-row spend-line"[^>]*><\/button>\s*<section id="usage"/, 'the line sits right above the plan usage');
  assert.match(html, /<section id="spend-view" class="spend" hidden><\/section>/);
  const { SPEND_REFRESH_MS, SIDEBAR_DAYS, SPEND_PERIODS } = await import('../js/spendview.js');
  assert.ok(SPEND_REFRESH_MS >= 60_000, 'no polling faster than a minute');
  assert.equal(SIDEBAR_DAYS, 30);
  assert.deepEqual(SPEND_PERIODS, { today: 1, week: 7, month: 30, all: 400 });
  assert.match(rust('src/spend.rs'), /MAX_PERIOD_DAYS: i64 = 400/, 'the longest period is the one of the core');
  assert.match(rust('src/pwa/protocol.rs'), /Spend \{\n\s*#\[serde\(default\)\]\n\s*from: Option<String>/);
  const { PT } = await import('../js/i18n.js');
  const source = readFileSync(join(REPO, 'desktop/ui/js/spendview.js'), 'utf8');
  for (const [, key] of source.matchAll(/\bt\('((?:[^'\\]|\\.)*)'/g)) assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  assert.ok(Object.hasOwn(PT, 'no price'));
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(css, /\.spend-bar \{[^}]*background: var\(--color-accent\)/, 'the bars take the accent of the app');
  assert.doesNotMatch(css.split('\n.spend {')[1].split('@media (prefers-reduced-motion: reduce) {\n  *')[0], /#de805c|#ff|pink/i, 'pink stays with Kai');
});

test('a bot mascot is drawn from its seed alone, so the same seed is always the same mascot', async () => {
  const { mascotSvg, silhouetteOf, colorOf, SILHOUETTES, COLORS } = await import('../js/mascot.js');
  const bot = { id: 4, avatarSeed: 'abc123def456' };
  assert.equal(mascotSvg(bot, 'idle', 32), mascotSvg({ ...bot }, 'idle', 32));
  assert.equal(silhouetteOf('abc123def456'), silhouetteOf('abc123def456'));
  assert.ok(SILHOUETTES.includes(silhouetteOf('x')) && COLORS.includes(colorOf('x')));
  assert.equal(mascotSvg({ id: 4 }, 'idle', 32), mascotSvg({ id: 4, avatarSeed: 'bot-4' }, 'idle', 32), 'a bot saved before avatars falls back to a seed from its id');
  assert.match(mascotSvg(bot, 'idle', 48), /^<svg [^>]*width="48" height="48" aria-hidden="true">/);
  const seeds = Array.from({ length: 240 }, (_, at) => `seed-${at}`);
  const used = new Set(seeds.map((seed) => silhouetteOf(seed)));
  assert.equal(used.size, SILHOUETTES.length, 'different seeds spread over every silhouette');
  const colors = new Set(seeds.map((seed) => colorOf(seed)));
  assert.equal(colors.size, COLORS.length);
});

test('a bot color from the editor wins over the automatic one, and each mood changes the face', async () => {
  const { mascotSvg, FACES } = await import('../js/mascot.js');
  const bot = { id: 1, avatarSeed: 'face-test', avatarColor: '#123abc' };
  assert.match(mascotSvg(bot, 'idle'), /fill="#123abc"/);
  assert.doesNotMatch(mascotSvg({ ...bot, avatarColor: undefined }, 'idle'), /#123abc/);
  for (const hostile of ['red', '#12', '#123abcd', '"/><script>x</script>', "#123abc'onload='x", 7]) {
    const drawn = mascotSvg({ ...bot, avatarColor: hostile }, 'working');
    assert.equal(drawn, mascotSvg({ ...bot, avatarColor: undefined }, 'working'), `${hostile} falls back to the automatic color`);
    assert.doesNotMatch(drawn, /script|onload/);
  }
  const moods = Object.keys(FACES);
  assert.deepEqual(moods, ['idle', 'working', 'waiting', 'responded', 'failed', 'asleep']);
  assert.equal(new Set(moods.map((mood) => mascotSvg(bot, mood))).size, moods.length);
  assert.match(mascotSvg(bot, 'working'), /stroke-linecap="round"/, 'a working bot is ringed');
  assert.doesNotMatch(mascotSvg(bot, 'idle'), /stroke-linecap/);
  assert.match(mascotSvg(bot, 'asleep'), /opacity="0\.55"/, 'a paused bot is dimmed');
  assert.equal(mascotSvg(bot, 'unknown'), mascotSvg(bot, 'idle'));
  assert.doesNotMatch(mascotSvg(bot, 'working'), /<(animate|style)|@keyframes/, 'nothing moves, so reduced motion has nothing to stop');
});

test('the picker offers twelve mascots that cover every silhouette before one repeats', async () => {
  const { candidates, silhouetteOf, SILHOUETTES } = await import('../js/mascot.js');
  const twelve = candidates('abc123def456');
  assert.equal(twelve.length, 12);
  assert.equal(twelve[0].seed, 'abc123def456', 'the first is the one the bot has');
  assert.deepEqual([...twelve.map((entry) => entry.shape)].sort(), [...SILHOUETTES].sort());
  for (const entry of twelve) assert.equal(silhouetteOf(entry.seed), entry.shape);
  assert.ok(twelve.every((entry) => /^[A-Za-z0-9_-]{1,64}$/.test(entry.seed)), 'every seed is one the core accepts');
  assert.deepEqual(candidates('abc123def456'), twelve, 'the same bot always sees the same twelve');
  assert.notDeepEqual(candidates('another-seed').map((entry) => entry.seed), twelve.map((entry) => entry.seed));
  const more = candidates('abc123def456', 24);
  assert.equal(new Set(more.slice(0, 12).map((entry) => entry.shape)).size, 12);
  assert.equal(new Set(more.slice(12).map((entry) => entry.shape)).size, 12);
  assert.equal(new Set(more.map((entry) => entry.seed)).size, 24);
  assert.ok(candidates('a'.repeat(64)).every((entry) => entry.seed.length <= 64));
});

test('the mascots come from bloub and keep its MIT notice, in the desktop app and in the copy for the site', () => {
  for (const root of ['desktop/ui', 'site-next/app/ui']) {
    const notice = readFileSync(join(REPO, root, 'vendor/bloub/LICENSE'), 'utf8');
    assert.match(notice, /^MIT License/);
    assert.match(notice, /Copyright \(c\) 2026 Jérémy Perret/);
    for (const file of ['js/mascot.js', 'vendor/bloub/engine.js', 'vendor/bloub/solid.js']) {
      assert.equal(readFileSync(join(REPO, root, file), 'utf8'), readFileSync(join(REPO, 'desktop/ui', file), 'utf8'), `${root}/${file}`);
    }
  }
  assert.doesNotMatch(readFileSync(join(REPO, 'desktop/ui/vendor/bloub/engine.js'), 'utf8'), /@solidjs|from"solid-js"/, 'no framework behind it');
});

test('animated bot mascots blink and move on one shared loop that sleeps when nothing is watching', async () => {
  const { mountMascot, mascotSvg } = await import('../js/mascot.js');
  const keep = { document: globalThis.document, requestAnimationFrame: globalThis.requestAnimationFrame, IntersectionObserver: globalThis.IntersectionObserver, matchMedia: globalThis.matchMedia };
  let queue = [];
  let requested = 0;
  let now = 0;
  let watcher = null;
  const listeners = new Map();
  const env = { hidden: false, focused: true, reduced: false };
  globalThis.document = {
    get hidden() { return env.hidden; },
    hasFocus: () => env.focused,
    addEventListener: (type, handler) => listeners.set(type, handler),
    documentElement: { addEventListener() {} },
  };
  globalThis.requestAnimationFrame = (callback) => {
    requested += 1;
    queue.push(callback);
    return requested;
  };
  globalThis.IntersectionObserver = class {
    constructor(callback) { watcher = callback; }
    observe() {}
    unobserve() {}
  };
  globalThis.matchMedia = () => ({ matches: env.reduced });
  const advance = (ms) => {
    const end = now + ms;
    while (now < end) {
      now += 16;
      const due = queue;
      queue = [];
      for (const callback of due) callback(now);
    }
  };
  const fakeEl = () => {
    const nodes = new Map();
    return {
      innerHTML: '',
      nodes,
      addEventListener() {},
      removeEventListener() {},
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 32, height: 32 }),
      querySelector(selector) {
        if (!nodes.has(selector)) nodes.set(selector, { attrs: {}, sets: 0, setAttribute(name, value) { this.attrs[name] = value; this.sets += 1; } });
        return nodes.get(selector);
      },
    };
  };
  try {
    const bot = { id: 1, avatarSeed: 'blinker', avatarColor: '#3b93f0' };

    const one = fakeEl();
    const mounted = mountMascot(one, bot, { mood: 'idle', size: 40 });
    assert.match(one.innerHTML, /data-eye="0"[^>]*transform="matrix\(/, 'the first frame is drawn at once');
    const heights = [];
    for (let at = 0; at < 750; at += 1) {
      advance(16);
      const parts = /matrix\(([^)]*)\)/.exec(one.nodes.get('[data-eye="0"]').attrs.transform);
      if (parts) {
        const [, b, c, d] = parts[1].split(',').map(Number);
        heights.push(Math.hypot(b, d));
      }
    }
    assert.ok(Math.min(...heights) < Math.max(...heights) * 0.5, 'within twelve simulated seconds the eyes close and open again');
    mounted.destroy();
    advance(64);

    const crowd = Array.from({ length: 50 }, (_, at) => fakeEl());
    const handles = crowd.map((el, at) => mountMascot(el, { id: at, avatarSeed: `seed-${at}` }, { mood: 'waiting', size: 48 }));
    advance(16);
    requested = 0;
    advance(160);
    assert.equal(requested, 10, 'fifty mascots share one animation frame request per frame');
    assert.ok(crowd.every((el) => el.nodes.get('[data-body]').sets > 5), 'every one of them was drawn');

    const before = crowd.map((el) => el.nodes.get('[data-body]').sets);
    watcher(crowd.map((el) => ({ target: el, isIntersecting: false })));
    advance(160);
    requested = 0;
    advance(160);
    assert.equal(requested, 0, 'nothing is requested while every mascot is off screen');
    const parked = crowd.map((el) => el.nodes.get('[data-body]').sets);
    assert.ok(parked.every((sets, at) => sets - before[at] <= 2), 'off-screen mascots are not drawn');
    watcher([{ target: crowd[0], isIntersecting: true }]);
    advance(160);
    assert.ok(crowd[0].nodes.get('[data-body]').sets > parked[0] + 5, 'a mascot that scrolls into view moves again');
    assert.equal(crowd[1].nodes.get('[data-body]').sets, parked[1], 'the ones still hidden stay still');
    watcher(crowd.map((el) => ({ target: el, isIntersecting: true })));

    env.hidden = true;
    advance(64);
    requested = 0;
    advance(160);
    assert.equal(requested, 0, 'a hidden window stops the loop');
    env.hidden = false;
    listeners.get('visibilitychange')();
    requested = 0;
    advance(160);
    assert.ok(requested >= 9, 'and showing it again resumes');

    const rate = (el, ms) => {
      const start = el.nodes.get('[data-body]').sets;
      advance(ms);
      return (el.nodes.get('[data-body]').sets - start) / 2;
    };
    const full = rate(crowd[2], 960);
    env.focused = false;
    const blurred = rate(crowd[2], 960);
    env.focused = true;
    assert.ok(full >= 55, 'a focused window draws at the screen rate');
    assert.ok(blurred >= 25 && blurred <= 35, 'an unfocused window is capped near 30 fps');
    handles.forEach((handle) => handle.destroy());
    advance(64);

    const small = fakeEl();
    const tiny = mountMascot(small, bot, { size: 16 });
    assert.ok(rate(small, 960) <= 16, 'a sidebar-sized mascot runs at a lower rate');
    tiny.destroy();
    advance(64);

    const gone = fakeEl();
    const mortal = mountMascot(gone, bot, { size: 48 });
    advance(160);
    mortal.destroy();
    advance(32);
    const settled = gone.nodes.get('[data-body]').sets;
    requested = 0;
    advance(320);
    assert.equal(gone.nodes.get('[data-body]').sets, settled, 'a destroyed mascot is not drawn again');
    assert.equal(requested, 0, 'and it leaves no loop behind');

    env.reduced = true;
    const still = fakeEl();
    const calm = mountMascot(still, bot, { mood: 'working', size: 32 });
    assert.equal(still.innerHTML, mascotSvg(bot, 'working', 32), 'reduced motion keeps the still drawing');
    requested = 0;
    advance(160);
    assert.equal(requested, 0, 'and asks for no frames');
    calm.setMood('asleep');
    assert.equal(still.innerHTML, mascotSvg(bot, 'asleep', 32));
    env.reduced = false;
  } finally {
    Object.assign(globalThis, keep);
  }
});

function botView(overrides) {
  return {
    id: 1,
    name: 'Triage',
    agent: 'claude',
    model: null,
    effort: null,
    folder: '/w/api',
    memory: true,
    autonomy: 'askBefore',
    effectiveAutonomy: 'askBefore',
    triggers: { manual: true, schedules: [{ kind: 'daily', at: 540 }] },
    connectors: [],
    dailyCap: 5_000_000,
    missed: 'skip',
    enabled: true,
    pausedUntil: null,
    avatarSeed: 'abc123',
    avatarColor: null,
    avatarStyle: 'flat',
    running: false,
    waiting: null,
    last: null,
    spentToday: 0,
    updatedAt: 1,
    instructions: 'Triage the inbox',
    history: [],
    ...overrides,
  };
}

test('a bot mood follows what it is doing: approval, running, paused, failed, recently done, else idle', async () => {
  const { botMood } = await import('../js/bots.js');
  assert.equal(botMood(botView({ waiting: 4, running: true }), NOW), 'waiting');
  assert.equal(botMood(botView({ running: true }), NOW), 'working');
  assert.equal(botMood(botView({ enabled: false }), NOW), 'asleep');
  assert.equal(botMood(botView({ pausedUntil: NOW + 1000 }), NOW), 'asleep');
  assert.equal(botMood(botView({ last: { result: 'failed', at: NOW - 1000 } }), NOW), 'failed');
  assert.equal(botMood(botView({ last: { result: 'done', at: NOW - 60_000, ended: NOW - 30_000 } }), NOW), 'responded');
  assert.equal(botMood(botView({ last: { result: 'done', at: NOW - 3_600_000, ended: NOW - 3_500_000 } }), NOW), 'idle');
  assert.equal(botMood(botView(), NOW), 'idle');
});

test('the daily cap is typed in dollars and sent in exact micro-dollars', async () => {
  const { parseCap, capText, draftOf, emptyForm } = await import('../js/bots.js');
  assert.deepEqual(parseCap(''), { micros: null });
  assert.deepEqual(parseCap('5'), { micros: 5_000_000 });
  assert.deepEqual(parseCap('$2.50'), { micros: 2_500_000 });
  assert.deepEqual(parseCap('0.000001'), { micros: 1 });
  assert.deepEqual(parseCap('19.99'), { micros: 19_990_000 });
  assert.ok(parseCap('0').error);
  assert.ok(parseCap('abc').error);
  assert.ok(parseCap('-1').error);
  assert.ok(parseCap('1.2.3').error);
  assert.ok(parseCap('1234567890').error);
  assert.equal(capText(2_500_000), '2.50');
  assert.equal(capText(null), '');
  const form = { ...emptyForm('claude', '/w'), name: 'a', instructions: 'go', cap: '2.50' };
  assert.equal(draftOf(form).dailyCap, 2_500_000);
  assert.equal(draftOf(form).check, null);
  const check = { command: './watch.sh', timeoutSecs: 60 };
  const { formOf } = await import('../js/bots.js');
  const bot = { ...form, triggers: { manual: true, schedules: [] }, dailyCap: null, check };
  assert.deepEqual(draftOf(formOf(bot)).check, check, 'editing a bot in the app keeps the check set from the command line');
});

test('the bot form is validated with the same limits as the core, and names the field to focus', async () => {
  const bots = await import('../js/bots.js');
  const core = rust('src/bots.rs');
  const limit = (name) => Number(core.match(new RegExp(`pub const ${name}: usize = ([0-9_ *]+);`))[1].replace(/_/g, '').split('*').reduce((a, b) => a * Number(b), 1));
  assert.equal(bots.MAX_BOTS, limit('MAX_BOTS'));
  assert.equal(bots.MAX_BOT_NAME, limit('MAX_NAME_CHARS'));
  assert.equal(bots.MAX_BOT_FOLDER, limit('MAX_FOLDER_CHARS'));
  assert.equal(bots.MAX_BOT_INSTRUCTIONS_BYTES, limit('MAX_INSTRUCTIONS_BYTES'));
  assert.equal(bots.MAX_BOT_SCHEDULES, limit('MAX_SCHEDULES'));
  const ok = { ...bots.emptyForm('claude', '/w'), name: 'Triage', instructions: 'go' };
  assert.equal(bots.validateForm(ok, []), null);
  assert.equal(bots.validateForm({ ...ok, name: ' ' }, []).field, 'name');
  assert.equal(bots.validateForm({ ...ok, name: 'x'.repeat(61) }, []).field, 'name');
  assert.equal(bots.validateForm({ ...ok, name: 'TRIAGE' }, [botView()]).field, 'name');
  assert.equal(bots.validateForm({ ...ok, name: 'TRIAGE' }, [botView()], 1), null, 'a bot may keep its own name');
  assert.equal(bots.validateForm(ok, Array.from({ length: 50 }, (_, id) => botView({ id: id + 10, name: `b${id}` }))).field, 'name');
  assert.equal(bots.validateForm({ ...ok, instructions: '' }, []).field, 'instructions');
  assert.equal(bots.validateForm({ ...ok, instructions: 'é'.repeat(16_385) }, []).field, 'instructions', 'the limit counts bytes');
  assert.equal(bots.validateForm({ ...ok, folder: '' }, []).field, 'folder');
  assert.equal(bots.validateForm({ ...ok, cap: '0' }, []).field, 'cap');
  const scheduled = { ...ok, scheduled: true };
  assert.equal(bots.validateForm({ ...scheduled, schedules: [{ kind: 'weekdays', time: '09:00', days: [], hours: 6 }] }, []).field, 'days-0');
  assert.equal(bots.validateForm({ ...scheduled, schedules: [{ kind: 'daily', time: '25:00', days: [], hours: 6 }] }, []).field, 'time-0');
  assert.equal(bots.validateForm({ ...scheduled, schedules: [{ kind: 'every', time: '09:00', days: [], hours: 0 }] }, []).field, 'hours-0');
  assert.equal(bots.validateForm({ ...scheduled, schedules: Array.from({ length: 9 }, () => ({ kind: 'daily', time: '09:00', days: [], hours: 6 })) }, []).field, 'schedule');
});

test('every bot action is one message of the protocol and a draft carries every field', async () => {
  const bots = await import('../js/bots.js');
  assert.deepEqual(bots.botsMessage(), { type: 'bots' });
  assert.deepEqual(bots.botMessage(3), { type: 'bot', id: 3 });
  assert.deepEqual(bots.runBotMessage(3), { type: 'runBot', id: 3 });
  assert.deepEqual(bots.pauseBotMessage(3), { type: 'pauseBot', id: 3 });
  assert.deepEqual(bots.resumeBotMessage(3), { type: 'resumeBot', id: 3 });
  assert.deepEqual(bots.approveBotMessage(3), { type: 'approveBot', id: 3 });
  assert.deepEqual(bots.denyBotMessage(3), { type: 'denyBot', id: 3 });
  assert.deepEqual(bots.deleteBotMessage(3), { type: 'deleteBot', id: 3 });
  assert.deepEqual(bots.chatMessage(3), { type: 'botChat', id: 3, limit: 50 });
  assert.deepEqual(bots.sayMessage(3, '  hi  '), { type: 'botSay', id: 3, text: 'hi' });
  assert.deepEqual(bots.clearChatMessage(3), { type: 'botChatClear', id: 3 });
  assert.deepEqual(bots.avatarMessage(3, { seed: 's', color: null, style: 'flat' }), { type: 'setBotAvatar', id: 3, seed: 's', color: null, style: 'flat' });
  const form = bots.formOf(botView());
  const draft = bots.saveBotMessage(form).bot;
  assert.deepEqual(Object.keys(draft).sort(), ['agent', 'autonomy', 'check', 'connectors', 'dailyCap', 'effort', 'folder', 'instructions', 'memory', 'missed', 'model', 'name', 'triggers']);
  assert.deepEqual(bots.updateBotMessage(1, form), { type: 'updateBot', id: 1, bot: draft });
  assert.deepEqual(draft.triggers, { manual: true, schedules: [{ kind: 'daily', at: 540 }] });
  assert.deepEqual(bots.draftOf({ ...form, scheduled: false }).triggers, { manual: true, schedules: [] });
});

test('the chat is blocked while the bot thinks, waits for you or is paused, and replies merge by id', async () => {
  const bots = await import('../js/bots.js');
  const asked = { id: 1, author: 'user', text: 'hi', status: 'done', at: 1 };
  const waiting = { id: 2, author: 'bot', text: '', status: 'thinking', at: 2 };
  const answer = { id: 2, author: 'bot', text: 'hello', status: 'done', at: 3 };
  assert.equal(bots.thinking([asked, waiting]), true);
  assert.equal(bots.chatBlocked(botView(), [asked, waiting]), true);
  assert.equal(bots.chatBlocked(botView(), [asked, answer]), false);
  assert.equal(bots.chatBlocked(botView({ waiting: 9 }), [asked, answer]), true);
  assert.equal(bots.chatBlocked(botView({ enabled: false }), [asked, answer]), true);
  assert.equal(bots.chatHint(botView({ waiting: 9 }), []), 'Approve or deny what the bot asked first');
  const merged = bots.mergeChat([asked, waiting], [answer]);
  assert.deepEqual(merged.map((message) => message.text), ['hi', 'hello']);
  assert.deepEqual(bots.mergeChat([asked], []), []);
  assert.equal(bots.mergeChat(Array.from({ length: 120 }, (_, id) => ({ id, author: 'user', text: '', status: 'done', at: id })), [{ id: 200, author: 'bot', text: '', status: 'done', at: 200 }]).length, 100, 'the cache stays bounded');
  assert.ok(bots.validateSay('   '));
  assert.ok(bots.validateSay('x'.repeat(8001)));
  assert.equal(bots.validateSay('ok'), '');
});

test('the bot list line, schedule summary and run totals read the view of the core', async () => {
  const bots = await import('../js/bots.js');
  assert.equal(bots.lastLine(botView({ running: true }), NOW).tone, 'busy');
  assert.equal(bots.lastLine(botView({ waiting: 4 }), NOW).tone, 'waiting');
  assert.equal(bots.lastLine(botView({ enabled: false }), NOW).text, 'Paused');
  assert.equal(bots.lastLine(botView(), NOW).text, 'Never ran');
  assert.equal(bots.lastLine(botView({ last: { result: 'failed', at: NOW - 5000, summary: '' } }), NOW).glyph, '×');
  assert.equal(bots.scheduleLine(botView({ triggers: { manual: true, schedules: [] } }), () => 'x'), 'Manual only');
  assert.equal(bots.scheduleLine(botView({ triggers: { manual: true, schedules: [1, 2, 3] } }), (n) => `s${n}`), 's1 + 2 more');
  const history = [
    { at: NOW - 1000, result: 'done', cost: 2_000_000 },
    { at: NOW - 2000, result: 'failed', cost: 0, unpriced: true },
    { at: NOW - 3000, result: 'skippedCap' },
    { at: NOW - 3500, result: 'skippedCheck' },
    { at: NOW - 40 * 86_400_000, result: 'done', cost: 9_000_000 },
  ];
  const totals = bots.runTotals(botView({ history }), NOW);
  assert.equal(totals.runs, 5);
  assert.equal(totals.done, 2);
  assert.equal(totals.failed, 1);
  assert.equal(totals.skipped, 2);
  assert.equal(totals.cost, 2_000_000, 'only the last 30 days count');
  assert.equal(totals.unpriced, true);
  assert.equal(bots.needsCount([botView(), botView({ id: 2, waiting: 1 })]), 1);
});

test('the Bots page is wired as a tab, a sidebar section and a view, and Settings points to it', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  const settings = readFileSync(join(REPO, 'desktop/ui/js/settings.js'), 'utf8');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(main, /bots: \{ label: t\('Bots'\), icon: ICON_BOT, render: showBots, badge: botsBadge, tab: botsTab \}/);
  assert.match(main, /case 'bots':\n\s*onBots\(message\);/);
  assert.match(main, /case 'bot':\n\s*onBot\(message\);/);
  assert.match(main, /case 'botChat':\n\s*onBotChat\(message\);/);
  assert.match(main, /watchBotAgents\(message\.agents\);/, 'the list is fetched again when the agents change');
  assert.match(html, /<section id="bots-view" class="bots" hidden><\/section>/);
  assert.match(html, /<section id="bots-section"[^>]*>\s*<button id="open-bots"[^>]*><\/button>\s*<div id="bots-nav"[^>]*><\/div>\s*<\/section>/);
  assert.match(view, /export const BOTS_REFRESH_MS|BOTS_REFRESH_MS/);
  assert.match(view, /Date\.now\(\) - lastAsk > BOTS_REFRESH_MS/, 'the list is polled while the page is open');
  assert.match(view, /destroy\(\)/, 'every mounted mascot is destroyed before a repaint');
  assert.match(view, /chat\.input\.disabled = blocked;/);
  assert.match(view, /disabled: style === 'plush'/, 'plush stays disabled until a renderer exists');
  assert.match(settings, /function routinesMovedSection\(\)/);
  assert.ok(!existsSync(join(REPO, 'desktop/ui/js/routinesview.js')), 'routines live in the Bots page now');
});

test('the Bots screen is in Portuguese, including the messages of the core', async () => {
  const { PT, HUB, translateHub } = await import('../js/i18n.js');
  for (const text of ['Bots', 'New bot', 'Run now', 'Running…', 'Approve', 'Deny', 'Open agent session', 'Own folder only', 'Avatars: bloub (MIT)', 'Thinking…', 'No bots yet', 'Open Bots']) assert.ok(Object.hasOwn(PT, text), text);
  assert.ok(HUB.length > 0);
  for (const message of ['give the bot a name', 'there is already a bot with that name', 'the bot is still answering the last message', 'this bot is paused; resume it to talk to it', 'the daily spending cap must be more than zero']) {
    const translated = translateHub ? translateHub(message) : null;
    assert.ok(HUB.some(([pattern]) => pattern.test(message)), message);
    if (translated) assert.notEqual(translated, message);
  }
});

function groupView(overrides) {
  return { id: 1, name: 'Content team', instructions: '', members: [1, 2, 3], lead: 3, archived: false, spentToday: 0, working: [], queued: 0, createdAt: 1, updatedAt: 1, ...overrides };
}

test('the group limits match the core and the form is validated with a field to focus', async () => {
  const groups = await import('../js/groups.js');
  const core = rust('src/groups.rs');
  const limit = (name) => Number(core.match(new RegExp(`pub const ${name}: usize = ([0-9_ *]+);`))[1].replace(/_/g, '').split('*').reduce((a, b) => a * Number(b), 1));
  assert.equal(groups.MAX_GROUPS, limit('MAX_GROUPS'));
  assert.equal(groups.MAX_GROUP_MEMBERS, limit('MAX_MEMBERS'));
  assert.equal(groups.MAX_GROUP_NAME, limit('MAX_NAME_CHARS'));
  assert.equal(groups.MAX_GROUP_INSTRUCTIONS_BYTES, limit('MAX_INSTRUCTIONS_BYTES'));
  const bots = [1, 2, 3, 4].map((id) => botView({ id, name: `b${id}` }));
  const ok = { ...groups.emptyGroupForm(), name: 'Crew', members: [1, 2], lead: 2 };
  assert.equal(groups.validateGroupForm(ok, [], bots), null);
  assert.equal(groups.validateGroupForm({ ...ok, name: ' ' }, [], bots).field, 'name');
  assert.equal(groups.validateGroupForm({ ...ok, name: 'x'.repeat(61) }, [], bots).field, 'name');
  assert.equal(groups.validateGroupForm({ ...ok, name: 'CREW' }, [groupView({ name: 'crew', id: 9 })], bots).field, 'name');
  assert.equal(groups.validateGroupForm({ ...ok, name: 'CREW' }, [groupView({ name: 'crew', id: 9 })], bots, 9), null, 'a group may keep its own name');
  assert.equal(groups.validateGroupForm(ok, Array.from({ length: 50 }, (_, id) => groupView({ id: id + 10, name: `g${id}` })), bots).field, 'name');
  assert.equal(groups.validateGroupForm({ ...ok, instructions: 'é'.repeat(8_193) }, [], bots).field, 'instructions', 'the limit counts bytes');
  assert.equal(groups.validateGroupForm({ ...ok, members: [], lead: null }, [], bots).field, 'members');
  assert.equal(groups.validateGroupForm({ ...ok, members: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13], lead: null }, [], bots).field, 'members');
  assert.equal(groups.validateGroupForm({ ...ok, members: [1, 99], lead: null }, [], bots).field, 'members');
  assert.equal(groups.validateGroupForm({ ...ok, lead: 4 }, [], bots).field, 'lead');
  const form = { ...ok };
  groups.toggleMember(form, 2);
  assert.deepEqual([form.members, form.lead], [[1], null], 'removing the lead clears it');
  const full = { ...groups.emptyGroupForm(), members: Array.from({ length: 12 }, (_, id) => id + 1) };
  groups.toggleMember(full, 50);
  assert.equal(full.members.length, 12, 'the member cap holds');
  assert.deepEqual(groups.filterBots(bots, ' B2 ').map((bot) => bot.id), [2]);
  assert.equal(groups.filterBots(bots, '').length, 4);
});

test('every group action sends the message the core reads', async () => {
  const groups = await import('../js/groups.js');
  const form = { name: ' Crew ', instructions: ' work ', members: [1, 2], lead: 2 };
  assert.deepEqual(groups.groupsMessage(), { type: 'groups' });
  assert.deepEqual(groups.groupMessage(3), { type: 'group', id: 3, limit: 50 });
  assert.deepEqual(groups.saveGroupMessage(form), { type: 'saveGroup', group: { name: 'Crew', instructions: 'work', members: [1, 2], lead: 2 } });
  assert.deepEqual(groups.saveGroupMessage({ ...form, lead: null }), { type: 'saveGroup', group: { name: 'Crew', instructions: 'work', members: [1, 2] } });
  assert.deepEqual(groups.updateGroupMessage(3, form), { type: 'updateGroup', id: 3, group: { name: 'Crew', instructions: 'work', members: [1, 2], clearLead: false, lead: 2 } });
  assert.deepEqual(groups.updateGroupMessage(3, { ...form, lead: null }), { type: 'updateGroup', id: 3, group: { name: 'Crew', instructions: 'work', members: [1, 2], clearLead: true } });
  assert.deepEqual(groups.deleteGroupMessage(3), { type: 'deleteGroup', id: 3 });
  assert.deepEqual(groups.archiveGroupMessage(3), { type: 'archiveGroup', id: 3 });
  assert.deepEqual(groups.restoreGroupMessage(3), { type: 'restoreGroup', id: 3 });
  assert.deepEqual(groups.groupSayMessage(3, '  @everyone hi  '), { type: 'groupSay', id: 3, text: '@everyone hi' });
  assert.deepEqual(groups.groupChatClearMessage(3), { type: 'groupChatClear', id: 3 });
  const protocol = rust('src/pwa/protocol.rs');
  for (const kind of ['Groups', 'Group', 'SaveGroup', 'UpdateGroup', 'DeleteGroup', 'ArchiveGroup', 'RestoreGroup', 'GroupSay', 'GroupChatClear']) assert.match(protocol, new RegExp(`${kind}[ {,]`), kind);
  assert.deepEqual(groups.groupFormOf(groupView({ lead: null })), { name: 'Content team', instructions: '', members: [1, 2, 3], lead: null });
});

test('the mention picker filters members and everyone as you type, and inserts the pick', async () => {
  const groups = await import('../js/groups.js');
  const members = [botView({ id: 1, name: 'Researcher' }), botView({ id: 2, name: 'Writer' }), botView({ id: 3, name: 'Dependency watch' })];
  assert.deepEqual(groups.mentionOptions('hello', members), []);
  assert.deepEqual(groups.mentionOptions('hello @', members).map((option) => option.name), ['everyone', 'Researcher', 'Writer', 'Dependency watch']);
  assert.deepEqual(groups.mentionOptions('@w', members).map((option) => option.key), ['bot-2']);
  assert.deepEqual(groups.mentionOptions('@EVE', members).map((option) => option.key), ['everyone']);
  assert.deepEqual(groups.mentionOptions('@tod', members).map((option) => option.key), ['everyone'], 'todos reaches all too');
  assert.deepEqual(groups.mentionOptions('@dependency w', members).map((option) => option.key), ['bot-3'], 'names with spaces');
  assert.deepEqual(groups.mentionOptions('@zzz', members), []);
  assert.deepEqual(groups.mentionOptions('mail@w', members), [], 'an @ inside a word is not a mention');
  assert.equal(groups.insertMention('hi @wr', 'Writer'), 'hi @Writer ');
  assert.equal(groups.insertMention('@', 'everyone'), '@everyone ');
  assert.deepEqual(groups.mentionSegments('@everyone draft, @Writer please mail@x', members).map((part) => [part.text, part.mention]), [['@everyone', true], [' draft, ', false], ['@Writer', true], [' please mail@x', false]]);
  assert.equal(groups.mentionSegments('@Dependency watch go', members)[0].bot.id, 3);
  assert.deepEqual(groups.mentionSegments('@Writers', members).map((part) => part.mention), [false], 'the name must end at a word boundary');
});

test('the group avatar shows up to three faces in a row, then a grid with the rest counted', async () => {
  const groups = await import('../js/groups.js');
  assert.deepEqual(groups.groupFace([1, 2]), { layout: 'row', ids: [1, 2], more: 0 });
  assert.deepEqual(groups.groupFace([1, 2, 3]), { layout: 'row', ids: [1, 2, 3], more: 0 });
  assert.deepEqual(groups.groupFace([1, 2, 3, 4, 5, 6]), { layout: 'grid', ids: [1, 2, 3], more: 3 });
  const bots = [botView({ id: 1 }), botView({ id: 3 })];
  assert.deepEqual(groups.membersOf(groupView(), bots).map((bot) => bot.id), [1, 3], 'removed bots are skipped');
});

test('a group message shows the mood of its bot, and the chat locks while sending or archived', async () => {
  const groups = await import('../js/groups.js');
  const base = { id: 1, at: NOW, author: 'bot', text: 'x', status: 'done' };
  assert.equal(groups.messageMood({ ...base, status: 'thinking' }, NOW), 'working');
  assert.equal(groups.messageMood({ ...base, status: 'failed' }, NOW), 'failed');
  assert.equal(groups.messageMood({ ...base, status: 'queued' }, NOW), 'idle');
  assert.equal(groups.messageMood(base, NOW + 1_000), 'responded');
  assert.equal(groups.messageMood(base, NOW + 60_000), 'idle');
  assert.equal(groups.groupChatBlocked(groupView(), false), false);
  assert.equal(groups.groupChatBlocked(groupView(), true), true);
  assert.equal(groups.groupChatBlocked(groupView({ archived: true }), false), true);
  assert.ok(groups.groupChatHint(groupView({ archived: true })));
  assert.equal(groups.groupChatHint(groupView()), '');
  assert.ok(groups.validateGroupSay('  '));
  assert.ok(groups.validateGroupSay('x'.repeat(8_001)));
  assert.equal(groups.validateGroupSay('@everyone hi'), '');
  assert.equal(groups.groupLine(groupView(), [botView({ id: 3, name: 'Editor' })]), '3 members · lead: Editor · @everyone reaches all');
  assert.equal(groups.groupLine(groupView({ members: [1], lead: null }), []), '1 member · @everyone reaches all');
});

test('a chat broadcast only counts for the open group, and the sidebar hides archived groups', async () => {
  const groups = await import('../js/groups.js');
  assert.equal(groups.groupChatApplies(3, { id: 3, messages: [] }), true);
  assert.equal(groups.groupChatApplies(3, { id: 4, messages: [] }), false);
  assert.equal(groups.groupChatApplies(null, { id: 3, messages: [] }), false);
  const list = [groupView({ id: 1 }), groupView({ id: 2, archived: true }), groupView({ id: 3, working: [2] }), groupView({ id: 4, queued: 1 })];
  assert.deepEqual(groups.visibleGroups(list).map((group) => group.id), [1, 3, 4]);
  assert.deepEqual(groups.archivedGroups(list).map((group) => group.id), [2]);
  assert.deepEqual(list.map(groups.groupWorking), [false, false, true, true]);
  assert.deepEqual(groups.groupsOf({ groups: [null, groupView()] }).length, 1);
  assert.deepEqual(groups.groupsOf({}), []);
});

test('the Groups sub-list, editor and chat are wired into the Bots page and speak Portuguese', async () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  const groupsView = readFileSync(join(REPO, 'desktop/ui/js/groupsview.js'), 'utf8');
  assert.match(main, /case 'groups':\n\s*onGroups\(message\);/);
  assert.match(main, /case 'group':\n\s*onGroup\(message\);/);
  assert.match(main, /case 'groupChat':\n\s*if \(onGroupChat\(message\)\) renderBots\(\);/);
  assert.match(view, /nav\.replaceChildren\(\.\.\.rows, \.\.\.create, \.\.\.groupsNav\(\)\);/);
  assert.match(view, /askGroups\(\);/, 'the groups are fetched with the bots');
  assert.match(groupsView, /chat\.input\.disabled = blocked;/, 'the composer is disabled while sending');
  assert.match(groupsView, /role: 'combobox'/);
  assert.match(groupsView, /role: 'listbox'/);
  assert.match(groupsView, /'aria-activedescendant'/);
  const { PT, HUB, translateHub } = await import('../js/i18n.js');
  for (const text of ['Groups', 'New group', 'Create group', 'Archive', 'Restore', 'Search bots', '{name} is busy with another run and will answer next', 'Give the group a name', 'The lead must be one of the members']) assert.ok(Object.hasOwn(PT, text), text);
  for (const message of ['give the group a name', 'there is already a group with that name', 'this group is archived; restore it to talk to it', 'that group no longer exists', 'hand-off limit reached: the bots stop passing work to each other for this request', 'the group has too many answers in progress; wait for some to finish']) {
    assert.ok(HUB.some(([pattern]) => pattern.test(message)), message);
    assert.notEqual(translateHub('pt-BR', message), message, message);
  }
});

const connectorCatalog = () => JSON.parse(rust('src/connectors/catalog.json'));

test('every app of the catalog has a bundled official mark, or is listed as one without', async () => {
  const { CONNECTOR_ICONS, NO_OFFICIAL_MARK, connectorIcon, hasConnectorIcon, iconTone } = await import('../js/connectoricons.js');
  const ids = connectorCatalog().map((entry) => entry.id);
  assert.equal(ids.length, 39);
  for (const id of ids) assert.ok(hasConnectorIcon(id) || NO_OFFICIAL_MARK.includes(id), `no icon and not listed as without one: ${id}`);
  for (const id of NO_OFFICIAL_MARK) assert.ok(ids.includes(id) && !hasConnectorIcon(id), `${id} is listed but has an icon or is not in the catalog`);
  for (const id of Object.keys(CONNECTOR_ICONS)) assert.ok(ids.includes(id), `an icon for an app that is not in the catalog: ${id}`);
  assert.equal(connectorIcon('custom-1'), null);
  for (const key of ['__proto__', 'constructor', 'toString', '', null, undefined]) assert.equal(connectorIcon(key), null, String(key));
  assert.equal(iconTone('#000000'), 'dark');
  assert.equal(iconTone('#FFFFFF'), 'light');
  assert.equal(iconTone('#F24E1E'), 'mid');
  assert.equal(iconTone('not a color'), 'mid');
});

test('the bundled marks are plain path data: nothing from the network, nothing that can run', async () => {
  const { CONNECTOR_ICONS, connectorIcon } = await import('../js/connectoricons.js');
  for (const [id, icon] of Object.entries(CONNECTOR_ICONS)) {
    assert.match(icon.box, /^[\d. ]+$/, `${id} view box`);
    assert.ok(icon.paths.length > 0, id);
    const paints = icon.color ? [icon.color] : icon.paths.map((path) => path[1]);
    for (const paint of paints) assert.match(paint, /^#[0-9A-F]{6}$/, `${id} color`);
    for (const path of icon.paths) assert.match(typeof path === 'string' ? path : path[0], /^[MmLlHhVvCcSsQqTtAaZzeE0-9.,\s-]+$/, `${id} path data`);
    const marked = connectorIcon(id);
    assert.match(marked.markup, /^<svg class="connector-glyph" aria-hidden="true" [^<>]*>(<path d="[^"<>]+" fill="[^"<>]+"\/>)+<\/svg>$/, id);
    assert.doesNotMatch(marked.markup, /script|onload|onerror|href|<image|<use/i, id);
  }
  const mono = connectorIcon('github');
  assert.equal(mono.color, '#181717');
  assert.equal(mono.tone, 'dark');
  const colored = connectorIcon('slack');
  assert.equal(colored.color, null, 'a mark with several colors keeps each of them');
  assert.match(colored.markup, /fill="#E3066A"/);
});

test('the sources note lists every app, the license and that the marks are trademarks', () => {
  const note = readFileSync(join(REPO, 'desktop/ui/vendor/connectoricons/SOURCES.md'), 'utf8');
  for (const entry of connectorCatalog()) assert.ok(note.includes(`| ${entry.id} |`), entry.id);
  assert.match(note, /CC0 1\.0/);
  assert.match(note, /trademark of its owner/);
});

test('the catalog is searched by name, id and category, and filtered by category chip', async () => {
  const { ALL_CATEGORIES, categoriesOf, filterCatalog } = await import('../js/connectors.js');
  const catalog = connectorCatalog();
  assert.equal(filterCatalog(catalog, '', ALL_CATEGORIES).length, 39);
  assert.deepEqual(filterCatalog(catalog, 'git', ALL_CATEGORIES).map((entry) => entry.id), ['github', 'gitlab']);
  assert.deepEqual(filterCatalog(catalog, '  GITHUB ', ALL_CATEGORIES).map((entry) => entry.id), ['github']);
  assert.deepEqual(filterCatalog(catalog, 'jira', ALL_CATEGORIES).map((entry) => entry.id), ['atlassian'].filter((id) => catalog.find((entry) => entry.id === id).name.toLowerCase().includes('jira')));
  assert.deepEqual(filterCatalog(catalog, '', 'search').map((entry) => entry.id), ['exa', 'firecrawl', 'apify']);
  assert.deepEqual(filterCatalog(catalog, 'fire', 'search').map((entry) => entry.id), ['firecrawl']);
  assert.deepEqual(filterCatalog(catalog, 'fire', 'payments'), []);
  assert.ok(filterCatalog(catalog, 'project management', ALL_CATEGORIES).every((entry) => entry.category === 'project_management'));
  const categories = categoriesOf(catalog);
  assert.equal(categories.length, 15);
  assert.deepEqual(categories.slice(0, 3), ['developer', 'project_management', 'productivity']);
  const known = new Set(rust('src/connectors.rs').match(/pub enum Category \{([\s\S]*?)\n\}/)[1].match(/\w+/g).map((name) => name.replace(/([a-z])([A-Z])/g, '$1_$2').toLowerCase()));
  for (const category of categories) assert.ok(known.has(category), category);
});

test('a connection decides the state of its card, and only connected ones count as working', async () => {
  const { connectorState, isWorking, needsLoginCount, workingCount } = await import('../js/connectors.js');
  const make = (id, status) => ({ id, name: id, status });
  const all = [make('a', 'connected'), make('b', 'needs_login'), make('c', 'disabled'), make('d', 'connected')];
  assert.equal(connectorState(null), 'available');
  assert.deepEqual(all.map(connectorState), ['working', 'needsLogin', 'off', 'working']);
  assert.equal(workingCount(all), 2, 'needs login and turned off ones are not counted');
  assert.equal(needsLoginCount(all), 1);
  assert.equal(workingCount([]), 0);
  assert.equal(isWorking(all[1]), false);
  assert.match(rust('src/connectors/connections.rs'), /#\[serde\(rename_all = "snake_case"\)\]\npub enum Status \{\n    Connected,\n    NeedsLogin,\n    Disabled,/);
});

test('every connector action sends the message of the phone protocol, and nothing else', async () => {
  const { connectMessage, connectorsMessage, disconnectMessage, enabledMessage, testMessage } = await import('../js/connectors.js');
  const protocol = rust('src/pwa/protocol.rs');
  const literals = [
    [connectorsMessage(), '{"type":"connectors"}'],
    [connectMessage({ id: 'github' }), '{"type":"connectConnector","id":"github"}'],
    [connectMessage({ url: 'https://x.example.com/mcp', name: 'Mine', auth: 'api_key', apiKey: 'k', header: 'X-Key' }), '{"type":"connectConnector","url":"https://x.example.com/mcp","name":"Mine","auth":"api_key","apiKey":"k","header":"X-Key"}'],
    [disconnectMessage('github'), '{"type":"disconnectConnector","id":"github"}'],
    [enabledMessage('github', false), '{"type":"setConnectorEnabled","id":"github","enabled":false}'],
    [testMessage('github'), '{"type":"testConnector","id":"github"}'],
  ];
  for (const [message, text] of literals) {
    assert.equal(JSON.stringify(message), text);
    assert.ok(protocol.includes(`r#"${text}"#`), `the core does not parse ${text}`);
  }
  assert.deepEqual(connectMessage({ id: 'exa', apiKey: '', header: '', name: '' }), { type: 'connectConnector', id: 'exa' }, 'empty fields are not sent');
});

test('only computers with the connectors are asked, and an older remote computer is sent nothing', async (context) => {
  const { connectorsCapable, CONNECTORS_SINCE } = await import('../js/connectors.js');
  assert.equal(connectorsCapable('0.2.50', false), true, 'this computer always has them');
  assert.equal(connectorsCapable('0.2.50', true), false);
  assert.equal(connectorsCapable('', true), false);
  assert.equal(connectorsCapable(CONNECTORS_SINCE, true), true);
  assert.equal(connectorsCapable('0.3.0', true), true);
  const { asked, connectors } = await paintConnectors(context);
  connectors.initConnectors({ capable: () => false });
  connectors.askConnectors();
  assert.deepEqual(asked, [], 'nothing is sent to an older computer');
  connectors.initConnectors({ capable: () => true });
  connectors.askConnectors();
  assert.deepEqual(asked, [{ type: 'connectors' }]);
});

test('the used-by text, the clocks and the sign-in check follow what the core says', async () => {
  const { agoText, botsUsing, clockText, loginBaseline, loginDone, loginLeft, usedByText, LOGIN_WAIT_MS } = await import('../js/connectors.js');
  const bots = [{ id: 1, name: 'Triage', connectors: ['github', 'linear'] }, { id: 2, name: 'Watch', connectors: ['github'] }, { id: 3, name: 'Docs', connectors: ['github'] }, { id: 4, name: 'Idle' }];
  assert.equal(botsUsing(bots, 'github').length, 3);
  assert.deepEqual(usedByText(bots, 'github'), { main: '3 bots', names: 'Triage, Watch +1' });
  assert.deepEqual(usedByText(bots, 'linear'), { main: '1 bot', names: 'Triage' });
  assert.deepEqual(usedByText(bots, 'sentry'), { main: 'No bots yet', names: 'turn it on in a bot' });
  assert.equal(agoText(30_000), 'just now');
  assert.equal(agoText(5 * 60_000), '5 min ago');
  assert.equal(agoText(3 * 3_600_000), '3 h ago');
  assert.equal(agoText(50 * 3_600_000), '2 d ago');
  assert.equal(clockText(292_000), '4:52');
  assert.equal(clockText(5_000), '0:05');
  assert.equal(loginLeft(1000, 1000), LOGIN_WAIT_MS);
  assert.equal(loginLeft(1000, 1000 + LOGIN_WAIT_MS + 9), 0);
  const known = { id: 'linear', status: 'needs_login', updatedAt: 5 };
  assert.equal(loginDone([], 'linear', null), false);
  assert.equal(loginDone([{ ...known, status: 'connected' }], 'linear', null), true);
  assert.equal(loginDone([known], 'linear', loginBaseline([known], 'linear')), false, 'still needs login');
  assert.equal(loginDone([{ ...known, status: 'connected', updatedAt: 9 }], 'linear', loginBaseline([known], 'linear')), true);
  assert.equal(loginDone([{ ...known, status: 'connected' }], 'linear', { status: 'connected', updatedAt: 5 }), false, 'the old connection is not a new login');
});

test('the toggles of the bot editor change only the connectors of the bot and save through updateBot', async () => {
  const { MAX_BOT_CONNECTORS, botCanUseConnectors, botConnectorRows, botConnectorsCount, toggleBotConnector, BOT_CONNECTOR_KINDS } = await import('../js/connectors.js');
  const { formOf, updateBotMessage } = await import('../js/bots.js');
  assert.equal(MAX_BOT_CONNECTORS, Number(rust('src/bots.rs').match(/pub const MAX_CONNECTORS: usize = (\d+);/)[1]), 'the limit of the core');
  assert.deepEqual(BOT_CONNECTOR_KINDS, ['claude', 'codex', 'opencode', 'kilo']);
  const delivers = rust('src/connectors/deliver.rs').match(/pub fn supports\(kind: AgentKind\) -> bool \{\n    matches!\(kind, ([^)]*)\)/)[1].match(/AgentKind::(\w+)/g).map((name) => name.slice(11).toLowerCase());
  assert.deepEqual(BOT_CONNECTOR_KINDS, delivers, 'the kinds that get connectors');
  for (const kind of ['claude', 'codex', 'opencode', 'kilo']) assert.equal(botCanUseConnectors(kind), true, kind);
  for (const kind of ['grok', 'qwen', 'kimi', 'pi', 'cursor', 'kiro', 'antigravity', 'terminal', '']) assert.equal(botCanUseConnectors(kind), false, kind);
  const form = formOf(botView({ id: 7, connectors: ['github'] }));
  form.connectors = toggleBotConnector(form.connectors, 'linear', true);
  assert.deepEqual(updateBotMessage(7, form).bot.connectors, ['github', 'linear']);
  form.connectors = toggleBotConnector(form.connectors, 'github', false);
  assert.deepEqual(updateBotMessage(7, form).bot.connectors, ['linear']);
  assert.deepEqual(toggleBotConnector(['linear'], 'linear', true), ['linear'], 'no duplicates');
  assert.deepEqual(toggleBotConnector(['linear'], 'gone', false), ['linear']);
  const full = Array.from({ length: MAX_BOT_CONNECTORS }, (_, at) => `c${at}`);
  assert.equal(toggleBotConnector(full, 'extra', true).length, MAX_BOT_CONNECTORS, 'never over the limit of the core');
  const connections = [
    { id: 'github', name: 'GitHub', status: 'connected' },
    { id: 'sentry', name: 'Sentry', status: 'needs_login' },
    { id: 'notion', name: 'Notion', status: 'disabled' },
  ];
  const rows = botConnectorRows(connections, ['github', 'removed']);
  assert.deepEqual(rows.map((row) => [row.id, row.state, row.on]), [['github', 'working', true], ['sentry', 'needsLogin', false], ['notion', 'off', false], ['removed', 'gone', true]]);
  assert.deepEqual(botConnectorsCount(rows), { on: 1, of: 1 });
});

test('the bot editor shows toggles for the connectors, a way to connect more and a note for kinds that cannot use them', () => {
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.doesNotMatch(view, /Coming soon|bots-soon/);
  assert.match(view, /if \(!botCanUseConnectors\(form\.agent\)\) \{/);
  assert.match(view, /cannot use connectors yet\. Choose Claude, Codex, OpenCode or Kilo/);
  assert.match(view, /form\.connectors = toggleBotConnector\(form\.connectors, row\.id, on\)/);
  assert.match(view, /actions\.openPage\(CONNECTORS_TAB\)/);
  assert.match(view, /askConnectors\(\);\n\s*painted = '';/, 'the connectors are fetched when the editor opens');
  assert.match(view, /export function onBotsConnectors\(\) \{\n\s*if \(editor && screen\.name === 'edit'/);
  assert.doesNotMatch(css, /\.bots-connectors \{[^}]*opacity/);
  assert.match(css, /\.bots-connector \{/);
});

class ConnectorElement extends FakeElement {
  constructor(tag) {
    super(tag);
    this.value = '';
    this.type = '';
    this.names = new Set();
    this.classList = {
      add: (name) => this.names.add(name),
      remove: (...names) => names.forEach((name) => this.names.delete(name)),
      toggle: () => {},
      contains: (name) => this.names.has(name),
    };
  }

  focus() {}

  select() {}

  remove() {}

  removeEventListener(name) {
    this.listeners.delete(name);
  }

  closest() {
    return null;
  }

  querySelector(selector) {
    const [found] = this.all((node) => (selector.startsWith('.') ? node.className.split(' ').includes(selector.slice(1)) : selector === '[data-clock]' ? node.attributes.has('data-clock') : false));
    return found || null;
  }

  get open() {
    return this.opened === true;
  }

  showModal() {
    this.opened = true;
  }

  close() {
    this.opened = false;
    const listener = this.listeners.get('close');
    this.listeners.delete('close');
    if (listener) listener();
  }
}

async function paintConnectors(context) {
  context.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  const view = new ConnectorElement('section');
  const line = new ConnectorElement('button');
  const dialog = new ConnectorElement('dialog');
  const asked = [];
  const copied = [];
  globalThis.Node = FakeNode;
  globalThis.getComputedStyle = () => ({ getPropertyValue: () => '0ms' });
  globalThis.window = {
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    __TAURI__: { core: { invoke: (_, args) => (asked.push(args.message), Promise.resolve()) } },
    matchMedia: () => ({ matches: false }),
  };
  globalThis.document = {
    activeElement: null,
    createElement: (tag) => {
      const created = new ConnectorElement(tag);
      if (tag === 'template') Object.defineProperty(created, 'innerHTML', { set: (markup) => (created.content = { firstElementChild: new ConnectorElement(markup.slice(1, markup.indexOf(' '))) }) });
      return created;
    },
    createTextNode: (text) => new FakeText(text),
    getElementById: (id) => ({ 'connectors-view': view, 'open-connectors': line, dialog, toasts: Object.assign(new ConnectorElement('div'), { querySelectorAll: () => [] }) })[id],
  };
  Object.defineProperty(globalThis, 'navigator', { value: { clipboard: { writeText: (text) => (copied.push(text), Promise.resolve()) } }, configurable: true });
  const connectors = await import('../js/connectorsview.js');
  const { state } = await import('../js/state.js');
  const pages = await import('../js/connectors.js');
  state.active = pages.CONNECTORS_TAB;
  connectors.forgetConnectors();
  connectors.initConnectors({ capable: () => true, bots: () => [], openPage: () => {} });
  context.after(() => {
    dialog.close();
    state.active = null;
    connectors.forgetConnectors();
    delete globalThis.Node;
    delete globalThis.getComputedStyle;
    delete globalThis.window;
    delete globalThis.document;
    delete globalThis.navigator;
  });
  const byClass = (name, root = view) => root.all((node) => node.className.split(' ').includes(name));
  const press = (root, text) => {
    const [button] = root.all((node) => node.tag === 'button' && node.text.trim() === text);
    assert.ok(button, `no button "${text}"`);
    button.listeners.get('click')({ currentTarget: button, target: button });
  };
  return { connectors, view, line, dialog, asked, copied, byClass, press, state };
}

const connectionOf = (id, status, extra = {}) => ({ id, name: id, url: `https://${id}.example.com/mcp`, transport: 'streamable_http', auth: 'oauth', status, scopes: [], expiresAt: null, createdAt: 1, updatedAt: 10, ...extra });
const listing = (connections) => ({ type: 'connectors', catalog: connectorCatalog(), connections });
const badgeOf = (card) => card.all((node) => node.className.split(' ').includes('connector-badge'))[0].text;
const tileOf = (card) => card.all((node) => node.className.includes('connector-tile'))[0];

test('the Connectors page draws a card per app with the real icon, the auth badge and the state of its connection', async (context) => {
  const { connectors, asked, byClass } = await paintConnectors(context);
  connectors.showConnectors();
  assert.deepEqual(asked, [{ type: 'connectors' }], 'the page asks for the list when it opens');
  assert.equal(byClass('bots-note').length, 1, 'waiting for the answer');
  connectors.onConnectors(listing([connectionOf('github', 'connected', { name: 'GitHub' }), connectionOf('supabase', 'needs_login'), connectionOf('notion', 'disabled')]));
  connectors.renderConnectors();
  assert.equal(byClass('spend-title')[0].text, 'Connectors');
  assert.match(byClass('spend-subtitle')[0].text, /1 connected · 1 needs login/);
  const cards = byClass('connector-card');
  assert.equal(cards.length, 39);
  const card = (id) => cards.find((one) => one.dataset.id === id);
  assert.equal(card('github').dataset.state, 'working');
  assert.equal(card('supabase').dataset.state, 'needsLogin');
  assert.equal(card('notion').dataset.state, 'off');
  assert.equal(card('linear').dataset.state, 'available');
  assert.equal(badgeOf(card('github')), 'OAuth');
  assert.equal(badgeOf(card('exa')), 'No login');
  assert.equal(badgeOf(card('context7')), 'API key');
  const github = tileOf(card('github'));
  assert.match(github.className, /branded/);
  assert.equal(github.attributes.get('data-tone'), 'dark', 'a black mark is drawn in the light text color');
  assert.equal(github.style.cssText, '--brand:#181717');
  assert.doesNotMatch(tileOf(card('slack')).className, /branded/, 'a mark with its own colors is not tinted');
  assert.match(card('supabase').text, /!Needs loginSign in/);
  assert.match(card('github').text, /ConnectedManage/);
  assert.match(card('linear').text, /Not connectedConnect/);
});

test('the sidebar line counts the connectors that work, and leaves out the ones that need login or are off', async (context) => {
  const { connectors, line, state } = await paintConnectors(context);
  connectors.renderConnectorsLine();
  assert.equal(line.children[2].text, '–', 'nothing is known yet');
  connectors.onConnectors(listing([connectionOf('github', 'connected'), connectionOf('linear', 'connected'), connectionOf('sentry', 'needs_login'), connectionOf('notion', 'disabled')]));
  connectors.renderConnectorsLine();
  assert.equal(line.children[1].text, 'Connectors');
  assert.equal(line.children[2].text, '2 on');
  assert.equal(line.attributes.get('aria-label'), 'Connectors · 2 connected');
  assert.equal(line.attributes.get('aria-current'), 'true');
  state.active = null;
  connectors.onConnectors(listing([connectionOf('sentry', 'needs_login')]));
  connectors.renderConnectorsLine();
  assert.equal(line.children[2].text, '–', 'no connector works');
  connectors.initConnectors({ capable: () => false });
  connectors.renderConnectorsLine();
  assert.equal(line.hidden, true, 'hidden for a computer that is too old');
});

test('the page of an older remote computer says so and the catalog is not drawn', async (context) => {
  const { connectors, view, byClass } = await paintConnectors(context);
  connectors.initConnectors({ capable: () => false });
  connectors.renderConnectors();
  assert.equal(byClass('connector-card').length, 0);
  assert.match(view.text, /This computer runs an older Octo/);
});

test('the OAuth dialog goes from start to waiting with a link to copy, and ends when the connection shows up', async (context) => {
  const { connectors, dialog, asked, copied, byClass, press } = await paintConnectors(context);
  connectors.onConnectors(listing([connectionOf('linear', 'needs_login', { updatedAt: 5 })]));
  connectors.connectEntry('linear');
  assert.equal(dialog.open, true);
  assert.ok(dialog.names.has('connector-dialog'));
  assert.match(dialog.text, /You sign in on mcp\.linear\.app\. Octo never sees your password/);
  assert.deepEqual(asked, [], 'nothing is sent before the user continues');
  press(dialog, 'Continue in your browser');
  assert.deepEqual(asked.at(-1), { type: 'connectConnector', id: 'linear' });
  assert.match(dialog.text, /Finish signing in on mcp\.linear\.app/);
  assert.equal(byClass('connector-link', dialog).length, 0, 'the link comes when the core gives it');
  connectors.onConnectorLogin({ type: 'connectorLogin', id: 'linear', url: 'https://linear.app/oauth/authorize?state=1' });
  const link = byClass('connector-link-url', dialog)[0];
  assert.equal(link.attributes.get('value'), 'https://linear.app/oauth/authorize?state=1');
  assert.equal(link.attributes.get('readonly'), '');
  press(dialog, 'Copy');
  assert.deepEqual(copied, ['https://linear.app/oauth/authorize?state=1']);
  context.mock.timers.tick(2000);
  assert.deepEqual(asked.at(-1), { type: 'connectors' }, 'the list is polled while it waits');
  connectors.onConnectors(listing([connectionOf('linear', 'needs_login', { updatedAt: 5 })]));
  assert.match(dialog.text, /Finish signing in/, 'an old connection is not the new login');
  connectors.onConnectors(listing([connectionOf('linear', 'connected', { updatedAt: 99 })]));
  assert.match(dialog.text, /Connected/);
  assert.deepEqual(asked.at(-1), { type: 'testConnector', id: 'linear' }, 'its tools are counted');
  connectors.onConnectorTest({ type: 'connectorTest', id: 'linear', tools: 23 });
  assert.match(dialog.text, /23 tools available to your bots/);
  press(dialog, 'Close');
  assert.equal(dialog.open, false);
  assert.equal(dialog.names.has('connector-dialog'), false);
});

test('the OAuth dialog fails when the core refuses, when the link expires, and can be tried again', async (context) => {
  const { connectors, dialog, asked, press } = await paintConnectors(context);
  connectors.onConnectors(listing([]));
  connectors.connectEntry('github');
  press(dialog, 'Continue in your browser');
  assert.equal(connectors.connectorNotice({ type: 'notice', tone: 'warn', text: 'could not find how to sign in to api.githubcopilot.com' }), true, 'the notice is shown in the dialog');
  assert.match(dialog.text, /could not find how to sign in/);
  press(dialog, 'Try again');
  assert.equal(asked.filter((message) => message.type === 'connectConnector').length, 2);
  connectors.onConnectorLogin({ type: 'connectorLogin', id: 'github', url: 'https://github.com/login/oauth' });
  assert.equal(connectors.connectorNotice({ type: 'notice', tone: 'warn', text: 'unrelated' }), false, 'once the browser is open an unrelated notice is not ours');
  const { LOGIN_WAIT_MS } = await import('../js/connectors.js');
  const realNow = Date.now;
  Date.now = () => realNow() + LOGIN_WAIT_MS + 1000;
  context.after(() => {
    Date.now = realNow;
  });
  context.mock.timers.tick(1000);
  assert.match(dialog.text, /The sign-in link expired/);
});

const textInputs = (dialog) => dialog.all((node) => node.tag === 'input' && node.attributes.get('type') === 'text');

test('the API key dialog validates, sends the key once, clears it, tests the server and shows the tools', async (context) => {
  const { connectors, dialog, asked, byClass, press } = await paintConnectors(context);
  connectors.onConnectors(listing([]));
  connectors.openPasteUrl();
  assert.match(dialog.text, /Paste an MCP URL/);
  assert.match(dialog.text, /Stored in your system keychain\. Never written to a bot folder or to logs\./);
  const [name, url, header] = textInputs(dialog);
  const key = byClass('connector-key', dialog)[0];
  assert.equal(key.attributes.get('type'), 'password', 'the key is masked');
  press(dialog, 'Test & save');
  assert.match(byClass('connector-problem', dialog)[0].text, /Paste the address of the MCP server/);
  url.value = 'http://127.0.0.1:8931';
  url.listeners.get('input')({ target: url });
  name.value = 'Fake wiki';
  name.listeners.get('input')({ target: name });
  press(dialog, 'Test & save');
  assert.match(byClass('connector-problem', dialog)[0].text, /Give the API key/);
  assert.deepEqual(asked, [], 'nothing is sent while the form is not valid');
  key.value = 'sk-fake-key-123456';
  header.value = 'X-Api-Key';
  header.listeners.get('input')({ target: header });
  press(dialog, 'Test & save');
  assert.deepEqual(asked, [{ type: 'connectConnector', url: 'http://127.0.0.1:8931', name: 'Fake wiki', auth: 'api_key', apiKey: 'sk-fake-key-123456', header: 'X-Api-Key' }]);
  assert.equal(key.value, '', 'the key is gone from the field as soon as it is sent');
  const everything = JSON.stringify([dialog.all((node) => node.tag === 'input').map((node) => [node.value, [...node.attributes]]), dialog.text]);
  assert.doesNotMatch(everything, /sk-fake-key-123456/, 'the key is not on the page anywhere');
  assert.match(dialog.text, /Saving…/);
  connectors.onConnectors(listing([connectionOf('custom-1', 'connected', { url: 'http://127.0.0.1:8931', name: 'Fake wiki', auth: 'api_key', header: 'X-Api-Key' })]));
  assert.deepEqual(asked.at(-1), { type: 'testConnector', id: 'custom-1' });
  assert.match(dialog.text, /Testing the server…/);
  connectors.onConnectorTest({ type: 'connectorTest', id: 'custom-1', tools: 12 });
  assert.match(byClass('connector-result', dialog)[0].text, /Connected · 12 tools/);
  assert.equal(JSON.stringify(asked).split('sk-fake-key-123456').length - 1, 1, 'the key travels in exactly one message');
  press(dialog, 'Done');
  assert.equal(dialog.open, false);
});

test('a key that the core or the server refuses is shown in the dialog and the connector it created is removed again', async (context) => {
  const { connectors, dialog, asked, byClass, press } = await paintConnectors(context);
  connectors.onConnectors(listing([]));
  connectors.openPasteUrl();
  const [, url] = textInputs(dialog);
  url.value = 'https://wiki.example.com/mcp';
  url.listeners.get('input')({ target: url });
  byClass('connector-key', dialog)[0].value = 'wrong';
  press(dialog, 'Test & save');
  assert.equal(connectors.connectorNotice({ type: 'notice', tone: 'warn', text: 'the URL must use https (http is accepted only for localhost)' }), true);
  assert.match(byClass('connector-problem', dialog)[0].text, /the URL must use https/, 'the message of the core is shown under the form');
  assert.deepEqual(asked.filter((message) => message.type === 'disconnectConnector'), [], 'nothing was saved yet');
  assert.equal(byClass('connector-key', dialog)[0].value, '', 'the key has to be typed again');
  byClass('connector-key', dialog)[0].value = 'wrong';
  press(dialog, 'Test & save');
  connectors.onConnectors(listing([connectionOf('custom-2', 'connected', { url: 'https://wiki.example.com/mcp', auth: 'api_key' })]));
  assert.deepEqual(asked.at(-1), { type: 'testConnector', id: 'custom-2' });
  assert.equal(connectors.connectorNotice({ type: 'notice', tone: 'warn', text: 'custom-2 did not accept the saved login' }), true);
  assert.deepEqual(asked.at(-1), { type: 'disconnectConnector', id: 'custom-2' }, 'a connector that failed its test is not kept');
  assert.match(byClass('connector-problem', dialog)[0].text, /did not accept the saved login/);
});

test('a catalog app with an API key opens the key dialog with its address fixed', async (context) => {
  const { connectors, dialog, asked, byClass, press } = await paintConnectors(context);
  connectors.onConnectors(listing([]));
  connectors.connectEntry('context7');
  assert.match(dialog.text, /Context7/);
  assert.match(dialog.text, /https:\/\/mcp\.context7\.com\/mcp/);
  assert.equal(textInputs(dialog).length, 1, 'only the header field is typed, the address is text');
  byClass('connector-key', dialog)[0].value = 'ctx-key';
  press(dialog, 'Test & save');
  assert.deepEqual(asked, [{ type: 'connectConnector', id: 'context7', auth: 'api_key', apiKey: 'ctx-key' }]);
});

test('an app without login connects at once, with no dialog', async (context) => {
  const { connectors, dialog, asked } = await paintConnectors(context);
  connectors.onConnectors(listing([]));
  connectors.connectEntry('exa');
  assert.deepEqual(asked, [{ type: 'connectConnector', id: 'exa' }]);
  assert.equal(dialog.open, false);
});

test('the connected list shows the status, tools, bots, last check, and tests, turns off and disconnects through the core', async (context) => {
  const { connectors, asked, byClass, press } = await paintConnectors(context);
  connectors.initConnectors({ bots: () => [{ id: 1, name: 'Triage', connectors: ['github'] }, { id: 2, name: 'Watch', connectors: ['github'] }] });
  connectors.onConnectors(listing([connectionOf('github', 'connected', { name: 'GitHub' }), connectionOf('supabase', 'needs_login', { name: 'Supabase' }), connectionOf('notion', 'disabled', { name: 'Notion' })]));
  connectors.renderConnectors();
  const [, connectedTab] = byClass('segmented')[0].all((node) => node.tag === 'button');
  assert.match(connectedTab.text, /Connected3/);
  const manage = byClass('connector-card').find((card) => card.dataset.id === 'github').all((node) => node.tag === 'button')[0];
  manage.listeners.get('click')();
  const rowOf = (id) => byClass('connector-row').find((row) => row.dataset.id === id);
  assert.deepEqual(byClass('connector-row').filter((row) => row.dataset.id).map((row) => [row.dataset.id, row.dataset.state]), [['github', 'working'], ['supabase', 'needsLogin'], ['notion', 'off']]);
  assert.match(rowOf('github').text, /2 bots/);
  assert.match(rowOf('github').text, /Triage, Watch/);
  press(rowOf('github'), 'Test');
  assert.deepEqual(asked.at(-1), { type: 'testConnector', id: 'github' });
  assert.match(rowOf('github').text, /Testing…/);
  connectors.onConnectorTest({ type: 'connectorTest', id: 'github', tools: 41 });
  connectors.renderConnectors();
  assert.match(rowOf('github').text, /41/);
  assert.match(rowOf('github').text, /just now/);
  const flip = rowOf('github').all((node) => node.attributes.get('role') === 'switch')[0];
  assert.equal(flip.attributes.get('aria-checked'), 'true');
  flip.listeners.get('click')({ currentTarget: flip });
  context.mock.timers.tick(500);
  assert.deepEqual(asked.at(-1), { type: 'setConnectorEnabled', id: 'github', enabled: false });
  assert.equal(rowOf('supabase').all((node) => node.attributes.get('role') === 'switch').length, 0, 'a connector that needs login cannot be switched on');
  assert.match(rowOf('supabase').text, /Sign in again/);
  const idle = rowOf('notion').all((node) => node.tag === 'button' && node.text === 'Test')[0];
  assert.equal(idle.attributes.get('disabled'), '', 'a connector that is off cannot be tested');
  assert.equal(rowOf('notion').all((node) => node.attributes.get('role') === 'switch')[0].attributes.get('aria-checked'), 'false');
});

test('a test that fails is marked on its row', async (context) => {
  const { connectors, byClass, press } = await paintConnectors(context);
  connectors.onConnectors(listing([connectionOf('github', 'connected', { name: 'GitHub' })]));
  connectors.renderConnectors();
  const card = byClass('connector-card').find((one) => one.dataset.id === 'github');
  if (card) card.all((node) => node.tag === 'button')[0].listeners.get('click')();
  press(byClass('connector-row').find((row) => row.dataset.id === 'github'), 'Test');
  assert.equal(connectors.connectorNotice({ type: 'notice', tone: 'warn', text: 'the server answered 500' }), false, 'the toast still shows it');
  connectors.renderConnectors();
  assert.match(byClass('connector-row').find((row) => row.dataset.id === 'github').text, /failed just now/);
});

test('the Connectors page is wired as a tab, a sidebar line above Spend, and the messages of the core', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  const html = readFileSync(join(REPO, 'desktop/ui/index.html'), 'utf8');
  assert.match(main, /connectors: \{ label: t\('Connectors'\), icon: ICON_PLUG, render: showConnectors \}/);
  assert.match(main, /const VIEWS = \[[^\]]*'connectors-view'[^\]]*\]/);
  assert.match(main, /case 'connectors':\n\s*onConnectors\(message\);/);
  assert.match(main, /case 'connectorLogin':\n\s*onConnectorLogin\(message\);/);
  assert.match(main, /case 'connectorTest':\n\s*onConnectorTest\(message\);/);
  assert.match(main, /if \(!connectorNotice\(message\) && !channelNotice\(message\) && !onDraftNotice\(message\)\) toast\(hubText\(message\.text\), message\.tone\);/);
  assert.match(main, /\$\('open-connectors'\)\.addEventListener\('click', \(\) => openPage\(CONNECTORS_TAB\)\);/);
  assert.match(main, /refreshSpendLine\(\);\n\s*askConnectors\(\);/, 'the count is asked for as soon as the core says hello');
  assert.match(main, /setInterval\(\(\) => state\.overview && askConnectors\(\), CONNECTORS_REFRESH_MS\)/);
  assert.match(main, /initConnectors\(\{ bots: botsList, openPage, capable: \(\) => connectorsCapable\(state\.version, REMOTE\) \}\)/);
  assert.match(main, /onBotsConnectors\(\);/);
  assert.match(html, /<button id="open-connectors" class="session-row spend-line connectors-line"[^>]*><\/button>\s*<button id="open-spend"/, 'the line sits right above Spend');
  assert.match(html, /<section id="connectors-view" class="spend connectors" hidden><\/section>/);
  const protocol = rust('src/pwa/protocol.rs');
  for (const type of ['connectors', 'connectorLogin', 'connectorTest']) assert.ok(protocol.includes(`"type":"${type}"`) || protocol.includes(`"${type}"`), type);
});

test('the Connectors page never logs or keeps a key, and puts nothing but bundled data into markup', () => {
  const view = readFileSync(join(REPO, 'desktop/ui/js/connectorsview.js'), 'utf8');
  assert.doesNotMatch(view, /console\./);
  assert.doesNotMatch(view, /localStorage|sessionStorage|storage\./);
  assert.doesNotMatch(view, /innerHTML|html:/, 'no markup is built from text');
  assert.match(view, /refs\.key\.value = '';/);
  assert.doesNotMatch(view, /values\.(key|apiKey)/, 'the key is never kept in the state of the dialog');
  assert.match(view, /svg\(icon\.markup\)/, 'the only markup is the bundled mark');
  assert.doesNotMatch(readFileSync(join(REPO, 'desktop/ui/js/connectoricons.js'), 'utf8'), /fetch\(|XMLHttpRequest|import\(/);
});

test('the Connectors page is in Portuguese, including the messages of the core', async () => {
  const { PT, HUB, translateHub } = await import('../js/i18n.js');
  for (const file of ['connectors.js', 'connectorsview.js']) {
    const source = readFileSync(join(REPO, `desktop/ui/js/${file}`), 'utf8');
    for (const [, key] of source.matchAll(/\bt\('((?:[^'\\]|\\.)*)'/g)) assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  }
  const bots = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8').split('function connectorsControl() {')[1].split('function editorScreen() {')[0];
  for (const [, key] of bots.matchAll(/\bt\('((?:[^'\\]|\\.)*)'/g)) assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  assert.equal(PT['Test & save'], 'Testar e salvar');
  assert.equal(PT.Connectors, 'Conectores');
  for (const message of [
    'the URL is empty',
    'the URL must start with https://',
    'the URL must use https (http is accepted only for localhost)',
    'the URL must not contain credentials',
    'the URL must not have a fragment',
    '"localhost2" is not a public host name',
    'give the API key',
    'the header name can only have letters, digits and dashes',
    'that connector is disabled',
    'that connector is not connected',
    'too many connectors; remove some first',
    '"foo" is not in the catalog; add it with its URL',
    'custom-1 did not accept the saved login',
    'a bot can have up to 20 connectors',
  ]) {
    assert.ok(HUB.some(([pattern]) => pattern.test(message)), message);
    assert.notEqual(translateHub('pt-BR', message), message, message);
  }
});

test('the check of a bot keeps the limits of the core, is empty for no check and is validated before saving', async () => {
  const bots = await import('../js/bots.js');
  const core = rust('src/botcheck.rs');
  const number = (name) => Number(core.match(new RegExp(`pub const ${name}: (?:u64|usize) = ([0-9_]+);`))[1].replace(/_/g, ''));
  assert.equal(bots.DEFAULT_CHECK_TIMEOUT, number('DEFAULT_TIMEOUT_SECS'));
  assert.equal(bots.MAX_CHECK_TIMEOUT, number('MAX_TIMEOUT_SECS'));
  assert.equal(bots.MAX_CHECK_COMMAND, number('MAX_COMMAND_CHARS'));
  const ok = { ...bots.emptyForm('claude', '/w'), name: 'Triage', instructions: 'go' };
  assert.equal(bots.draftOf(ok).check, null, 'an empty command is no check');
  assert.equal(bots.draftOf({ ...ok, checkCommand: '   ', checkTimeout: '9999' }).check, null, 'the timeout of an empty command is not read');
  assert.equal(bots.validateForm({ ...ok, checkTimeout: '9999' }, []), null);
  const checked = { ...ok, checkCommand: ' ./watch.sh ', checkTimeout: '90' };
  assert.deepEqual(bots.draftOf(checked).check, { command: './watch.sh', timeoutSecs: 90 });
  assert.equal(bots.validateForm(checked, []), null);
  for (const bad of ['0', '601', '-5', '1.5', '', 'abc']) assert.equal(bots.validateForm({ ...checked, checkTimeout: bad }, []).field, 'check-timeout', bad);
  for (const good of ['1', '600']) assert.equal(bots.validateForm({ ...checked, checkTimeout: good }, []), null, good);
  assert.equal(bots.validateForm({ ...checked, checkCommand: 'x'.repeat(1_025) }, []).field, 'check');
  assert.equal(bots.validateForm({ ...checked, checkCommand: 'x'.repeat(1_024) }, []), null);
  const form = bots.formOf(botView({ check: { command: './watch.sh', timeoutSecs: 30 } }));
  assert.deepEqual([form.checkCommand, form.checkTimeout], ['./watch.sh', '30']);
  assert.deepEqual(bots.updateBotMessage(1, form).bot.check, { command: './watch.sh', timeoutSecs: 30 });
  const bare = bots.formOf(botView());
  assert.deepEqual([bare.checkCommand, bare.checkTimeout], ['', '60']);
  assert.equal(bots.saveBotMessage(bare).bot.check, null);
});

test('a run names what started it, and the webhook is one message per action', async () => {
  const bots = await import('../js/bots.js');
  assert.deepEqual(['manual', 'schedule', 'webhook', 'telegram'].map(bots.triggerText), ['Manual', 'Schedule', 'Webhook', 'Telegram']);
  assert.equal(bots.triggerText(undefined), '', 'a run from before the field has no label');
  assert.equal(bots.triggerText('carrier-pigeon'), '');
  assert.equal(bots.triggerText('constructor'), '', 'not read from the prototype');
  const protocol = rust('src/routines.rs').match(/pub enum RunTrigger \{([^}]*)\}/)[1].match(/\w+/g).map((name) => name.toLowerCase());
  assert.deepEqual(protocol, ['manual', 'schedule', 'webhook', 'telegram'], 'every trigger of the core has a label');
  assert.equal(bots.runText({ result: 'skippedCheck' }), 'Skipped: nothing new');
  assert.equal(bots.runGlyph('skippedCheck'), '!');
  assert.equal(bots.runTotals(botView({ history: [{ at: NOW, result: 'skippedCheck' }, { at: NOW, result: 'done' }] }), NOW).skipped, 1);
  for (const action of ['on', 'off', 'rotate']) assert.deepEqual(bots.webhookMessage(4, action), { type: 'setBotWebhook', id: 4, action });
  assert.match(rust('src/pwa/protocol.rs'), /pub enum WebhookAction \{\s*On,\s*Off,\s*Rotate,\s*\}/);
});

test('every Telegram action is one message of the protocol and a change carries only what changed', async () => {
  const channels = await import('../js/channels.js');
  assert.deepEqual(channels.telegramMessage(), { type: 'telegram' });
  assert.deepEqual(channels.setTelegramTokenMessage('1:abc'), { type: 'setTelegramToken', token: '1:abc' });
  assert.deepEqual(channels.telegramLinkMessage(), { type: 'telegramLink' });
  assert.deepEqual(channels.setTelegramMessage({ enabled: true }), { type: 'setTelegram', enabled: true });
  assert.deepEqual(channels.setTelegramMessage({ enabled: false }), { type: 'setTelegram', enabled: false });
  assert.deepEqual(channels.setTelegramMessage({ defaultBot: 3 }), { type: 'setTelegram', defaultBot: 3 });
  assert.deepEqual(channels.setTelegramMessage({ approvals: false }), { type: 'setTelegram', approvals: false });
  assert.deepEqual(channels.removeTelegramContactMessage(-4), { type: 'removeTelegramContact', id: -4 });
  assert.deepEqual(channels.removeTelegramMessage(), { type: 'removeTelegram' });
  const protocol = rust('src/pwa/protocol.rs');
  for (const type of ['telegram', 'setTelegramToken', 'telegramLink', 'setTelegram', 'removeTelegramContact', 'removeTelegram']) assert.ok(protocol.includes(`"type":"${type}"`), type);
});

test('the Telegram state is read from the view of the core, with no state of its own', async () => {
  const channels = await import('../js/channels.js');
  assert.equal(channels.telegramOf(null), null);
  assert.equal(channels.telegramOf({ type: 'telegram' }), null);
  const view = (extra) => channels.telegramOf({ type: 'telegram', configured: true, enabled: true, username: 'octo_bot', defaultBot: 2, approvals: true, contacts: [{ id: 5, name: 'Ana' }], linkingUntil: null, ...extra });
  assert.deepEqual(view(), { configured: true, enabled: true, username: 'octo_bot', defaultBot: 2, approvals: true, contacts: [{ id: 5, name: 'Ana' }], problem: '' });
  assert.deepEqual(channels.telegramOf({ configured: false, enabled: false, contacts: [], approvals: false }).contacts, []);
  assert.deepEqual(['none', 'off', 'on', 'problem'], [channels.telegramState(null), channels.telegramState(view({ enabled: false })), channels.telegramState(view()), channels.telegramState(view({ problem: 'unreachable' }))]);
  assert.equal(channels.telegramState(channels.telegramOf({ configured: false, enabled: false })), 'none');
  assert.equal(channels.telegramStatusText(null), 'Not set up');
  assert.equal(channels.telegramStatusText(view()), '@octo_bot · On');
  assert.equal(channels.telegramStatusText(view({ enabled: false })), '@octo_bot · Off');
  assert.equal(channels.telegramStatusText(view({ problem: 'x' })), '@octo_bot · problem');
  assert.equal(channels.linkInstruction('012345', 'octo_bot'), 'Send /link 012345 to @octo_bot in Telegram');
  assert.equal(channels.linkLeft(1_000, 400), 600);
  assert.equal(channels.linkLeft(1_000, 5_000), 0);
  assert.deepEqual(channels.defaultBotChoices([{ id: 1, name: 'A' }, { id: 2, name: 'B' }], 2), [['1', 'A'], ['2', 'B']]);
  assert.deepEqual(channels.defaultBotChoices([{ id: 1, name: 'A' }], 9), [['9', 'Removed bot'], ['1', 'A']]);
  assert.equal(channels.tokenProblem('  '), 'Paste the token from @BotFather.');
  assert.equal(channels.tokenProblem(' 1:abc '), '');
});

const holdsText = (root, secret) => root.all(() => true).some((node) => node.text.includes(secret) || [...node.attributes.values()].some((value) => String(value).includes(secret)) || node.value === secret);

const settled = async () => {
  for (let turn = 0; turn < 4; turn += 1) await Promise.resolve();
};

const botList = [{ id: 1, name: 'Triage' }, { id: 2, name: 'Watch' }];
const telegramView = (extra) => ({ type: 'telegram', configured: true, enabled: true, username: 'octo_bot', defaultBot: 2, approvals: true, contacts: [{ id: 5, name: 'Ana' }], linkingUntil: null, ...extra });

async function paintChannels(context) {
  const painted = await paintConnectors(context);
  const channels = await import('../js/channelsview.js');
  channels.onTelegram({ type: 'telegram', configured: false, enabled: false, contacts: [] });
  context.after(() => channels.onTelegram({ type: 'telegram', configured: false, enabled: false, contacts: [] }));
  const panel = () => channels.channelsPanel(botList);
  const flip = (root, label) => {
    const [control] = root.all((node) => node.attributes.get('role') === 'switch' && node.attributes.get('aria-label') === label);
    assert.ok(control, `no switch "${label}"`);
    control.listeners.get('click')({ currentTarget: control });
    context.mock.timers.tick(500);
  };
  return { ...painted, channels, panel, flip };
}

test('the Telegram panel offers the token first, then the status, the switches, the default bot and the contacts', async (context) => {
  const { channels, panel, flip, asked, press, dialog } = await paintChannels(context);
  assert.match(panel().text, /Telegram.*Not set up/);
  assert.match(panel().text, /Set token/);
  channels.onTelegram(telegramView({ enabled: false }));
  let root = panel();
  assert.match(root.text, /Telegram@octo_bot · Off/);
  assert.match(root.text, /Linked contacts/);
  assert.match(root.text, /Ana/);
  const choose = root.all((node) => node.tag === 'select')[0];
  assert.deepEqual(choose.all((node) => node.tag === 'option').map((node) => [node.attributes.get('value'), node.attributes.has('selected')]), [['1', false], ['2', true]]);
  assert.equal(root.all((node) => node.tag === 'button' && node.text === 'Link a contact')[0].attributes.get('disabled'), '', 'no link code while Telegram is off');
  flip(root, 'Listening');
  assert.deepEqual(asked.at(-1), { type: 'setTelegram', enabled: true });
  flip(root, 'Approvals in Telegram');
  assert.deepEqual(asked.at(-1), { type: 'setTelegram', approvals: false });
  choose.listeners.get('change')({ target: { value: '1' } });
  assert.deepEqual(asked.at(-1), { type: 'setTelegram', defaultBot: 1 });
  const before = asked.length;
  choose.listeners.get('change')({ target: { value: '' } });
  assert.equal(asked.length, before, 'an empty choice sends nothing');
  channels.onTelegram(telegramView({ problem: 'Telegram is unreachable', defaultBot: null }));
  root = panel();
  assert.match(root.text, /@octo_bot · problem/);
  assert.match(root.text, /Telegram is unreachable/);
  assert.equal(root.all((node) => node.tag === 'select')[0].all((node) => node.tag === 'option')[0].text, 'Choose a bot');
  press(root, 'Remove Telegram');
  assert.equal(dialog.open, true);
  assert.match(dialog.text, /Remove Telegram\?/);
  press(dialog, 'Remove');
  await settled();
  assert.deepEqual(asked.at(-1), { type: 'removeTelegram' });
  const trash = panel().all((node) => node.attributes.get('aria-label') === 'Remove Ana?')[0];
  trash.listeners.get('click')();
  assert.match(dialog.text, /Remove Ana\?/);
  press(dialog, 'Remove');
  await settled();
  assert.deepEqual(asked.at(-1), { type: 'removeTelegramContact', id: 5 });
});

test('the token goes to the core once, the field is cleared at once, and a refusal is shown in the dialog', async (context) => {
  const { channels, panel, asked, press, dialog, byClass } = await paintChannels(context);
  press(panel(), 'Set token');
  assert.equal(dialog.open, true);
  const [key] = dialog.all((node) => node.tag === 'input');
  assert.equal(key.attributes.get('type'), 'password', 'never echoed');
  assert.equal(key.attributes.get('autocomplete'), 'off');
  press(dialog, 'Save token');
  assert.match(dialog.text, /Paste the token from @BotFather\./);
  assert.equal(asked.filter((message) => message.type === 'setTelegramToken').length, 0, 'an empty token is not sent');
  key.value = '  123456:secret-token  ';
  press(dialog, 'Save token');
  assert.deepEqual(asked.at(-1), { type: 'setTelegramToken', token: '123456:secret-token' });
  assert.equal(key.value, '', 'cleared right after the send');
  assert.equal(key.disabled, true);
  assert.match(dialog.text, /Checking the token…/);
  assert.equal(holdsText(dialog, 'secret-token'), false, 'the token is nowhere in the dialog');
  assert.equal(channels.channelNotice({ type: 'notice', tone: 'warn', text: 'that does not look like a bot token; copy it from @BotFather' }), true, 'the dialog shows it, no second toast');
  assert.match(dialog.text, /that does not look like a bot token/);
  assert.equal(key.disabled, false, 'it can be tried again');
  assert.equal(channels.channelNotice({ type: 'notice', tone: 'info', text: 'fine' }), false);
  key.value = '123456:other-token';
  press(dialog, 'Save token');
  channels.onTelegram(telegramView());
  assert.equal(dialog.open, false, 'the dialog closes when the core answers with the new state');
  assert.equal(channels.channelNotice({ type: 'notice', tone: 'warn', text: 'late' }), false, 'no dialog, so the toast shows it');
  assert.equal(byClass('bots-note').length, 0);
});

test('a link code is shown with its instruction, counts down, asks again while open and closes when the contact appears', async (context) => {
  const { channels, panel, asked, press, dialog } = await paintChannels(context);
  channels.onTelegram(telegramView({ contacts: [] }));
  press(panel(), 'Link a contact');
  assert.deepEqual(asked.at(-1), { type: 'telegramLink' });
  assert.equal(dialog.open, false, 'the dialog waits for the code');
  channels.onTelegramLink({ type: 'telegramLink', code: '012345', expiresAt: Date.now() + 600_000 });
  assert.equal(dialog.open, true);
  assert.match(dialog.text, /Send \/link 012345 to @octo_bot in Telegram/);
  assert.match(dialog.text, /The code works for (9:5\d|10:00)/);
  const asks = () => asked.filter((message) => message.type === 'telegram').length;
  const before = asks();
  context.mock.timers.tick(3_000);
  assert.equal(asks(), before + 1, 'it looks for the new contact while the code is open');
  channels.onTelegram(telegramView({ contacts: [{ id: 9, name: 'Bia' }] }));
  assert.equal(dialog.open, false);
  assert.equal(dialog.children.length, 0, 'the code is not kept in the closed dialog');
  context.mock.timers.tick(9_000);
  assert.equal(asks(), before + 1, 'the polling ends with the dialog');
  channels.onTelegramLink({ type: 'telegramLink', code: '999999', expiresAt: Date.now() + 1 });
  assert.equal(dialog.open, false, 'a code nobody asked for is ignored');
});

test('an expired link code says so and stops asking', async (context) => {
  const { channels, panel, asked, press, dialog } = await paintChannels(context);
  channels.onTelegram(telegramView({ contacts: [] }));
  press(panel(), 'Link a contact');
  channels.onTelegramLink({ type: 'telegramLink', code: '012345', expiresAt: Date.now() - 1 });
  assert.match(dialog.text, /The code expired\. Close this and make a new one\./);
  const before = asked.length;
  context.mock.timers.tick(3_000);
  assert.equal(asked.length, before, 'no more asks');
  press(dialog, 'Close');
  assert.equal(dialog.open, false);
});

test('the webhook of a bot is off, on with an address to copy, or on without remote access', async (context) => {
  const { asked, copied, press, dialog } = await paintConnectors(context);
  const { webhookControl } = await import('../js/webhookview.js');
  let changes = 0;
  const changed = () => { changes += 1; };
  const flip = (root) => {
    const control = root.all((node) => node.attributes.get('role') === 'switch')[0];
    control.listeners.get('click')({ currentTarget: control });
    context.mock.timers.tick(500);
    return control;
  };
  assert.match(webhookControl(null, changed).text, /Save the bot first/);
  const off = webhookControl(botView({ webhook: null }), changed);
  assert.equal(off.all((node) => node.tag === 'input').length, 0);
  assert.equal(flip(off).attributes.get('aria-checked'), 'true');
  assert.deepEqual(asked.at(-1), { type: 'setBotWebhook', id: 1, action: 'on' });
  assert.equal(changes, 1, 'the bot is read again to see the address');
  const on = webhookControl(botView({ webhook: { path: '/hook/abc', url: 'https://x.octo.marujo.dev/hook/abc' } }), changed);
  const [address] = on.all((node) => node.tag === 'input');
  assert.equal(address.attributes.get('value'), 'https://x.octo.marujo.dev/hook/abc');
  assert.equal(address.attributes.has('readonly'), true);
  press(on, 'Copy');
  assert.deepEqual(copied, ['https://x.octo.marujo.dev/hook/abc']);
  flip(on);
  assert.deepEqual(asked.at(-1), { type: 'setBotWebhook', id: 1, action: 'off' });
  press(on, 'Rotate token');
  assert.equal(dialog.open, true);
  assert.match(dialog.text, /Rotate the webhook token\?/);
  const before = asked.length;
  press(dialog, 'Rotate');
  await settled();
  assert.deepEqual(asked.at(-1), { type: 'setBotWebhook', id: 1, action: 'rotate' });
  assert.equal(asked.length, before + 1);
  const offline = webhookControl(botView({ webhook: { path: '/hook/abc', url: null } }), changed);
  assert.equal(offline.all((node) => node.tag === 'input').length, 0);
  assert.match(offline.text, /Start remote access to use webhooks/);
  const hook = { path: '/hook/abc', url: null };
  assert.doesNotMatch(webhookControl(botView({ webhook: hook, autonomy: 'folderOnly' }), changed).text, /come from outside/);
  for (const autonomy of ['askBefore', 'fullAccess']) {
    assert.match(webhookControl(botView({ webhook: hook, autonomy }), changed).text, /Webhook payloads come from outside\. This bot can act without asking/, autonomy);
  }
  assert.doesNotMatch(webhookControl(botView({ webhook: null, autonomy: 'fullAccess' }), changed).text, /come from outside/);
});

test('turning a webhook on or rotating it shows the token once, with a copy button, and nothing keeps it after the dialog closes', async (context) => {
  const { dialog, copied, press } = await paintConnectors(context);
  const { onBotWebhook } = await import('../js/webhookview.js');
  const holds = (secret) => holdsText(dialog, secret);
  onBotWebhook({ type: 'botWebhook', id: 1 });
  onBotWebhook({ type: 'botWebhook', id: 1, token: '' });
  assert.equal(dialog.open, false, 'no token, no dialog');
  onBotWebhook({ type: 'botWebhook', id: 1, token: 'tok-1234-secret' });
  assert.equal(dialog.open, true);
  assert.match(dialog.text, /Webhook token/);
  assert.match(dialog.text, /Paste it as the secret in GitHub, or send it as `Authorization: Bearer <token>`\. It is not shown again\./);
  assert.equal(holds('tok-1234-secret'), true);
  press(dialog, 'Copy');
  assert.deepEqual(copied, ['tok-1234-secret']);
  press(dialog, 'Done');
  assert.equal(dialog.open, false);
  assert.equal(dialog.children.length, 0, 'the dialog is emptied');
  assert.equal(holds('tok-1234-secret'), false);
});

test('the bot editor has a Triggers section with the schedule, the webhook and the check, and the Channels panel sits under the bot list', () => {
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(view, /group\(t\('Triggers'\), triggerControl\(\), source && !editor\.turnOn \? t\('off until you turn it on'\) : null\)/);
  assert.match(view, /webhookControl\(editor\.bot, \(\) => ask\(editor\.id\)\)/);
  assert.match(view, /checkControl\(\)\);\n\s*return h\('div', \{ class: 'bots-trigger' \}/);
  assert.match(view, /form\.checkCommand = event\.target\.value/);
  assert.match(view, /form\.checkTimeout = event\.target\.value/);
  assert.match(view, /'data-field': 'check'/);
  assert.match(view, /'data-field': 'check-timeout'/);
  assert.match(view, /Exit 0 runs the bot, exit 1 with no error output skips it with no cost, anything else fails\. Runs only in a repository trusted with `octo trust`\./);
  assert.match(view, /h\('div', \{ class: 'bots-channels' \}, h\('span', \{ class: 'caps' \}, t\('Channels'\)\), channelsPanel\(bots\)\)/);
  assert.match(view, /send\(botsMessage\(\)\);\n\s*askTelegram\(\);/, 'the Telegram state is asked for with the bots');
  assert.match(view, /run\.trigger \? h\('span', \{ class: 'bots-run-trigger' \}, triggerText\(run\.trigger\)\) : null/);
  assert.match(view, /editor\.bot = \{ \.\.\.editor\.bot, webhook: view\.webhook \|\| null \};\n\s*redrawEditor\(\);/, 'the editor shows the address as soon as the core makes it');
  assert.match(view, /channelsSignature\(\)\]\);/, 'the list repaints when Telegram changes');
  assert.match(css, /\.bots-channels \{/);
  assert.match(css, /\.bots-run-trigger \{/);
  assert.match(css, /\.bots-check-timeout \{/);
});

test('the triggers and channels are wired to the messages of the core, and a remote computer never shows them', () => {
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  assert.match(main, /case 'botWebhook':\n\s*onBotWebhook\(message\);/);
  assert.match(main, /case 'telegram':\n\s*onTelegram\(message\);\n\s*renderBots\(\);/);
  assert.match(main, /case 'telegramLink':\n\s*onTelegramLink\(message\);/);
  assert.match(view, /if \(remote\(\)\) \{\n\s*if \(painted !== 'remote'\) \{[\s\S]*?Bots belong to each computer/, 'a remote computer shows a note instead of the editor, so no remote change of a check or webhook is possible');
  assert.match(view, /function ask\(id = null\) \{\n\s*if \(remote\(\)/);
  const protocol = rust('src/pwa/protocol.rs');
  for (const type of ['botWebhook', 'telegramLink']) assert.match(protocol, new RegExp(`"type":\\s*"${type}"`), type);
});

test('the token of Telegram and the token of a webhook are never logged, stored or put into markup', () => {
  for (const file of ['channelsview.js', 'webhookview.js']) {
    const source = readFileSync(join(REPO, `desktop/ui/js/${file}`), 'utf8');
    assert.doesNotMatch(source, /console\./, file);
    assert.doesNotMatch(source, /localStorage|sessionStorage|storage\./, file);
    assert.doesNotMatch(source, /innerHTML|html:/, file);
  }
  const channels = readFileSync(join(REPO, 'desktop/ui/js/channelsview.js'), 'utf8');
  assert.match(channels, /send\(setTelegramTokenMessage\(refs\.key\.value\.trim\(\)\)\);\n\s*refs\.key\.value = '';/);
  assert.match(channels, /type: 'password'/);
  assert.doesNotMatch(channels, /flow\.(token|key|secret)\b|store\.(token|key)/, 'the token is not kept in the state');
  const webhook = readFileSync(join(REPO, 'desktop/ui/js/webhookview.js'), 'utf8');
  assert.match(webhook, /dialog\.addEventListener\('close', \(\) => dialog\.replaceChildren\(\), \{ once: true \}\);/);
  assert.doesNotMatch(webhook, /store|window\.|globalThis/, 'no module state holds the token');
});

test('the triggers and the Telegram panel are in Portuguese, including the messages of the core', async () => {
  const { PT, HUB, translateHub } = await import('../js/i18n.js');
  for (const file of ['channels.js', 'channelsview.js', 'webhookview.js', 'bots.js']) {
    const source = readFileSync(join(REPO, `desktop/ui/js/${file}`), 'utf8');
    for (const [, key] of source.matchAll(/\bt\('((?:[^'\\]|\\.)*)'/g)) assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  }
  const bots = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8').split('function triggerControl() {')[1].split('function capControl() {')[0];
  for (const [, key] of bots.matchAll(/\bt\('((?:[^'\\]|\\.)*)'/g)) assert.ok(Object.hasOwn(PT, key), `no Portuguese for: ${key}`);
  assert.equal(PT.Triggers, 'Gatilhos');
  assert.equal(PT['Check script'], 'Script de verificação');
  assert.equal(PT['Rotate the webhook token?'], 'Trocar o token do webhook?');
  for (const message of [
    'the check of a bot can only be set or changed on this computer, not from a phone or another device',
    'the command of the check can have up to 1024 characters',
    'the timeout of the check is between 1 and 600 seconds',
    'write the command of the check',
    'Check found nothing new',
    'that does not look like a bot token; copy it from @BotFather',
    'set the bot token first: octo channel telegram set-token',
    'that contact is not linked',
    'too many linked contacts; remove one first',
    'turn the Telegram channel on first: octo channel telegram on',
    'the webhook of that bot is already on; rotate it to get a new token',
    'turn a webhook on or rotate its token on the computer; a phone can only turn it off',
    'set the Telegram token and make link codes on the computer; a phone cannot do it',
  ]) {
    assert.ok(HUB.some(([pattern]) => pattern.test(message)), message);
    assert.notEqual(translateHub('pt-BR', message), message, message);
  }
  const core = rust('src/botcheck.rs') + rust('src/channels.rs') + rust('src/telegram.rs') + rust('src/pwa/actions.rs') + rust('src/bots.rs');
  for (const text of ['that contact is not linked', 'too many linked contacts; remove one first', 'the check of a bot can only be set or changed on this computer', 'the webhook of that bot is already on; rotate it to get a new token']) assert.ok(core.includes(text), `the core no longer says: ${text}`);
});

test('the desktop and the site copy of the app stay identical for the triggers and channels', () => {
  const same = (path) => assert.equal(readFileSync(join(REPO, 'desktop/ui', path), 'utf8'), readFileSync(join(REPO, 'site-next/app/ui', path), 'utf8'), path);
  for (const path of ['js/bots.js', 'js/botsview.js', 'js/channels.js', 'js/channelsview.js', 'js/webhookview.js', 'js/main.js', 'js/i18n.js', 'styles.css']) same(path);
});

const TEMPLATES = [
  { id: 'pr', name: 'PR review digest', category: 'engineering', description: 'Lists the open pull requests.', instructions: 'Do the digest.', schedule: { kind: 'weekdays', days: [1, 2, 3, 4, 5], at: 540 }, autonomy: 'askBefore', connectors: ['github'], avatarSeed: 'pr-digest', avatarColor: '#3b93f0' },
  { id: 'logs', name: 'Log watcher', category: 'ops', description: 'Reads the logs.', instructions: 'Watch.', schedule: null, autonomy: 'folderOnly', connectors: [], avatarSeed: 'logs', avatarColor: '#f0a53b' },
  { id: 'papers', name: 'Paper reader', category: 'research', description: 'Reads papers.', instructions: 'Read.', schedule: { kind: 'every', hours: 6 }, autonomy: 'fullAccess', connectors: [], avatarSeed: 'papers', avatarColor: '#8b5cf6' },
];

test('the template messages have the shape of the core and the sentence is bounded', async () => {
  const bots = await import('../js/bots.js');
  assert.deepEqual(bots.botTemplatesMessage(), { type: 'botTemplates' });
  assert.deepEqual(bots.draftFromSentenceMessage(' watch my PRs ', ' /w ', 'claude'), { type: 'draftFromSentence', sentence: 'watch my PRs', folder: '/w', agent: 'claude' });
  assert.equal(bots.MAX_SENTENCE, 1000);
  assert.equal(bots.validateSentence('', '/w').field, 'sentence');
  assert.equal(bots.validateSentence('x'.repeat(1001), '/w').field, 'sentence');
  assert.equal(bots.validateSentence('x'.repeat(1000), '/w'), null);
  assert.equal(bots.validateSentence('watch', '  ').field, 'folder');
  assert.deepEqual(bots.templatesOf({ templates: [TEMPLATES[0], null] }), [TEMPLATES[0]]);
  assert.deepEqual(bots.templatesOf(null), []);
});

test('the gallery filters by category and by search, and counts each category', async () => {
  const bots = await import('../js/bots.js');
  assert.deepEqual(bots.categoryCounts(TEMPLATES).map((entry) => [entry.category, entry.count]), [['all', 3], ['engineering', 1], ['ops', 1], ['research', 1]]);
  assert.equal(bots.filterTemplates(TEMPLATES, 'all', '').length, 3);
  assert.deepEqual(bots.filterTemplates(TEMPLATES, 'ops', '').map((one) => one.id), ['logs']);
  assert.deepEqual(bots.filterTemplates(TEMPLATES, 'all', ' PAPER ').map((one) => one.id), ['papers']);
  assert.deepEqual(bots.filterTemplates(TEMPLATES, 'ops', 'paper'), []);
  assert.equal(bots.templateWhen(TEMPLATES[0].schedule), 'Weekdays 9:00');
  assert.equal(bots.templateWhen(null), 'Manual');
  assert.equal(bots.templateWhen(TEMPLATES[2].schedule), 'Every 6h');
  assert.equal(bots.templateAutonomy('askBefore'), 'Asks before acting');
});

test('a template opens the review form with the folder empty and the schedule filled in', async () => {
  const bots = await import('../js/bots.js');
  const form = bots.formFromTemplate(TEMPLATES[0], 'claude');
  assert.deepEqual([form.name, form.folder, form.autonomy, form.connectors, form.scheduled], ['PR review digest', '', 'askBefore', ['github'], true]);
  assert.equal(bots.validateForm(form, []).field, 'folder');
  assert.equal(bots.formFromTemplate(TEMPLATES[1], 'claude').scheduled, false);
});

test('a bot saved from a template or a sentence starts off unless it is turned on after saving', async () => {
  const bots = await import('../js/bots.js');
  const avatar = { seed: 'pr-digest', color: '#3b93f0', style: 'flat' };
  const off = bots.afterSaveMessages(9, { pause: true, avatar });
  assert.deepEqual(off.map((message) => message.type), ['pauseBot', 'setBotAvatar']);
  assert.equal(off[0].id, 9);
  const on = bots.afterSaveMessages(9, { pause: false, avatar });
  assert.deepEqual(on.map((message) => message.type), ['setBotAvatar']);
  assert.equal(on[0].seed, 'pr-digest');
});

test('a bot saved off is one saveBot with off, and an older remote computer still gets the pause after', async () => {
  const bots = await import('../js/bots.js');
  const form = bots.formOf(botView());
  assert.equal(bots.saveBotMessage(form, true).off, true);
  assert.equal(bots.saveBotMessage(form).off, false);
  assert.equal(bots.saveOffCapable('0.2.50', false), true, 'this computer always answers');
  assert.equal(bots.saveOffCapable('0.2.63', true), true);
  assert.equal(bots.saveOffCapable('0.2.62', true), false);
  assert.equal(bots.saveOffCapable(undefined, true), false);
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  assert.match(view, /const off = Boolean\(editor\.source\) && !editor\.turnOn;\n\s*const atomic = saveOffCapable\(state\.version, remote\(\)\);/);
  assert.match(view, /pause: off && !atomic/);
  assert.match(view, /saveBotMessage\(form, off && atomic\)/);
});

test('the describe dialog goes from input to thinking to a draft or an error', async () => {
  const bots = await import('../js/bots.js');
  const start = bots.newDescribe('/w', 'claude');
  assert.equal(start.status, 'input');
  assert.equal(bots.describeReply(start, { type: 'botDraft', draft: {}, notes: [] }), start);
  const thinking = bots.describeAsk({ ...start, sentence: 'watch my PRs' });
  assert.equal(thinking.status, 'thinking');
  const draft = bots.describeReply(thinking, { type: 'botDraft', draft: { name: 'PRs' }, notes: ['Check the schedule'] });
  assert.deepEqual([draft.status, draft.draft.name, draft.notes], ['draft', 'PRs', ['Check the schedule']]);
  const failed = bots.describeReply(thinking, { type: 'notice', tone: 'error', text: 'claude: the engine failed' });
  assert.deepEqual([failed.status, failed.problem, failed.sentence], ['error', 'claude: the engine failed', 'watch my PRs']);
  for (const text of ['the agent did not answer with a bot description', 'Another draft is still being written. Try again in a moment.', 'describe the bot you want in a sentence', 'claude did not answer within 60 s']) {
    assert.equal(bots.describeReply(thinking, { type: 'notice', tone: 'warn', text }).status, 'error', text);
  }
  for (const text of ['that session no longer exists', 'there is already a bot with that name']) {
    assert.equal(bots.describeReply(thinking, { type: 'notice', tone: 'warn', text }), thinking, text);
  }
  assert.equal(bots.describeReply(thinking, { type: 'notice', tone: 'info', text: 'x' }), thinking);
  assert.equal(bots.describeTimeout(thinking).status, 'error');
  assert.equal(bots.describeTimeout(draft), draft);
  assert.equal(bots.DRAFT_WAIT_MS, 90_000);
});

test('the templates, the describe dialog and the New bot menu are wired and say what a draft costs', () => {
  const view = readFileSync(join(REPO, 'desktop/ui/js/botsview.js'), 'utf8');
  const main = readFileSync(join(REPO, 'desktop/ui/js/main.js'), 'utf8');
  const css = readFileSync(join(REPO, 'desktop/ui/styles.css'), 'utf8');
  assert.match(main, /case 'botTemplates':\n\s*onBotTemplates\(message\);/);
  assert.match(main, /case 'botDraft':\n\s*onBotDraft\(message\);/);
  assert.match(view, /Each draft uses one call to the chosen agent\./);
  assert.match(view, /afterSaveMessages\(view\.id, done\)/);
  assert.match(view, /send\(botTemplatesMessage\(\)\)/);
  assert.match(view, /openMenu\(anchor, newBotItems\(\), false/);
  for (const rule of ['\\.tpl-grid', '\\.tpl-card', '\\.describe-dialog::backdrop', '\\.describe-error', '\\.menu\\.bots-new-menu', '\\.bots-source']) assert.match(css, new RegExp(rule));
  assert.match(css, /\.tpl-grid \{[^}]*repeat\(3, minmax\(0, 1fr\)\)/);
  assert.equal(describeEngineCalls(view), 3, 'the input, thinking and error states carry the note');
});

function describeEngineCalls(view) {
  return (view.match(/engineNote\(\)/g) || []).length;
}

test('the new strings have Portuguese and the engine note is translated', async () => {
  const { PT } = await import('../js/i18n.js');
  assert.equal(PT['Each draft uses one call to the chosen agent.'], 'Cada rascunho usa uma chamada ao agente escolhido.');
  for (const text of ['Use template', 'Describe it', 'Draft it', 'Edit and save', 'Turn on after saving', 'No apps needed', 'Could not draft the bot. Nothing was created.']) assert.ok(Object.hasOwn(PT, text), text);
});

test('diff positions follow colored hunks, no-index new files and patch boundaries', async () => {
  const { diffPositions } = await import('../js/diffnotes.js');
  const lines = [
    ' src/a.rs | 3 ++-', ' new.txt  | 2 ++', ' 2 files changed, 4 insertions(+), 1 deletion(-)',
    '\x1b[1mdiff --git a/src/a.rs b/src/a.rs\x1b[m', 'index 1111111..2222222 100644',
    '\x1b[1m--- a/src/a.rs\x1b[m', '\x1b[1m+++ b/src/a.rs\x1b[m',
    '\x1b[36m@@ -9,2 +9,3 @@\x1b[m', ' context', '\x1b[31m-old\x1b[m',
    '\x1b[32m+new\x1b[m', '\x1b[32m+extra\x1b[m',
    '\x1b[1mdiff --git a/new.txt b/new.txt\x1b[m', 'new file mode 100644',
    'index 0000000..3333333', '--- /dev/null', '\x1b[1m+++ b/new.txt\x1b[m',
    '\x1b[36m@@ -0,0 +1,2 @@\x1b[m', '\x1b[32m+first\x1b[m', '+second',
    ' 3 more new files', '(diff truncated)',
  ];
  const positions = diffPositions(lines);
  const position = (path, line, old = false) => ({ path, line, old });
  assert.deepEqual(positions, [
    ...Array(8).fill(null), position('src/a.rs', 9), position('src/a.rs', 10, true),
    position('src/a.rs', 10), position('src/a.rs', 11), ...Array(6).fill(null),
    position('new.txt', 1), position('new.txt', 2), null, null,
  ]);
  assert.deepEqual(diffPositions(['diff --git a/a b/a', '--- a/a', '+++ /dev/null', '@@ -3 +0,0 @@', '-gone']), [null, null, null, null, position('a', 3, true)]);
  assert.deepEqual(diffPositions(['diff --git a/a b/a', '+++ "b/ol\\303\\241.txt"', '@@ -0,0 +1 @@', '+new']), [null, null, null, position('olá.txt', 1)]);
});


test('diff positions distinguish header-like code and decode deleted paths', async () => {
  const { diffPositions } = await import('../js/diffnotes.js');
  assert.deepEqual(diffPositions(['diff --git a/a b/a', '--- a/a', '+++ b/a', '@@ -1,2 +1,2 @@', '--- a/code', '+++ b/code', ' context']), [
    null, null, null, null, { path: 'a', line: 1, old: true }, { path: 'a', line: 1, old: false }, { path: 'a', line: 2, old: false },
  ]);
  assert.deepEqual(diffPositions(['diff --git a/a b/a', '--- "a/ol\\303\\241.txt"', '+++ /dev/null', '@@ -1 +0,0 @@', '-gone']), [
    null, null, null, null, { path: 'olá.txt', line: 1, old: true },
  ]);
});

test('review calls finish, expire, reject on link loss and ignore late replies', async () => {
  const source = rust('desktop/ui/js/transport.js').replace(/^import .*;\n/gm, '').replace(/export /g, '');
  const timers = new Map();
  const sent = [];
  let nextTimer = 0;
  let sendError = null;
  const api = runInNewContext(`${source}\n({ call, receiveCall, connect });`, {
    t: (text) => text,
    window: { __TAURI__: { core: {
      invoke: (command, args) => {
        if (sendError) throw new Error(sendError);
        sent.push({ command, args });
        return Promise.resolve();
      },
      Channel: class {},
    } } },
    setTimeout: (fn, ms) => { assert.equal(ms, 120_000); timers.set(++nextTimer, fn); return nextTimer; },
    clearTimeout: (id) => timers.delete(id),
  });
  let pending = api.call({ type: 'reviewNotes' });
  let id = sent.at(-1).args.message.id;
  assert.equal(api.receiveCall({ type: 'link', url: 'https://example.test/code' }), false);
  assert.equal(timers.size, 1, 'a LinkAt URL is not a connection-state change');
  assert.equal(api.receiveCall({ type: 'link', phase: 'live' }), false);
  assert.equal(timers.size, 1);
  api.receiveCall({ type: 'reply', id, message: { type: 'notice', tone: 'success' } });
  api.receiveCall({ type: 'done', id });
  assert.equal((await pending)[0].tone, 'success');
  assert.equal(timers.size, 0);

  pending = api.call({ type: 'reviewNotes' });
  id = sent.at(-1).args.message.id;
  let rejected = assert.rejects(pending, /timed out.*check the agent/);
  timers.values().next().value();
  await rejected;
  assert.equal(timers.size, 0);
  assert.equal(api.receiveCall({ type: 'done', id }), false);

  const first = api.call({ type: 'reviewNotes' });
  const second = api.call({ type: 'reviewNotes' });
  const failures = [first, second].map((promise) => assert.rejects(promise, /connection changed/));
  assert.equal(api.receiveCall({ type: 'link', phase: 'offline' }), false);
  await Promise.all(failures);
  assert.equal(timers.size, 0);

  pending = api.call({ type: 'reviewNotes' });
  rejected = assert.rejects(pending, /connection changed/);
  await api.connect(() => {}, 'another-device');
  await rejected;
  assert.equal(timers.size, 0);

  sendError = 'send failed';
  await assert.rejects(api.call({ type: 'reviewNotes' }), /send failed/);
  assert.equal(timers.size, 0);
});

test('the demo review warning is translated into Portuguese', async () => {
  const { translateHub } = await import('../js/i18n.js');
  const text = 'This demo does not send review notes. Use the desktop app to send them to an agent.';
  assert.equal(translateHub('pt-BR', text), 'Esta demonstração não envia notas de revisão. Use o app desktop para enviá-las a um agente.');
  assert.equal(translateHub('en', text), text);
});
