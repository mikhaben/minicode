import { useEffect, useSyncExternalStore } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import Animated, { Easing, withTiming } from 'react-native-reanimated';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { NATIVE_SHADOW, type ThemeTokens } from '@minicode/theme';
import { font, motion, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Frosted } from './Frosted';
import { TextButton } from './TextButton';


type ToastItem = { id: number; text: string; undo?: () => void };
let current: ToastItem | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let counter = 0;
const listeners = new Set<() => void>();
function emit() { for (const listener of listeners) listener(); }
function dismiss(id?: number) {
  if (!current || (id !== undefined && current.id !== id)) return;
  if (timer !== undefined) clearTimeout(timer);
  timer = undefined; current = undefined; emit();
}

/**
 * Shows a toast at the top, replacing any other: 1.7 s, or 3.5 s with Undo (mockup policy). The
 * timer lives here, outside any screen or sheet, so closing one never cancels it.
 */
export function toast({ text, undo, duration }: { text: string; undo?: () => void; duration?: number }) {
  if (timer !== undefined) clearTimeout(timer);
  const item = { id: ++counter, text, undo };
  current = item;
  timer = setTimeout(() => dismiss(item.id), duration ?? (undo ? motion.toastUndo : motion.toast));
  emit();
}

const ease = Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]);
/** The mockup's `drop`, by position and scale only: the toast is frosted, so its opacity never animates. */
function drop() {
  'worklet';
  return {
    initialValues: { transform: [{ translateY: -6 }, { scale: 0.96 }] },
    animations: { transform: [{ translateY: withTiming(0, { duration: motion.toastIn, easing: ease }) }, { scale: withTiming(1, { duration: motion.toastIn, easing: ease }) }] },
  };
}

/** Renders the current toast, once for the app. */
export function ToastHost() {
  const styles = useStyles(makeStyles);
  const insets = useSafeAreaInsets();
  const item = useSyncExternalStore(subscribe, snapshot);
  useEffect(() => () => dismiss(), []);
  if (!item) return null;
  return <View pointerEvents="box-none" style={[styles.host, { top: insets.top + 8 }]}>
    <Animated.View key={item.id} entering={drop} style={styles.float}>
      <Frosted tone="toast" radius={radius.md} style={styles.toast}>
        <Text accessibilityRole="alert" numberOfLines={3} style={styles.text}>{item.text}</Text>
        {item.undo && <TextButton label="Undo" tone="accent" onPress={() => { item.undo?.(); dismiss(item.id); }} />}
      </Frosted>
    </Animated.View>
  </View>;
}
function subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; }
function snapshot() { return current; }
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  host: { position: 'absolute', left: 0, right: 0, zIndex: 80, alignItems: 'center', paddingHorizontal: 20 },
  float: { maxWidth: '100%', borderRadius: radius.md, ...NATIVE_SHADOW.float },
  toast: { maxWidth: '100%', flexDirection: 'row', alignItems: 'center', gap: 12, paddingVertical: 10, paddingHorizontal: 14 },
  text: { flexShrink: 1, color: theme.text, fontSize: font.bodySmall, fontWeight: '500', textAlign: 'center' },
});
