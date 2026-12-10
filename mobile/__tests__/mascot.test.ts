import { AccessibilityInfo, AppState } from 'react-native';

import { COLORS, FACES, SILHOUETTES, candidates, colorOf, mascotSvg, playMascot, silhouetteOf } from '../src/core/mascot';

declare const __dirname: string;

const { readFileSync } = jest.requireActual<{ readFileSync(path: string, encoding: 'utf8'): string }>('fs');
const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');

describe('bot mascots on the phone', () => {
  const bot = { id: 4, avatarSeed: 'abc123def456' };

  it('draws the same mascot for the same seed', () => {
    expect(mascotSvg(bot, 'idle', 40)).toBe(mascotSvg({ ...bot }, 'idle', 40));
    expect(mascotSvg(bot, 'idle', 40)).toMatch(/^<svg [^>]*width="40" height="40"/);
  });

  it('spreads different seeds over every silhouette and color', () => {
    const seeds = Array.from({ length: 240 }, (_, at) => `seed-${at}`);
    expect(new Set(seeds.map(silhouetteOf)).size).toBe(SILHOUETTES.length);
    expect(new Set(seeds.map(colorOf)).size).toBe(COLORS.length);
  });

  it('lets a color from the editor win and gives each mood its own face', () => {
    const tinted = { ...bot, avatarColor: '#123abc' };
    expect(mascotSvg(tinted, 'idle')).toContain('fill="#123abc"');
    const moods = Object.keys(FACES) as (keyof typeof FACES)[];
    expect(new Set(moods.map(mood => mascotSvg(tinted, mood))).size).toBe(moods.length);
  });

  it('ignores a color that is not a six digit hex code and uses the automatic one', () => {
    const automatic = mascotSvg(bot, 'working');
    for (const hostile of ['red', '#12', '#123abcd', '"/><script>x</script>', "#123abc'onload='x"]) {
      expect(mascotSvg({ ...bot, avatarColor: hostile }, 'working')).toBe(automatic);
    }
  });

  it('falls back to a seed from the id for a bot saved before avatars', () => {
    expect(mascotSvg({ id: 4 }, 'idle')).toBe(mascotSvg({ id: 4, avatarSeed: 'bot-4' }, 'idle'));
  });

  it('offers twelve candidates covering every silhouette before one repeats', () => {
    const list = candidates('abc123def456');
    expect(list).toHaveLength(12);
    expect(list[0].seed).toBe('abc123def456');
    expect([...list.map(entry => entry.shape)].sort()).toEqual([...SILHOUETTES].sort());
    for (const entry of list) expect(silhouetteOf(entry.seed)).toBe(entry.shape);
  });

  it('keeps the MIT notice of bloub beside the other notices of the app', () => {
    const notice = readFileSync(join(__dirname, '..', 'src', 'ui', 'LICENSE'), 'utf8');
    expect(notice).toContain('Copyright (c) 2026 Jérémy Perret');
    expect(notice).toContain('pqoqubbw');
  });
});

describe('the animated mascot on the phone', () => {
  const bot = { id: 4, avatarSeed: 'abc123def456' };
  let changeApp: (state: string) => void;
  const removed = jest.fn();

  beforeEach(() => {
    jest.useFakeTimers();
    removed.mockClear();
    jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
    jest.spyOn(AccessibilityInfo, 'addEventListener').mockReturnValue({ remove: removed } as never);
    jest.spyOn(AppState, 'addEventListener').mockImplementation(((_: string, handler: (state: string) => void) => {
      changeApp = handler;
      return { remove: removed };
    }) as never);
    Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true });
  });

  afterEach(() => {
    jest.useRealTimers();
    jest.restoreAllMocks();
  });

  it('draws a new frame about thirty times a second and moves the eyes over time', () => {
    const frames: string[] = [];
    const playback = playMascot(bot, 'idle', 40, xml => frames.push(xml));
    jest.advanceTimersByTime(1000);
    expect(frames.length).toBeGreaterThanOrEqual(28);
    expect(frames.length).toBeLessThanOrEqual(31);
    expect(new Set(frames).size).toBeGreaterThan(10);
    expect(frames[0]).toMatch(/^<svg [^>]*width="40" height="40"/);
    playback.stop();
  });

  it('follows the mood it is given', () => {
    const frames: string[] = [];
    const playback = playMascot(bot, 'idle', 40, xml => frames.push(xml));
    jest.advanceTimersByTime(100);
    expect(frames[frames.length - 1]).toMatch(/data-rings[^>]*display="none"/);
    playback.setMood('working');
    jest.advanceTimersByTime(100);
    expect(frames[frames.length - 1]).toMatch(/data-rings[^>]*display="inline"/);
    playback.stop();
  });

  it('stops its timer on unmount and while the app is in the background', () => {
    const frames: string[] = [];
    const playback = playMascot(bot, 'idle', 40, xml => frames.push(xml));
    jest.advanceTimersByTime(100);
    changeApp('background');
    const parked = frames.length;
    jest.advanceTimersByTime(500);
    expect(frames.length).toBe(parked);
    changeApp('active');
    jest.advanceTimersByTime(100);
    expect(frames.length).toBeGreaterThan(parked);
    playback.stop();
    const stopped = frames.length;
    jest.advanceTimersByTime(500);
    expect(frames.length).toBe(stopped);
    expect(jest.getTimerCount()).toBe(0);
    expect(removed).toHaveBeenCalledTimes(2);
  });

  it('keeps the still drawing when the phone asks to reduce motion', async () => {
    jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(true);
    const frames: string[] = [];
    const playback = playMascot(bot, 'working', 40, xml => frames.push(xml));
    await Promise.resolve();
    expect(frames[frames.length - 1]).toBe(mascotSvg(bot, 'working', 40));
    const still = frames.length;
    jest.advanceTimersByTime(500);
    expect(frames.length).toBe(still);
    expect(jest.getTimerCount()).toBe(0);
    playback.setMood('asleep');
    expect(frames[frames.length - 1]).toBe(mascotSvg(bot, 'asleep', 40));
    playback.stop();
  });
});
