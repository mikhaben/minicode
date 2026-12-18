import { memo } from 'react';
import { StyleSheet } from 'react-native';
import Animated, { useAnimatedStyle } from 'react-native-reanimated';
import type { ThemeTokens } from '@minicode/theme';
import { font, motion, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { useMotion } from './MotionProvider';


/**
 * The streaming caret under a reply (mockup `.caret`, app.css:263): an 8 pt block that blinks once
 * per second in two steps, from the shared clock (D50). Inactive, it stays shown.
 */
export const Caret = memo(function Caret() {
  const styles = useStyles(makeStyles);
  const { time, active } = useMotion();
  const blink = useAnimatedStyle(() => ({ opacity: active && Math.floor(time.value / (motion.caret / 2)) % 2 === 1 ? 0 : 1 }), [active]);
  return <Animated.View testID="caret" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={[styles.caret, blink]} />;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  caret: { width: 8, height: Math.round(font.body * 1.05), marginTop: 2, borderRadius: radius.xs, backgroundColor: theme.textSecondary },
});
