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

const HEX_COLOR = /^#[0-9a-fA-F]{6}$/;

function colorFor(bot, seed) {
  return typeof bot.avatarColor === 'string' && HEX_COLOR.test(bot.avatarColor) ? bot.avatarColor : colorOf(seed);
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
  const color = colorFor(bot, seed);
  const face = FACES[mood] ?? FACES.idle;
  const key = `${seed}|${color}|${mood}`;
  if (!drawn.has(key)) {
    if (drawn.size >= CACHE_LIMIT) drawn.clear();
    drawn.set(key, body(silhouetteOf(seed), face, color, mood));
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-${VIEW} -${VIEW} ${VIEW * 2} ${VIEW * 2}" width="${size}" height="${size}" aria-hidden="true">${drawn.get(key)}</svg>`;
}

const TIME_WRAP = 800;
const PHASE_SPAN = 600;
const HOVER_FACE = 'heureux';
const LOOK_YAW = 22;
const LOOK_PITCH = 14;
const AIMED_WANDER = 0.25;
const WANDER = { idle: 1, working: 0.6, waiting: 2.2, responded: 1, failed: 0.5, asleep: 0.3 };
const HOP_SECONDS = 0.6;
const HOP_HEIGHT = 12;
const SHAKE_SECONDS = 0.5;
const SHAKE_WIDTH = 8;
const SHAKE_RATE = 40;
const RING_DEGREES_PER_SECOND = 120;
const FOCUSED_MS = 0;
const BLURRED_MS = 30;
const SMALL_MS = 60;
const SMALL_SIZE = 20;
const REDUCED_MOTION = '(prefers-reduced-motion: reduce)';

let serial = 0;

function lookOf(mood, aim) {
  if (!aim) return { yaw: 0, pitch: 0, mix: 0, spin: 0, wander: WANDER[mood] ?? 1 };
  return { yaw: aim.x * LOOK_YAW, pitch: -aim.y * LOOK_PITCH, mix: 1, spin: 0, wander: AIMED_WANDER };
}

export function mascotPlayer(bot, mood = 'idle') {
  const seed = seedOf(bot);
  const color = colorFor(bot, seed);
  const engine = new BotEngine(100, 'idle', SHAPES.get(silhouetteOf(seed)).radii, EXPRESSIONS.get(FACES[mood] ?? FACES.idle));
  const phase = (fnv1a(`phase:${seed}`) % PHASE_SPAN) / 10;
  const id = `mascot-live-${(serial += 1)}`;
  let current = FACES[mood] ? mood : 'idle';
  let since = 0;
  let hovered = false;
  let aim = null;
  const clock = (elapsed) => (phase + elapsed) % TIME_WRAP;
  const express = (elapsed) => engine.setExpression(EXPRESSIONS.get(hovered ? HOVER_FACE : FACES[current]), clock(elapsed));
  engine.setLook(lookOf(current, null), clock(0));

  function frame(elapsed) {
    const sample = engine.sample(clock(elapsed));
    const age = elapsed - since;
    const hop = current === 'responded' && age < HOP_SECONDS ? -HOP_HEIGHT * Math.sin((Math.PI * age) / HOP_SECONDS) : 0;
    const shake = current === 'failed' && age < SHAKE_SECONDS ? SHAKE_WIDTH * Math.sin(age * SHAKE_RATE) * (1 - age / SHAKE_SECONDS) : 0;
    return {
      eyes: [0, 1].map((at) => sample.eyes[at] ?? null),
      bodyPath: sample.bodyPath,
      opacity: current === 'asleep' ? ASLEEP_OPACITY : 1,
      rings: current === 'working',
      ringAngle: (elapsed * RING_DEGREES_PER_SECOND) % 360,
      move: `translate(${shake.toFixed(2)} ${hop.toFixed(2)})`,
    };
  }

  function markup(elapsed, size) {
    const shot = frame(elapsed);
    const eyes = shot.eyes.map((eye, at) => `<path data-eye="${at}" fill="#000" ${eye ? `d="${eye.d}" transform="${eye.matrix}" opacity="${eye.alpha}"` : 'd="" opacity="0"'}/>`).join('');
    const rings = RINGS.replace('COLOR', color).replace('<g ', `<g data-rings transform="rotate(${shot.ringAngle.toFixed(1)})" display="${shot.rings ? 'inline' : 'none'}" `);
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-${VIEW} -${VIEW} ${VIEW * 2} ${VIEW * 2}" width="${size}" height="${size}" aria-hidden="true"><defs><mask id="${id}" maskUnits="userSpaceOnUse" x="-${VIEW}" y="-${VIEW}" width="${VIEW * 2}" height="${VIEW * 2}"><rect x="-${VIEW}" y="-${VIEW}" width="${VIEW * 2}" height="${VIEW * 2}" fill="#fff"/>${eyes}</mask></defs><g data-move transform="${shot.move}">${rings}<path data-body d="${shot.bodyPath}" fill="${color}" opacity="${shot.opacity}" mask="url(#${id})"/></g></svg>`;
  }

  return {
    id,
    frame,
    markup,
    setMood(next, elapsed = 0) {
      if (!FACES[next] || next === current) return;
      current = next;
      since = elapsed;
      express(elapsed);
      engine.setLook(lookOf(current, aim), clock(elapsed));
    },
    hover(on, elapsed = 0) {
      if (on === hovered) return;
      hovered = on;
      express(elapsed);
      if (on) engine.blinkAt = clock(elapsed);
    },
    aim(next, elapsed = 0) {
      aim = next;
      engine.setLook(lookOf(current, aim), clock(elapsed));
    },
  };
}

const mounted = new Set();
const pointer = { x: 0, y: 0, seq: 0, inside: false };
let looping = false;
let observer = null;
let listening = false;
let following = false;

function reducedMotion() {
  return typeof matchMedia === 'function' && matchMedia(REDUCED_MOTION).matches;
}

function interval(live) {
  if (live.size <= SMALL_SIZE) return SMALL_MS;
  return typeof document.hasFocus === 'function' && !document.hasFocus() ? BLURRED_MS : FOCUSED_MS;
}

function schedule() {
  if (looping || document.hidden || mounted.size === 0) return;
  looping = true;
  requestAnimationFrame(tick);
}

function tick(now) {
  looping = false;
  if (document.hidden) return;
  const shown = [...mounted].filter((live) => live.visible);
  const aimed = pointer.seq;
  for (const live of shown) if (live.follow && live.seen !== aimed) live.aim();
  for (const live of shown) {
    if (now - live.last < interval(live)) continue;
    live.last = now;
    live.step(now);
  }
  if (shown.length > 0) schedule();
}

function watch(live) {
  if (!listening) {
    listening = true;
    document.addEventListener('visibilitychange', schedule);
  }
  if (live.follow && !following) {
    following = true;
    document.addEventListener('pointermove', (event) => {
      pointer.x = event.clientX;
      pointer.y = event.clientY;
      pointer.inside = true;
      pointer.seq += 1;
      schedule();
    }, { passive: true });
    document.documentElement.addEventListener('mouseleave', () => {
      pointer.inside = false;
      pointer.seq += 1;
      schedule();
    });
  }
  if (!observer && typeof IntersectionObserver === 'function') {
    observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const found = [...mounted].find((live) => live.el === entry.target);
        if (found) found.visible = entry.isIntersecting;
      }
      schedule();
    });
  }
  observer?.observe(live.el);
}

export function mountMascot(el, bot, { mood = 'idle', size = 32, followPointer = false } = {}) {
  if (reducedMotion()) {
    el.innerHTML = mascotSvg(bot, mood, size);
    return { setMood: (next) => { el.innerHTML = mascotSvg(bot, next, size); }, destroy() {} };
  }
  const player = mascotPlayer(bot, mood);
  el.innerHTML = player.markup(0, size);
  const parts = {
    eyes: [0, 1].map((at) => el.querySelector(`[data-eye="${at}"]`)),
    body: el.querySelector('[data-body]'),
    rings: el.querySelector('[data-rings]'),
    move: el.querySelector('[data-move]'),
  };
  const enter = () => player.hover(true, live.elapsed);
  const leave = () => player.hover(false, live.elapsed);
  el.addEventListener('pointerenter', enter);
  el.addEventListener('pointerleave', leave);
  const live = {
    el,
    size,
    follow: followPointer,
    visible: true,
    last: -Infinity,
    start: null,
    elapsed: 0,
    seen: 0,
    aim() {
      this.seen = pointer.seq;
      if (!pointer.inside) return player.aim(null, this.elapsed);
      const box = el.getBoundingClientRect();
      const reach = Math.max(box.width, box.height, 1) * 4;
      const clamp = (value) => Math.max(-1, Math.min(1, value));
      player.aim({ x: clamp((pointer.x - box.left - box.width / 2) / reach), y: clamp((pointer.y - box.top - box.height / 2) / reach) }, this.elapsed);
    },
    step(now) {
      this.start ??= now;
      this.elapsed = (now - this.start) / 1000;
      const shot = player.frame(this.elapsed);
      shot.eyes.forEach((eye, at) => {
        const node = parts.eyes[at];
        node.setAttribute('d', eye ? eye.d : '');
        if (eye) node.setAttribute('transform', eye.matrix);
        node.setAttribute('opacity', eye ? eye.alpha : 0);
      });
      parts.body.setAttribute('d', shot.bodyPath);
      parts.body.setAttribute('opacity', shot.opacity);
      parts.rings.setAttribute('display', shot.rings ? 'inline' : 'none');
      parts.rings.setAttribute('transform', `rotate(${shot.ringAngle.toFixed(1)})`);
      parts.move.setAttribute('transform', shot.move);
    },
  };
  mounted.add(live);
  watch(live);
  schedule();
  return {
    setMood(next) {
      player.setMood(next, live.elapsed);
    },
    destroy() {
      mounted.delete(live);
      observer?.unobserve(el);
      el.removeEventListener('pointerenter', enter);
      el.removeEventListener('pointerleave', leave);
    },
  };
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
