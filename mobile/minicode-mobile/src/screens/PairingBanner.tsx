import { useEffect } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import Animated, { Easing, useAnimatedStyle, useSharedValue, withDelay, withTiming } from 'react-native-reanimated';
import type { ThemeTokens } from '@minicode/theme';
import { useMotionPlays } from '../motion/MotionProvider';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { font, lineHeight, motion, radius, size, space } from '../theme/type';
import { Icon } from '../ui/Icon';

const ARRIVAL = { duration: motion.sheet * 2, easing: Easing.bezier(motion.pop[0], motion.pop[1], motion.pop[2], motion.pop[3]) };
const PRESS = { duration: motion.fade, easing: Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]) };

export function PairingBanner({ resumes, onPress }: { resumes: boolean; onPress: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const plays = useMotionPlays();
  const arrived = useSharedValue(0);
  const pressed = useSharedValue(0);
  useEffect(() => { arrived.set(plays ? withDelay(motion.fade, withTiming(1, ARRIVAL)) : 1); }, [arrived, plays]);
  const card = useAnimatedStyle(() => ({ transform: [{ scale: 1 - 0.02 * pressed.get() }] }));
  const plus = useAnimatedStyle(() => ({ transform: [{ scale: 0.6 + 0.4 * arrived.get() }, { rotate: `${90 * (arrived.get() - 1 + pressed.get())}deg` }] }));
  const title = resumes ? 'Resume pairing' : 'Add a machine';
  const detail = resumes ? 'Finish connecting your computer' : 'Scan its code or paste a link';
  return <Animated.View style={card}>
    <Pressable accessibilityRole="button" accessibilityLabel={title} accessibilityHint={detail} onPress={onPress}
      onPressIn={() => { pressed.set(withTiming(1, PRESS)); }} onPressOut={() => { pressed.set(withTiming(0, PRESS)); }} style={styles.card}>
      <Animated.View style={[styles.plus, plus]}><Icon name="plus" size={24} color={theme.onAccent} strokeWidth={2.25} /></Animated.View>
      <View style={styles.words}>
        <Text numberOfLines={1} style={styles.title}>{title}</Text>
        <Text numberOfLines={1} style={styles.detail}>{detail}</Text>
      </View>
    </Pressable>
  </Animated.View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { flexDirection: 'row', alignItems: 'center', gap: 14, padding: 14, borderRadius: radius.xl, borderWidth: 1, borderColor: theme.accentLine, backgroundColor: theme.accentSoft },
  plus: { width: size.hit, height: size.hit, borderRadius: size.hit / 2, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.accent },
  words: { flex: 1, minWidth: 0, gap: space.xs / 2 },
  title: { color: theme.text, fontSize: font.body, fontWeight: '600' },
  detail: { color: theme.textSecondary, fontSize: font.meta, lineHeight: lineHeight.meta },
});
