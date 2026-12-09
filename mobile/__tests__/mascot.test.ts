import { COLORS, FACES, SILHOUETTES, candidates, colorOf, mascotSvg, silhouetteOf } from '../src/core/mascot';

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
