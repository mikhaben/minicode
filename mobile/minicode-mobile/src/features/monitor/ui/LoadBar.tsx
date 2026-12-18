import { memo, useEffect } from 'react';
import { StyleSheet, View } from 'react-native';
import Animated, { Easing, useAnimatedStyle, useSharedValue, withTiming } from 'react-native-reanimated';
import type { ThemeTokens } from '@minicode/theme';
import { motion, radius } from '../../../theme/type';
import { useStyles } from '../../../theme/ThemeProvider';


const ease = Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]);
/** Long enough to read as a glide, well inside the 2 s sample cadence (D05). */
const GLIDE = 600;

/** A used-share bar whose fill glides to each new sample on the UI thread. */
export const LoadBar = memo(function LoadBar({ percent, color, thin = false }: { percent: number; color: string; thin?: boolean }) {
  const styles = useStyles(makeStyles);
  const track = useSharedValue(0);
  const progress = useSharedValue(0);
  useEffect(() => { progress.value = withTiming(Math.min(100, Math.max(0, percent)), { duration: GLIDE, easing: ease }); }, [progress, percent]);
  const fill = useAnimatedStyle(() => ({ width: track.value * progress.value / 100 }));
  return <View style={[styles.track, thin && styles.thin]} onLayout={event => { track.value = event.nativeEvent.layout.width; }}>
    <Animated.View style={[styles.fill, { backgroundColor: color }, fill]} />
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  track: { flex: 1, height: 8, borderRadius: radius.pill, backgroundColor: theme.fillControl, overflow: 'hidden' },
  thin: { height: 4, borderRadius: radius.pill },
  fill: { height: '100%', borderRadius: radius.pill },
});
