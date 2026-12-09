import { BotEngine, EXPRESSIONS, SHAPES } from '../vendor/bloub/engine.js';

export const SILHOUETTES = ['cercle', 'galet', 'squircle', 'capsule', 'triangle', 'hexagone', 'nuage', 'carre', 'losange', 'pentagone', 'fantome', 'meduse'];
export const COLORS = ['#f0b429', '#3b93f0', '#8b5cf6', '#e152b0', '#2fbfa0', '#3ecf8e', '#f08a24', '#e8483f'];
export const FACES = { idle: 'neutre', working: 'attentif', waiting: 'curieux', responded: 'heureux', failed: 'triste', asleep: 'somnolent' };
export const STYLES = ['flat', 'plush'];

const SAMPLE_TIMES = [3.0, 3.4, 4.1, 2.6, 5.2, 6.1];
const OPEN = 0.9;
const VIEW = 128;
const ASLEEP_OPACITY = 0.55;
const MAX_SEED_CHARS = 64;
const CACHE_LIMIT = 512;
const RINGS = '<g fill="none" stroke="COLOR" stroke-linecap="round"><path d="M-112 -30A116 116 0 0 1 -30 -112" stroke-width="7" opacity=".9"/><path d="M112 30A116 116 0 0 1 30 112" stroke-width="7" opacity=".9"/><circle r="116" stroke-width="2" opacity=".28"/></g>';

const frames = new Map();
const drawn = new Map();

export function fnv1a(text) {
  let hash = 0x811c9dc5;
  for (let at = 0; at < text.length; at += 1) {
    hash ^= text.charCodeAt(at);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash >>> 0;
}

export function seedOf(bot) {
  return bot.avatarSeed || `bot-${bot.id}`;
}

export function silhouetteOf(seed) {
  return SILHOUETTES[fnv1a(seed) % SILHOUETTES.length];
}

export function colorOf(seed) {
  return COLORS[fnv1a(`color:${seed}`) % COLORS.length];
}

function frameOf(shape, face) {
  const key = `${shape}:${face}`;
  if (frames.has(key)) return frames.get(key);
  let best = null;
  for (const at of SAMPLE_TIMES) {
    const frame = new BotEngine(100, 'idle', SHAPES.get(shape).radii, EXPRESSIONS.get(face)).sample(at);
    best = best ?? frame;
    if (frame.eyes.every((eye) => eye.open > OPEN)) {
      best = frame;
      break;
    }
  }
  frames.set(key, best);
  return best;
}

function body(shape, face, color, mood) {
  const frame = frameOf(shape, face);
  const id = `mascot-${fnv1a(`${shape}${face}${color}`).toString(36)}`;
  const eyes = frame.eyes.map((eye) => `<path d="${eye.d}" transform="${eye.matrix}" fill="#000" opacity="${eye.alpha}"/>`).join('');
  const rings = mood === 'working' ? RINGS.replace('COLOR', color) : '';
  const opacity = mood === 'asleep' ? ASLEEP_OPACITY : 1;
  return `<defs><mask id="${id}" maskUnits="userSpaceOnUse" x="-${VIEW}" y="-${VIEW}" width="${VIEW * 2}" height="${VIEW * 2}"><rect x="-${VIEW}" y="-${VIEW}" width="${VIEW * 2}" height="${VIEW * 2}" fill="#fff"/>${eyes}</mask></defs>${rings}<path d="${frame.bodyPath}" fill="${color}" opacity="${opacity}" mask="url(#${id})"/>`;
}

export function mascotSvg(bot, mood = 'idle', size = 32) {
  const seed = seedOf(bot);
  const color = bot.avatarColor || colorOf(seed);
  const face = FACES[mood] ?? FACES.idle;
  const key = `${seed}|${color}|${mood}`;
  if (!drawn.has(key)) {
    if (drawn.size >= CACHE_LIMIT) drawn.clear();
    drawn.set(key, body(silhouetteOf(seed), face, color, mood));
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-${VIEW} -${VIEW} ${VIEW * 2} ${VIEW * 2}" width="${size}" height="${size}" aria-hidden="true">${drawn.get(key)}</svg>`;
}

function shuffled(items, seed) {
  const order = [...items];
  let state = fnv1a(`order:${seed}`);
  for (let at = order.length - 1; at > 0; at -= 1) {
    state = Math.imul(state ^ (state >>> 15), 0x2c1b3c6d) >>> 0;
    const pick = state % (at + 1);
    [order[at], order[pick]] = [order[pick], order[at]];
  }
  return order;
}

export function candidates(seed, n = SILHOUETTES.length) {
  const base = seed.slice(0, MAX_SEED_CHARS - 12);
  const own = silhouetteOf(seed);
  const order = [own, ...shuffled(SILHOUETTES.filter((shape) => shape !== own), seed)];
  const list = [];
  for (let at = 0; at < n; at += 1) {
    const shape = order[at % order.length];
    if (at === 0) {
      list.push({ seed, shape });
      continue;
    }
    let attempt = 0;
    while (silhouetteOf(`${base}-${at}-${attempt}`) !== shape) attempt += 1;
    list.push({ seed: `${base}-${at}-${attempt}`, shape });
  }
  return list;
}
