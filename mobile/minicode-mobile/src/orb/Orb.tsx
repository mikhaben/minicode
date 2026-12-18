import { memo, useEffect, useLayoutEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { View } from 'react-native';
import Animated, { useAnimatedProps, useDerivedValue, useSharedValue, type DerivedValue } from 'react-native-reanimated';
import Svg, { Path } from 'react-native-svg';
import { prefsSnapshot, subscribePrefs } from '../data/prefs';
import { useMotion } from '../motion/MotionProvider';
import { LED, type ThemeTokens } from '@minicode/theme';
import { useTheme } from '../theme/ThemeProvider';
import { matrixHeat } from './matrix';
import { matchPrims, lerpPrims, type Matches } from './morph';
import { drawOrb, MORPH, orbFit, orbInk, SETTLED_AGE, STILL_T, type Fit, type OrbFamily, type OrbState, type Prims } from './orbModel';
import { IDLE_CYCLE } from './pen';

export const ORB_ALPHA_LEVELS = 8;
const HOT_FROM = 0.5;
const HOT_OPACITY = 0.75;
export const ORB_HOLD_MS = 750;
const URGENT: readonly OrbState[] = ['attention', 'question', 'limit', 'error', 'done'];

type Pose = { state: OrbState; family: OrbFamily; fit: Fit; since: number };
type Track = Pose & { from?: Pose; start: number };
type Frame = { strokes: string[]; dots: string[]; hot: string[] };

const AnimatedPath = Animated.createAnimatedComponent(Path);
const familySnapshot = () => prefsSnapshot().prefs.orbStyle;

export function useOrbFamily(): OrbFamily {
  return useSyncExternalStore(subscribePrefs, familySnapshot);
}

function orbHold() {
  let ripe = true, waiting = false, wake = () => {};
  return {
    ripe: () => ripe,
    subscribe(listener: () => void) { wake = listener; return () => { wake = () => {}; }; },
    start() {
      ripe = false;
      const timer = setTimeout(() => { ripe = true; if (waiting) wake(); }, ORB_HOLD_MS);
      return () => clearTimeout(timer);
    },
    wait(change: boolean) { waiting = change; if (change && ripe) wake(); },
  };
}

function useHeldOrbState(state: OrbState): OrbState {
  const [hold] = useState(orbHold);
  const ripe = useSyncExternalStore(hold.subscribe, hold.ripe);
  const [held, setHeld] = useState(state);
  const shown = state !== held && (URGENT.includes(state) || ripe) ? state : held;
  if (shown !== held) setHeld(shown);
  useEffect(() => hold.start(), [hold, held]);
  useEffect(() => { hold.wait(state !== held); }, [hold, state, held]);
  return shown;
}

export function orbPhase(key: string | undefined): number {
  if (!key) return 0;
  let hash = 2166136261;
  for (let i = 0; i < key.length; i++) hash = Math.imul(hash ^ key.charCodeAt(i), 16777619);
  return ((hash >>> 0) % 1_000_000) / 1_000_000 * IDLE_CYCLE;
}

function round(x: number): number {
  'worklet';
  return Math.round(x * 100) / 100;
}

export function orbFrame(prims: Prims, slot: number, leds = false): Frame {
  'worklet';
  const unit = slot / prims.size;
  const strokes: string[] = [], dots: string[] = [];
  for (let i = 0; i < ORB_ALPHA_LEVELS; i++) { strokes.push(''); dots.push(''); }
  const level = (a: number) => Math.min(ORB_ALPHA_LEVELS, Math.round(a * ORB_ALPHA_LEVELS));
  for (const s of prims.strokes) {
    const at = level(s.a);
    if (at <= 0) continue;
    const x1 = s.x1 * unit, y1 = s.y1 * unit, x2 = s.x2 * unit, y2 = s.y2 * unit;
    const length = Math.hypot(x2 - x1, y2 - y1);
    const ux = length > 1e-6 ? (x2 - x1) / length : 1, uy = length > 1e-6 ? (y2 - y1) / length : 0;
    const half = s.w * unit / 2;
    const ax = ux * half, ay = uy * half, cx = -uy * half, cy = ux * half;
    const sx = x1 - ax, sy = y1 - ay, ex = x2 + ax, ey = y2 + ay;
    strokes[at - 1] += `M${round(sx + cx)} ${round(sy + cy)}L${round(ex + cx)} ${round(ey + cy)}L${round(ex - cx)} ${round(ey - cy)}L${round(sx - cx)} ${round(sy - cy)}Z`;
  }
  let hot = '';
  for (const d of prims.dots) {
    const at = level(d.a);
    if (at <= 0) continue;
    const r = round(d.r * unit), x = d.x * unit, y = d.y * unit;
    const circle = `M${round(x - r)} ${round(y)}a${r} ${r} 0 1 0 ${round(2 * r)} 0a${r} ${r} 0 1 0 ${round(-2 * r)} 0`;
    dots[at - 1] += circle;
    if (leds && matrixHeat(d) >= HOT_FROM) hot += circle;
  }
  return { strokes, dots, hot: [hot] };
}

const Layer = memo(function Layer({ frame, kind, index, color, opacity }: { frame: DerivedValue<Frame>; kind: keyof Frame; index: number; color: string; opacity: number }) {
  const props = useAnimatedProps(() => ({ d: frame.value[kind][index] ?? '' }));
  return <AnimatedPath animatedProps={props} fill={color} fillOpacity={opacity} />;
});

function orbColor(theme: ThemeTokens, state: OrbState, tinted = false): string {
  const ink = orbInk(state);
  return ink === 'active' ? tinted ? theme.working : theme.text : ink === 'needs' ? theme.needs : ink === 'failed' ? theme.failed : ink === 'done' ? theme.done : theme.textTertiary;
}

const LEVELS = Array.from({ length: ORB_ALPHA_LEVELS }, (_, index) => index);

export const Orb = memo(function Orb({ state, size, family, tinted = false, inStepWith, testID = 'orb' }: {
  state: OrbState; size: number; family?: OrbFamily; tinted?: boolean; inStepWith?: string; testID?: string;
}) {
  const chosen = useOrbFamily();
  const shape = family ?? chosen;
  const shown = useHeldOrbState(state);
  const theme = useTheme();
  const { time, active } = useMotion();
  const fit = useMemo(() => orbFit(shape, shown, size), [shape, shown, size]);
  const phase = useMemo(() => orbPhase(inStepWith), [inStepWith]);
  const track = useSharedValue<Track>({ state: shown, family: shape, fit, since: time.get() / 1000 - SETTLED_AGE, start: 0 });
  const matched = useSharedValue<{ start: number; matches?: Matches }>({ start: -1 });
  useLayoutEffect(() => {
    const previous = track.get();
    if (previous.state === shown && previous.family === shape && previous.fit === fit) return;
    const now = time.get() / 1000;
    const { from: _from, start: _start, ...pose } = previous;
    track.set({ state: shown, family: shape, fit, since: now, start: now, ...(active ? { from: pose } : {}) });
  }, [track, time, shown, shape, fit, active]);
  const frame = useDerivedValue(() => {
    const now = time.value / 1000;
    const tr = track.value;
    const t = active ? now + phase : STILL_T;
    const target = drawOrb(tr.family, tr.state, size, t, active ? now - tr.since : SETTLED_AGE, tr.fit);
    const f = tr.from && active ? (now - tr.start) / MORPH : 1;
    const leds = tr.family === 'matrix';
    if (f >= 1 || !tr.from) return orbFrame(target, size, leds);
    const source = drawOrb(tr.from.family, tr.from.state, size, t, now - tr.from.since, tr.from.fit);
    let cache = matched.value;
    if (cache.start !== tr.start || !cache.matches) {
      cache = { start: tr.start, matches: matchPrims(source, target) };
      matched.value = cache;
    }
    return orbFrame(lerpPrims(source, target, cache.matches!, Math.max(0, f)), size, leds);
  });
  const color = orbColor(theme, shown, tinted);
  return <View testID={testID} nativeID={`orb:${shape}:${shown}`} pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={{ width: size, height: size }}>
    <Svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
      {LEVELS.map(index => <Layer key={`s${index}`} frame={frame} kind="strokes" index={index} color={color} opacity={(index + 1) / ORB_ALPHA_LEVELS} />)}
      {LEVELS.map(index => <Layer key={`d${index}`} frame={frame} kind="dots" index={index} color={color} opacity={(index + 1) / ORB_ALPHA_LEVELS} />)}
      {shape === 'matrix' && <Layer frame={frame} kind="hot" index={0} color={LED.hot} opacity={HOT_OPACITY} />}
    </Svg>
  </View>;
});
