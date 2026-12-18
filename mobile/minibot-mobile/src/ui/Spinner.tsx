import { useEffect } from "react";
import Animated, {
  cancelAnimation,
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withTiming,
} from "react-native-reanimated";
import { Icon } from "./Icon";
import { colors } from "../theme/tokens";
import { useReducedMotion } from "./useReducedMotion";
export function Spinner({ size = 16, color = colors.accent }: { size?: number; color?: string }) {
  const reduced = useReducedMotion();
  const angle = useSharedValue(0);
  useEffect(() => {
    angle.value = reduced
      ? 0
      : withRepeat(
          withTiming(360, { duration: 1100, easing: Easing.linear }),
          -1,
        );
    return () => cancelAnimation(angle);
  }, [angle, reduced]);
  const animated = useAnimatedStyle(() => ({
    transform: [{ rotate: angle.value + "deg" }],
  }));
  return (
    <Animated.View testID="spinner" style={[{ width: size, height: size, alignItems: "center", justifyContent: "center" }, animated]}>
      <Icon name="loader-circle" size={size} color={color} />
    </Animated.View>
  );
}
