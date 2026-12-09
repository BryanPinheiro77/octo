import { SvgXml } from 'react-native-svg';

import type { MascotBot, MascotMood } from '../core/mascot';
import { mascotSvg } from '../core/mascot';

type Props = {
  bot: MascotBot;
  mood: MascotMood;
  size: number;
};

export function Mascot({ bot, mood, size }: Props) {
  return <SvgXml xml={mascotSvg(bot, mood, size)} width={size} height={size} />;
}
