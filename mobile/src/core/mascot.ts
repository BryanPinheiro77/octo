export type AvatarStyle = 'flat' | 'plush';
export type MascotMood = 'idle' | 'working' | 'waiting' | 'responded' | 'failed' | 'asleep';

export type MascotBot = {
  id: number;
  avatarSeed?: string;
  avatarColor?: string | null;
  avatarStyle?: AvatarStyle;
};

export type Candidate = {
  seed: string;
  shape: string;
};

type Mascot = {
  SILHOUETTES: string[];
  COLORS: string[];
  FACES: Record<MascotMood, string>;
  mascotSvg(bot: MascotBot, mood?: MascotMood, size?: number): string;
  candidates(seed: string, n?: number): Candidate[];
  silhouetteOf(seed: string): string;
  colorOf(seed: string): string;
};

const mascot: Mascot = require('../../../desktop/ui/js/mascot.js');

export const { SILHOUETTES, COLORS, FACES, mascotSvg, candidates, silhouetteOf, colorOf } = mascot;
