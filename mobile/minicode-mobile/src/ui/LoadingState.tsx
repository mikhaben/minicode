import { useState } from 'react';
import Animated, { useAnimatedStyle } from 'react-native-reanimated';
import { useMotion } from '../motion/MotionProvider';
import { motion } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';
import { EMPTY_ICON, EmptyState } from './EmptyState';
import { Icon, type IconName } from './Icon';


/**
 * Loading-state copy (owner, 2026-10-14: "an animated loading icon centered on the screen with a
 * short playful loading message"): a glyph and its line, one picked per mount, in the error
 * lines' tone (`errorLines`).
 */
export const LOADING_LOOKS: readonly { icon: IconName; line: string }[] = [
  { icon: 'rocket', line: 'Warming up the engines' },
  { icon: 'satellite', line: 'Tuning in to the machine' },
  { icon: 'coffee', line: 'Brewing a fresh batch' },
  { icon: 'compass', line: 'Finding the way there' },
  { icon: 'footprints', line: 'Following the trail' },
  { icon: 'sparkles', line: 'Polishing the pixels' },
];

/**
 * A page or sheet whose whole body is loading, laid out as an empty state (D111): a glyph that
 * bobs on the shared clock, still under Reduce Motion, and a playful line. VoiceOver reads `label`,
 * which says what loads. A row or button that loads keeps its own spinner.
 */
export function LoadingState({ label, inline = false }: { label: string; inline?: boolean }) {
  const [look] = useState(() => LOADING_LOOKS[Math.floor(Math.random() * LOADING_LOOKS.length)]!);
  return <EmptyState testID="loading" accessibilityLabel={label} art={<Bob icon={look.icon} />} title={look.line} inline={inline} />;
}

/** The glyph rising 3 pt and tilting 6° on one sine, so it rests level at time zero. */
function Bob({ icon }: { icon: IconName }) {
  const theme = useTheme();
  const { time } = useMotion();
  const bob = useAnimatedStyle(() => {
    const wave = Math.sin(2 * Math.PI * time.value / motion.loadingBob);
    return { transform: [{ translateY: -3 * wave }, { rotate: `${6 * wave}deg` }] };
  });
  return <Animated.View testID="loading-glyph" style={bob}><Icon name={icon} size={EMPTY_ICON} color={theme.textTertiary} /></Animated.View>;
}
