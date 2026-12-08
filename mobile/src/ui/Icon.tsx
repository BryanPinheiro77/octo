import { createContext, useContext } from 'react';
import { AccessibilityInfo, Animated } from 'react-native';
import Svg, { Circle, Line, Path, Rect } from 'react-native-svg';

import { ICON_MS } from '../theme/motion';

type Shape =
  | { tag: 'path'; d: string }
  | { tag: 'circle'; cx: number; cy: number; r: number }
  | { tag: 'line'; x1: number; y1: number; x2: number; y2: number }
  | { tag: 'rect'; x: number; y: number; width: number; height: number; rx: number };

const SHAPES = {
  back: [{ tag: 'path', d: 'm15 18-6-6 6-6' }],
  settings: [{ tag: 'path', d: 'M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z' }, { tag: 'circle', cx: 12, cy: 12, r: 3 }],
  menu: [{ tag: 'line', x1: 4, y1: 6, x2: 20, y2: 6 }, { tag: 'line', x1: 4, y1: 12, x2: 20, y2: 12 }, { tag: 'line', x1: 4, y1: 18, x2: 20, y2: 18 }],
  send: [{ tag: 'path', d: 'm5 12 7-7 7 7' }, { tag: 'path', d: 'M12 19V5' }],
  close: [{ tag: 'path', d: 'M18 6 6 18' }, { tag: 'path', d: 'm6 6 12 12' }],
  chevron: [{ tag: 'path', d: 'm6 9 6 6 6-6' }],
  list: [{ tag: 'path', d: 'M3 5h.01' }, { tag: 'path', d: 'M3 12h.01' }, { tag: 'path', d: 'M3 19h.01' }, { tag: 'path', d: 'M8 5h13' }, { tag: 'path', d: 'M8 12h13' }, { tag: 'path', d: 'M8 19h13' }],
  board: [{ tag: 'path', d: 'M5 3v14' }, { tag: 'path', d: 'M12 3v8' }, { tag: 'path', d: 'M19 3v18' }],
  folder: [{ tag: 'path', d: 'M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z' }],
  up: [{ tag: 'path', d: 'M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z' }, { tag: 'path', d: 'M12 10v6' }, { tag: 'path', d: 'm9 13 3-3 3 3' }],
  branch: [{ tag: 'circle', cx: 18, cy: 6, r: 3 }, { tag: 'line', x1: 6, y1: 3, x2: 6, y2: 15 }, { tag: 'circle', cx: 6, cy: 18, r: 3 }, { tag: 'path', d: 'M18 9a9 9 0 0 1-9 9' }],
  bolt: [{ tag: 'path', d: 'M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z' }],
  plus: [{ tag: 'path', d: 'M5 12h14' }, { tag: 'path', d: 'M12 5v14' }],
  pencil: [{ tag: 'path', d: 'M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7' }, { tag: 'path', d: 'M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z' }],
  diff: [{ tag: 'path', d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z' }, { tag: 'path', d: 'M9 10h6' }, { tag: 'path', d: 'M12 13V7' }, { tag: 'path', d: 'M9 17h6' }],
  merge: [{ tag: 'circle', cx: 18, cy: 18, r: 3 }, { tag: 'circle', cx: 6, cy: 6, r: 3 }, { tag: 'path', d: 'M6 21V9a9 9 0 0 0 9 9' }],
  recover: [{ tag: 'path', d: 'M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8' }, { tag: 'path', d: 'M21 3v5h-5' }, { tag: 'path', d: 'M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16' }, { tag: 'path', d: 'M8 16H3v5' }],
  stop: [{ tag: 'rect', x: 3, y: 3, width: 18, height: 18, rx: 2 }],
  trash: [{ tag: 'path', d: 'M3 6h18' }, { tag: 'path', d: 'M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2' }, { tag: 'path', d: 'M19 8v12c0 1-1 2-2 2H7c-1 0-2-1-2-2V8' }, { tag: 'line', x1: 10, y1: 11, x2: 10, y2: 17 }, { tag: 'line', x1: 14, y1: 11, x2: 14, y2: 17 }],
  search: [{ tag: 'circle', cx: 11, cy: 11, r: 8 }, { tag: 'path', d: 'm21 21-4.3-4.3' }],
  copy: [{ tag: 'rect', x: 8, y: 8, width: 14, height: 14, rx: 2 }, { tag: 'path', d: 'M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2' }],
  check: [{ tag: 'path', d: 'M4 12 9 17L20 6' }],
  attach: [{ tag: 'path', d: 'M6 7.90909V16C6 19.3137 8.68629 22 12 22V22C15.3137 22 18 19.3137 18 16V6C18 3.79086 16.2091 2 14 2V2C11.7909 2 10 3.79086 10 6V15.1818C10 16.2864 10.8954 17.1818 12 17.1818V17.1818C13.1046 17.1818 14 16.2864 14 15.1818V8' }],
  photo: [{ tag: 'rect', x: 3, y: 3, width: 18, height: 18, rx: 2 }, { tag: 'circle', cx: 9, cy: 9, r: 2 }, { tag: 'path', d: 'm21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21' }],
  camera: [{ tag: 'path', d: 'M13.997 4a2 2 0 0 1 1.76 1.05l.486.9A2 2 0 0 0 18.003 7H20a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2h1.997a2 2 0 0 0 1.759-1.048l.489-.904A2 2 0 0 1 10.004 4z' }, { tag: 'circle', cx: 12, cy: 13, r: 3 }],
  file: [{ tag: 'path', d: 'M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z' }, { tag: 'path', d: 'M14 2v4a2 2 0 0 0 2 2h4' }, { tag: 'path', d: 'M10 9H8' }, { tag: 'path', d: 'M16 13H8' }, { tag: 'path', d: 'M16 17H8' }],
  offline: [{ tag: 'path', d: 'M12 20h.01' }, { tag: 'path', d: 'M8.5 16.429a5 5 0 0 1 7 0' }, { tag: 'path', d: 'M5 12.859a10 10 0 0 1 5.17-2.69' }, { tag: 'path', d: 'M19 12.859a10 10 0 0 0-2.007-1.523' }, { tag: 'path', d: 'M2 8.82a15 15 0 0 1 4.177-2.643' }, { tag: 'path', d: 'M22 8.82a15 15 0 0 0-11.288-3.764' }, { tag: 'path', d: 'm2 2 20 20' }],
} satisfies Record<string, readonly Shape[]>;

type Motion = {
  at: number[];
  x?: number[];
  y?: number[];
  rotate?: number[];
  scale?: number[];
};

export const MOTIONS: Partial<Record<keyof typeof SHAPES, Motion>> = {
  back: { at: [0, 0.4, 1], x: [0, -2, 0] },
  settings: { at: [0, 1], rotate: [0, 180] },
  menu: { at: [0, 0.5, 1], scale: [1, 0.88, 1] },
  send: { at: [0, 0.5, 1], y: [0, -3, 0] },
  close: { at: [0, 1], rotate: [0, 90] },
  chevron: { at: [0, 0.4, 1], y: [0, 2, 0] },
  up: { at: [0, 0.4, 1], y: [0, -2, 0] },
  branch: { at: [0, 0.5, 1], scale: [1, 1.15, 1] },
  bolt: { at: [0, 0.3, 1], rotate: [0, -8, 0], scale: [1, 1.2, 1] },
  plus: { at: [0, 1], rotate: [0, 180] },
  pencil: { at: [0, 0.33, 0.66, 1], x: [0, -1, 1.5, 0], y: [0, 1.5, -1, 0], rotate: [0, 0.5, -0.5, 0] },
  merge: { at: [0, 0.5, 1], scale: [1, 1.15, 1] },
  recover: { at: [0, 1], rotate: [0, 360] },
  trash: { at: [0, 0.33, 0.66, 1], rotate: [0, -8, 8, 0] },
  search: { at: [0, 0.33, 0.66, 1], x: [0, 0, -3, 0], y: [0, -4, 0, 0] },
  copy: { at: [0, 0.5, 1], scale: [1, 1.12, 1] },
  check: { at: [0, 0.25, 1], scale: [0.5, 1.1, 1] },
  attach: { at: [0, 0.33, 0.66, 1], rotate: [0, -14, 10, 0] },
  file: { at: [0, 0.5, 1], scale: [1, 1.1, 1] },
};

export const ICON_NAMES = Object.keys(SHAPES) as IconName[];

export type IconName = keyof typeof SHAPES;

type Props = {
  name: IconName;
  size: number;
  color: string;
  stroke?: number;
};

const VIEW_BOX = '0 0 24 24';
const DEFAULT_STROKE = 2;
const VIEW_UNITS = 24;

export const PulseContext = createContext<Animated.Value | null>(null);

let systemReduced = false;
AccessibilityInfo.isReduceMotionEnabled().then(enabled => {
  systemReduced = enabled;
});
AccessibilityInfo.addEventListener('reduceMotionChanged', enabled => {
  systemReduced = enabled;
});

export function playPulse(pulse: Animated.Value, reduced: boolean): void {
  if (reduced || systemReduced) return;
  pulse.setValue(0);
  Animated.timing(pulse, { toValue: 1, duration: ICON_MS, useNativeDriver: true }).start();
}

function transformOf(motion: Motion, pulse: Animated.Value, size: number) {
  const unit = size / VIEW_UNITS;
  const along = (values: number[], scale: number) => pulse.interpolate({ inputRange: motion.at, outputRange: values.map(value => value * scale) });
  const degrees = (values: number[]) => pulse.interpolate({ inputRange: motion.at, outputRange: values.map(value => `${value}deg`) });
  return [
    ...(motion.x ? [{ translateX: along(motion.x, unit) }] : []),
    ...(motion.y ? [{ translateY: along(motion.y, unit) }] : []),
    ...(motion.rotate ? [{ rotate: degrees(motion.rotate) }] : []),
    ...(motion.scale ? [{ scale: along(motion.scale, 1) }] : []),
  ];
}

export function Icon({ name, size, color, stroke = DEFAULT_STROKE }: Props) {
  const pulse = useContext(PulseContext);
  const motion = MOTIONS[name];
  const line = { stroke: color, strokeWidth: stroke, strokeLinecap: 'round', strokeLinejoin: 'round' } as const;
  const drawing = (
    <Svg width={size} height={size} viewBox={VIEW_BOX} fill="none">
      {SHAPES[name].map((shape: Shape, index) => {
        switch (shape.tag) {
          case 'path':
            return <Path key={index} d={shape.d} {...line} />;
          case 'circle':
            return <Circle key={index} cx={shape.cx} cy={shape.cy} r={shape.r} {...line} />;
          case 'line':
            return <Line key={index} x1={shape.x1} y1={shape.y1} x2={shape.x2} y2={shape.y2} {...line} />;
          case 'rect':
            return <Rect key={index} x={shape.x} y={shape.y} width={shape.width} height={shape.height} rx={shape.rx} {...line} />;
        }
      })}
    </Svg>
  );
  if (!pulse || !motion) return drawing;
  return <Animated.View style={{ transform: transformOf(motion, pulse, size) }}>{drawing}</Animated.View>;
}
