import { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import Animated, { Easing, useAnimatedStyle } from 'react-native-reanimated';
import type { SessionRowStatus } from '@minicode/core';
import { useMotion } from '../motion/MotionProvider';
import { font, radius, size } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';


type DotStatus = SessionRowStatus | 'scheduled';
export const STATUS_LABEL: Record<DotStatus, string> = { needs: 'Needs you', failed: 'Failed', unseen: 'Finished, not opened', working: 'Working', sending: 'Sending…', background: 'Background', idle: 'Idle', scheduled: 'Scheduled to resume at reset' };

// Desktop Tailwind theme.css --animate-pulse: 2 s, cubic-bezier(0.4, 0, 0.6, 1),
// full opacity at the ends and half opacity at the midpoint.
const PULSE_MS = 2000;
const pulseEase = Easing.bezierFn(0.4, 0, 0.6, 1);
const PAUSE_BAR_WIDTH = 2;
const PAUSE_BAR_HEIGHT = size.dot + 1;
const PAUSE_BAR_GAP = 2;

const PULSING: readonly DotStatus[] = ['needs', 'failed', 'unseen'];

export const StatusDot = memo(function StatusDot({ status, label, accessibilityLabel }: { status: DotStatus; label?: string; accessibilityLabel?: string }) {
  const theme = useTheme();
  const { time, active } = useMotion(PULSING.includes(status));
  const pulse = useAnimatedStyle(() => {
    const phase = (time.value % PULSE_MS) / PULSE_MS;
    return { opacity: active ? 1 - 0.5 * pulseEase(phase < 0.5 ? phase * 2 : (1 - phase) * 2) : 1 };
  });
  if (status === 'idle') return null;
  const ink = status === 'needs' || status === 'scheduled' ? theme.needs : status === 'failed' ? theme.failed : status === 'unseen' ? theme.done : theme.working;
  return <View accessible accessibilityLabel={accessibilityLabel ?? STATUS_LABEL[status]} style={styles.box}>
    {status === 'scheduled'
      ? <View testID="scheduled-pause" style={styles.pause}>
        <View style={[styles.pauseBar, { backgroundColor: ink }]} />
        <View style={[styles.pauseBar, { backgroundColor: ink }]} />
      </View>
      : <Animated.View testID={`${status}-dot`} style={[styles.dot, { backgroundColor: ink }, PULSING.includes(status) && pulse]} />}
    {label && <Text numberOfLines={1} style={[styles.label, { color: ink }]}>{label}</Text>}
  </View>;
});
const styles = StyleSheet.create({
  box: { flexShrink: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 4 },
  dot: { width: size.dot, height: size.dot, borderRadius: size.dot / 2 },
  pause: { flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: PAUSE_BAR_GAP },
  pauseBar: { width: PAUSE_BAR_WIDTH, height: PAUSE_BAR_HEIGHT, borderRadius: radius.pill },
  label: { flexShrink: 1, fontSize: font.meta },
});
