import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useSyncExternalStore, type ReactNode } from 'react';
import { NavigationContext } from '@react-navigation/native';
import { useFrameCallback, useSharedValue, type SharedValue } from 'react-native-reanimated';
import { bindClock, clockState, subscribeClock } from './clock';


type Motion = { time: SharedValue<number>; still: SharedValue<number>; running: boolean; retain: () => () => void };
const MotionContext = createContext<Motion | undefined>(undefined);

/**
 * The one UI-thread clock (D50): milliseconds in `time`, advanced only while the app is active,
 * Reduce Motion is off and at least one consumer animates. A frame callback, and every animated
 * style that reads the clock, runs on each frame, so an idle app must not tick it.
 */
export function MotionProvider({ children }: { children: ReactNode }) {
  const time = useSharedValue(0);
  const still = useSharedValue(0);
  const state = useSyncExternalStore(subscribeClock, clockState);
  const running = state.appActive && !state.reduceMotion;
  const frame = useFrameCallback(info => { time.value = info.timeSinceFirstFrame; }, false);
  const consumers = useRef(0);
  const live = useRef(running);
  const sync = useCallback(() => frame.setActive(live.current && consumers.current > 0), [frame]);
  useEffect(() => bindClock(), []);
  useEffect(() => { live.current = running; sync(); }, [running, sync]);
  const retain = useCallback(() => {
    consumers.current++;
    sync();
    return () => { consumers.current--; sync(); };
  }, [sync]);
  const value = useMemo(() => ({ time, still, running, retain }), [time, still, running, retain]);
  return <MotionContext.Provider value={value}>{children}</MotionContext.Provider>;
}

/**
 * The clock for a consumer that wants to `animate`, and whether it does: the clock runs and its
 * screen is focused. An inactive consumer gets a value that never changes, so its animated styles
 * do not run each frame, and shows its rest frame (perf test 22).
 */
export function useMotion(animate = true): { time: SharedValue<number>; active: boolean } {
  const motion = useContext(MotionContext);
  if (!motion) throw new Error('MotionProvider is missing');
  const active = useMotionAllowed(motion, animate);
  const { retain } = motion;
  useEffect(() => active ? retain() : undefined, [active, retain]);
  return { time: active ? motion.time : motion.still, active };
}

/**
 * Whether motion may play here: the consumer wants it, the clock can run and the screen is
 * focused. A consumer that does not want motion follows no focus changes, so it does not render
 * again when its screen is covered or uncovered.
 */
function useMotionAllowed(motion: Motion, wanted = true): boolean {
  const navigation = useContext(NavigationContext);
  const follows = wanted && motion.running;
  const subscribe = useCallback((listener: () => void) => {
    if (!navigation || !follows) return () => {};
    const focus = navigation.addListener('focus', listener);
    const blur = navigation.addListener('blur', listener);
    return () => { focus(); blur(); };
  }, [navigation, follows]);
  return useSyncExternalStore(subscribe, () => follows && (navigation?.isFocused() ?? true));
}

/** Whether a one-off animation, such as a transition, may play here; it does not run the clock. */
export function useMotionPlays(): boolean {
  const motion = useContext(MotionContext);
  if (!motion) throw new Error('MotionProvider is missing');
  return useMotionAllowed(motion);
}
