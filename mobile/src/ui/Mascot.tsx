import { useEffect, useRef, useState } from 'react';
import { SvgXml } from 'react-native-svg';

import type { MascotBot, MascotMood, Playback } from '../core/mascot';
import { mascotSvg, playMascot } from '../core/mascot';

type Props = {
  bot: MascotBot;
  mood: MascotMood;
  size: number;
};

export function Mascot({ bot, mood, size }: Props) {
  const [xml, setXml] = useState(() => mascotSvg(bot, mood, size));
  const playback = useRef<Playback | null>(null);
  const latest = useRef(mood);
  latest.current = mood;

  useEffect(() => {
    const started = playMascot(bot, latest.current, size, setXml);
    playback.current = started;
    return started.stop;
  }, [bot.id, bot.avatarSeed, bot.avatarColor, size]);

  useEffect(() => {
    playback.current?.setMood(mood);
  }, [mood]);

  return <SvgXml xml={xml} width={size} height={size} />;
}
