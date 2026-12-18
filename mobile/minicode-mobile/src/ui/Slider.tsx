import { useEffect } from 'react';
import { StyleSheet, View, type AccessibilityActionEvent, type LayoutChangeEvent } from 'react-native';
import { Gesture, GestureDetector } from 'react-native-gesture-handler';
import { LinearGradient } from 'expo-linear-gradient';
import Animated, { runOnJS, runOnUI, useAnimatedStyle, useSharedValue } from 'react-native-reanimated';
import { useStyles } from '../theme/ThemeProvider';
import { NATIVE_SHADOW, type ThemeTokens } from '@minicode/theme';


const THUMB = 22;
const TRACK = 6;
/** One VoiceOver increment or decrement moves the value by 5% of the range. */
const ACCESSIBILITY_STEP = 0.05;

/** The value a touch at `x` points to on a track `width` wide: the thumb's center travels `THUMB / 2` in from each edge. */
export function sliderValue(x: number, width: number, min: number, max: number, step = 1): number {
  'worklet';
  const travel = Math.max(1, width - THUMB);
  const fraction = Math.min(1, Math.max(0, (x - THUMB / 2) / travel));
  return Math.min(max, Math.max(min, min + Math.round(fraction * (max - min) / step) * step));
}

/**
 * The mockup's range input: a 6 pt track painted with `track` colors, a 22 pt white thumb, a tap
 * or drag anywhere on it picks a snapped value. The thumb stays on the UI thread.
 */
export function Slider({ label, value, min, max, step, track, onChange, onComplete }: { label: string; value: number; min: number; max: number; step?: number; track: readonly string[]; onChange: (value: number) => void; onComplete?: () => void }) {
  const styles = useStyles(makeStyles);
  const width = useSharedValue(0);
  const position = useSharedValue(value);
  const dragging = useSharedValue(false);
  useEffect(() => {
    runOnUI((next: number) => { 'worklet'; if (!dragging.get()) position.set(next); })(value);
  }, [value, dragging, position]);
  const thumb = useAnimatedStyle(() => ({ transform: [{ translateX: (max > min ? (position.get() - min) / (max - min) : 0) * Math.max(0, width.get() - THUMB) }] }));
  const pick = (x: number) => {
    'worklet';
    if (width.get() <= 0) return;
    const next = sliderValue(x, width.get(), min, max, step ?? 1);
    if (next === position.get()) return;
    position.set(next);
    runOnJS(onChange)(next);
  };
  const gesture = Gesture.Pan().withTestId(`slider ${label}`).minDistance(0)
    .onBegin(event => { dragging.set(true); pick(event.x); })
    .onUpdate(event => { pick(event.x); })
    .onFinalize(() => { dragging.set(false); if (onComplete) runOnJS(onComplete)(); });
  const accessibilityStep = step ?? Math.max(1, Math.round((max - min) * ACCESSIBILITY_STEP));
  const adjust = (event: AccessibilityActionEvent) => {
    const direction = event.nativeEvent.actionName === 'increment' ? 1 : event.nativeEvent.actionName === 'decrement' ? -1 : 0;
    if (!direction) return;
    const index = (position.get() - min) / accessibilityStep;
    const next = min + (direction > 0 ? Math.floor(index) + 1 : Math.ceil(index) - 1) * accessibilityStep;
    const snapped = Math.min(max, Math.max(min, next));
    position.set(snapped);
    onChange(snapped);
    onComplete?.();
  };
  return <GestureDetector gesture={gesture}>
    <View accessible accessibilityRole="adjustable" accessibilityLabel={label} accessibilityValue={{ min, max, now: value }}
      accessibilityActions={[{ name: 'increment' }, { name: 'decrement' }]} onAccessibilityAction={adjust}
      onLayout={(event: LayoutChangeEvent) => { width.set(event.nativeEvent.layout.width); }} style={styles.hit}>
      <LinearGradient colors={track as readonly [string, string, ...string[]]} start={{ x: 0, y: 0 }} end={{ x: 1, y: 0 }} style={styles.track} />
      <Animated.View pointerEvents="none" style={[styles.thumb, thumb]} />
    </View>
  </GestureDetector>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  hit: { height: 32, justifyContent: 'center' },
  track: { height: TRACK, borderRadius: TRACK / 2 },
  thumb: { position: 'absolute', left: 0, top: (32 - THUMB) / 2, width: THUMB, height: THUMB, borderRadius: THUMB / 2, backgroundColor: theme.text, ...NATIVE_SHADOW.thumb },
});
