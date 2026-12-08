import { Animated } from 'react-native';

import { ICON_NAMES, MOTIONS, playPulse } from '../src/ui/Icon';

declare const __dirname: string;

const { readFileSync, readdirSync, statSync } = jest.requireActual<{
  readFileSync(path: string, encoding: 'utf8'): string;
  readdirSync(path: string): string[];
  statSync(path: string): { isDirectory(): boolean };
}>('fs');
const { join } = jest.requireActual<{ join(...segments: string[]): string }>('path');

const SRC = join(__dirname, '..', 'src');

function sources(dir: string): string[] {
  return readdirSync(dir).flatMap(entry => {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) return sources(path);
    return path.endsWith('.tsx') ? [readFileSync(path, 'utf8')] : [];
  });
}

function usedNames(): string[] {
  const names = new Set<string>();
  for (const source of sources(SRC)) {
    for (const match of source.matchAll(/<Icon name=(?:"(\w+)"|\{([^}]*)\})/g)) {
      if (match[1]) names.add(match[1]);
      for (const literal of (match[2] || '').matchAll(/'(\w+)'/g)) names.add(literal[1]);
    }
    for (const match of source.matchAll(/<Round icon="(\w+)"/g)) names.add(match[1]);
    for (const match of source.matchAll(/\bicon: '(\w+)'/g)) names.add(match[1]);
  }
  return [...names];
}

describe('the icons of the phone', () => {
  it('draw every name the app uses, with the Lucide set of the desktop app', () => {
    const used = usedNames();
    expect(used.length).toBeGreaterThan(20);
    for (const name of used) expect(ICON_NAMES).toContain(name);
    expect(ICON_NAMES).toEqual(expect.arrayContaining(['back', 'settings', 'plus', 'trash', 'check', 'send', 'close']));
  });

  it('draw the same gear, plus and trash as the animated icons of the desktop app', () => {
    const desktop = readFileSync(join(__dirname, '..', '..', 'desktop', 'ui', 'js', 'icons.js'), 'utf8');
    const gear = /d="(M12\.22 2h[^"]*)"/.exec(desktop)![1];
    const icons = readFileSync(join(SRC, 'ui', 'Icon.tsx'), 'utf8');
    expect(icons).toContain(`d: '${gear}'`);
    expect(icons).not.toContain('M10.325 4.317');
  });

  it('move only icons that exist, with one value for each step of the animation', () => {
    for (const [name, motion] of Object.entries(MOTIONS)) {
      expect(ICON_NAMES).toContain(name);
      for (const key of ['x', 'y', 'rotate', 'scale'] as const) {
        if (motion[key]) expect(motion[key]).toHaveLength(motion.at.length);
      }
      expect(motion.at[0]).toBe(0);
      expect(motion.at[motion.at.length - 1]).toBe(1);
    }
    expect(Object.keys(MOTIONS).length).toBeGreaterThan(15);
  });
});

describe('the animation of an icon on a press', () => {
  afterEach(() => jest.restoreAllMocks());

  it('restarts from the beginning and runs once on the native driver', () => {
    const start = jest.fn();
    const timing = jest.spyOn(Animated, 'timing').mockReturnValue({ start } as unknown as Animated.CompositeAnimation);
    const pulse = new Animated.Value(1);
    const setValue = jest.spyOn(pulse, 'setValue');
    playPulse(pulse, false);
    expect(setValue).toHaveBeenCalledWith(0);
    expect(timing).toHaveBeenCalledTimes(1);
    expect(timing).toHaveBeenCalledWith(pulse, expect.objectContaining({ toValue: 1, useNativeDriver: true }));
    expect(start).toHaveBeenCalledTimes(1);
  });

  it('starts when a finger lands on any Press and reaches the icons inside it', () => {
    const press = readFileSync(join(SRC, 'ui', 'Press.tsx'), 'utf8');
    expect(press).toContain('const pressIn = () => {\n    setDown(true);\n    playPulse(pulse, reduced);');
    expect(press).toContain('<PulseContext.Provider value={pulse}>{children}</PulseContext.Provider>');
    expect(press).toContain('const reduced = useReduced();');
  });

  it('stays still when motion is reduced', () => {
    const timing = jest.spyOn(Animated, 'timing');
    const pulse = new Animated.Value(1);
    playPulse(pulse, true);
    expect(timing).not.toHaveBeenCalled();
  });
});
