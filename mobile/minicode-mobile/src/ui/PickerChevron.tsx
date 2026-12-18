import { useContext, useEffect } from 'react';
import Animated, { Easing, useAnimatedStyle, useSharedValue, withTiming } from 'react-native-reanimated';
import { useMotionPlays } from '../motion/MotionProvider';
import { SheetVisibilityContext, type SheetKind } from '../sheets/sheetContext';
import { motion } from '../theme/type';
import { Icon } from './Icon';


const ease = Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]);

/** Follows a picker's modal lifetime, including its closing animation; it turns only while it changes. */
export function PickerChevron({ kind, size, color }: { kind: SheetKind; size: number; color: string }) {
  const expanded = useContext(SheetVisibilityContext).has(kind);
  const plays = useMotionPlays();
  const angle = useSharedValue(expanded ? 180 : 0);
  useEffect(() => {
    const target = expanded ? 180 : 0;
    angle.set(plays ? withTiming(target, { duration: motion.fade, easing: ease }) : target);
  }, [expanded, plays, angle]);
  const rotation = useAnimatedStyle(() => ({ transform: [{ rotate: `${angle.get()}deg` }] }));
  return <Animated.View testID={`picker-chevron-${kind}`} accessibilityState={{ expanded }} accessibilityElementsHidden
    importantForAccessibility="no-hide-descendants" pointerEvents="none" style={rotation}>
    <Icon name="down" size={size} color={color} />
  </Animated.View>;
}
