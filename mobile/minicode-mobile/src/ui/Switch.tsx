import { useEffect } from 'react';
import { Pressable, StyleSheet } from 'react-native';
import Animated, { Easing, useAnimatedStyle, useSharedValue, withTiming } from 'react-native-reanimated';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { motion, radius, size } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


const TRAVEL = size.switchWidth - size.switchThumb - 6;
const ease = Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]);

/** The mockup's 44×26 switch: the thumb slides on the UI thread over the accent or `strokeStrong` track. */
export function Switch({ label, value, onChange, disabled = false }: { label: string; value: boolean; onChange: (value: boolean) => void; disabled?: boolean }) {
  const styles = useStyles(makeStyles);
  const offset = useSharedValue(value ? TRAVEL : 0);
  useEffect(() => { offset.value = withTiming(value ? TRAVEL : 0, { duration: motion.switch, easing: ease }); }, [offset, value]);
  const thumb = useAnimatedStyle(() => ({ transform: [{ translateX: offset.value }] }));
  return <Pressable accessibilityRole="switch" accessibilityLabel={label} accessibilityState={{ checked: value, disabled }} disabled={disabled} hitSlop={9}
    onPress={() => onChange(!value)} style={[styles.track, value && styles.on, disabled && styles.disabled]}>
    <Animated.View style={[styles.thumb, thumb]} />
  </Pressable>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  track: { width: size.switchWidth, height: size.switchHeight, borderRadius: radius.pill, backgroundColor: theme.strokeStrong, padding: 3 },
  on: { backgroundColor: theme.accent },
  disabled: { opacity: OPACITY.disabled },
  thumb: { width: size.switchThumb, height: size.switchThumb, borderRadius: size.switchThumb / 2, backgroundColor: theme.thumb },
});
