import { memo } from 'react';
import Animated, { useAnimatedProps, useAnimatedStyle } from 'react-native-reanimated';
import Svg, { Path } from 'react-native-svg';
import { projectMascot, type ProjectMascot } from '@minicode/core';
import { motion } from '../theme/type';
import { useMotion } from '../motion/MotionProvider';
import { useTheme } from '../theme/ThemeProvider';


const AnimatedPath = Animated.createAnimatedComponent(Path);

/**
 * An 8×8 mascot in one color. Animated, it swaps the rest and talk frames every 460 ms and hops a
 * point on the talk frame, from the shared clock (mockup `.masc.on`).
 */
export const MascotFrames = memo(function MascotFrames({ mascot, color, size, animated }: { mascot: ProjectMascot; color: string; size: number; animated: boolean }) {
  const { time, active } = useMotion(animated);
  const on = animated && active;
  const rest = useAnimatedProps(() => ({ opacity: on && Math.floor(time.value / motion.mascotFrame) % 2 === 1 ? 0 : 1 }), [on]);
  const talk = useAnimatedProps(() => ({ opacity: on && Math.floor(time.value / motion.mascotFrame) % 2 === 1 ? 1 : 0 }), [on]);
  const hop = useAnimatedStyle(() => ({ transform: [{ translateY: on && Math.floor(time.value / motion.mascotFrame) % 2 === 1 ? -1 : 0 }] }), [on]);
  return <Animated.View style={[{ width: size, height: size }, hop]} accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
    <Svg width={size} height={size} viewBox="0 0 8 8">
      <AnimatedPath testID="mascot-rest" d={mascot.restPath} fill={color} animatedProps={rest} />
      <AnimatedPath testID="mascot-talk" d={mascot.talkPath} fill={color} animatedProps={talk} />
    </Svg>
  </Animated.View>;
});

/**
 * An agent's mascot, the `mascot` id in neutral ink (or `color`), as the session that started it
 * runs it (mockup `agentMasc`). A project's mark is `ProjectMark`.
 */
export const Mascot = memo(function Mascot({ mascot, size, animated = false, color }: { mascot?: string | null; size: number; animated?: boolean; color?: string }) {
  const theme = useTheme();
  return <MascotFrames mascot={projectMascot('', mascot)} color={color ?? theme.textSecondary} size={size} animated={animated} />;
});
