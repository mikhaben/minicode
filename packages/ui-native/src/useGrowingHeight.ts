import { useCallback, useEffect, useRef, useState } from 'react';
import { useAnimatedStyle, useSharedValue, withTiming, type WithTimingConfig } from 'react-native-reanimated';
import { scheduleOnRN } from 'react-native-worklets';

/** A bound no field reaches, leaving the height to React's value. */
const UNPINNED = 100000;

export function useGrowingHeight(min: number, max: number, timing: WithTimingConfig) {
  const [rest, setRest] = useState({ height: min });
  const target = useRef(min), measured = useRef(false), flying = useRef(false);
  const measurement = useRef(0);
  const pin = useSharedValue<number | null>(null);
  const style = useAnimatedStyle(() => {
    const pinned = pin.get();
    return { minHeight: pinned ?? 0, maxHeight: pinned ?? UNPINNED };
  });
  const land = useCallback((height: number, version: number) => {
    if (version === measurement.current) setRest({ height });
  }, []);
  useEffect(() => {
    if (target.current !== rest.height) return;
    flying.current = false;
    pin.set(null);
  }, [rest, pin]);
  const measure = useCallback((height: number) => {
    const next = Math.min(Math.max(height, min), max);
    if (next === target.current && measured.current) return;
    const grows = next > target.current;
    target.current = next;
    const version = ++measurement.current;
    if (!measured.current) { measured.current = true; land(next, version); return; }
    if (grows) { flying.current = true; pin.set(next); land(next, version); return; }
    if (!flying.current) { flying.current = true; pin.set(rest.height); }
    pin.set(withTiming(next, timing, finished => { if (finished) scheduleOnRN(land, next, version); }));
  }, [min, max, timing, pin, rest.height, land]);
  return { height: rest.height, pin: style, measure };
}
