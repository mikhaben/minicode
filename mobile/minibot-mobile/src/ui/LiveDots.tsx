import { useEffect } from "react";
import { View, StyleSheet } from "react-native";
import Animated, {
  cancelAnimation,
  useAnimatedStyle,
  useSharedValue,
  withDelay,
  withRepeat,
  withSequence,
  withTiming,
} from "react-native-reanimated";
import { colors, themed } from "../theme/tokens";
import { useReducedMotion } from "./useReducedMotion";
function Dot({ index, color }: { index: number; color: string }) {
  const value = useSharedValue(0);
  const reduced = useReducedMotion();
  useEffect(() => {
    value.value = reduced
      ? 0
      : withDelay(
          index * 150,
          withRepeat(
            withSequence(
              withTiming(1, { duration: 480 }),
              withTiming(0, { duration: 480 }),
              withDelay(240, withTiming(0, { duration: 0 })),
            ),
            -1,
          ),
        );
    return () => cancelAnimation(value);
  }, [index, reduced, value]);
  const animated = useAnimatedStyle(() => ({
    opacity: 0.25 + value.value * 0.75,
    transform: [{ translateY: -2 * value.value }],
  }));
  return <Animated.View style={[styles.dot, { backgroundColor: color }, animated]} />;
}
export function LiveDots({ color = colors.accent }: { color?: string }) {
  return (
    <View style={styles.row}>
      <Dot index={0} color={color} />
      <Dot index={1} color={color} />
      <Dot index={2} color={color} />
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  row: { flexDirection: "row", gap: 2.5 },
  dot: { width: 4, height: 4, backgroundColor: colors.accent, borderRadius: 2 },
}));
