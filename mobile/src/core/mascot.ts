import { AccessibilityInfo, AppState } from 'react-native';

export type AvatarStyle = 'flat' | 'plush';
export type MascotMood = 'idle' | 'working' | 'waiting' | 'responded' | 'failed' | 'asleep';

export type MascotBot = {
  id: number;
  avatarSeed?: string;
  avatarColor?: string | null;
  avatarStyle?: AvatarStyle;
};

type Player = {
  markup(elapsed: number, size: number): string;
  setMood(mood: MascotMood, elapsed?: number): void;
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
  mascotPlayer(bot: MascotBot, mood?: MascotMood): Player;
  candidates(seed: string, n?: number): Candidate[];
  silhouetteOf(seed: string): string;
  colorOf(seed: string): string;
};

const mascot: Mascot = require('../../../desktop/ui/js/mascot.js');

export const { SILHOUETTES, COLORS, FACES, mascotSvg, mascotPlayer, candidates, silhouetteOf, colorOf } = mascot;

const FRAME_MS = 33;

export type Playback = {
  setMood(mood: MascotMood): void;
  stop(): void;
};

export function playMascot(bot: MascotBot, mood: MascotMood, size: number, onFrame: (xml: string) => void): Playback {
  const player = mascotPlayer(bot, mood);
  const start = Date.now();
  let current = mood;
  let timer: ReturnType<typeof setInterval> | null = null;
  let active = AppState.currentState === 'active';
  let still = false;
  let stopped = false;

  const elapsed = () => (Date.now() - start) / 1000;
  const pause = () => {
    if (timer) clearInterval(timer);
    timer = null;
  };
  const play = () => {
    if (timer || still || stopped || !active) return;
    timer = setInterval(() => onFrame(player.markup(elapsed(), size)), FRAME_MS);
  };
  const hold = (reduced: boolean) => {
    still = reduced;
    if (still) {
      pause();
      onFrame(mascotSvg(bot, current, size));
    } else {
      play();
    }
  };

  const appState = AppState.addEventListener('change', state => {
    active = state === 'active';
    if (active) play();
    else pause();
  });
  const motion = AccessibilityInfo.addEventListener('reduceMotionChanged', hold);
  AccessibilityInfo.isReduceMotionEnabled().then(reduced => {
    if (!stopped && reduced) hold(true);
  });
  play();

  return {
    setMood(next) {
      current = next;
      if (still) onFrame(mascotSvg(bot, current, size));
      else player.setMood(next, elapsed());
    },
    stop() {
      stopped = true;
      pause();
      appState.remove();
      motion.remove();
    },
  };
}
