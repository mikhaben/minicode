import { useEffect } from "react";
import Svg, { G, Path, Rect } from "react-native-svg";
import Animated, {
  cancelAnimation,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withSequence,
  withTiming,
  withDelay,
} from "react-native-reanimated";
import { DEFAULT_SHAPE, SHAPES, eyeRects, type AgentTone } from "@minicode/minibot";
import { colors } from "../theme/tokens";
import { useReducedMotion } from "./useReducedMotion";
export function FaceGlyph({ size, live = false, stateTone, shapeId = DEFAULT_SHAPE, color = colors.face, eyeColor = colors.faceEye, eyes = 1 }: { size: number; live?: boolean; stateTone?: AgentTone; shapeId?: (typeof SHAPES)[number]["id"]; color?: string; eyeColor?: string; eyes?: number }) {
  const shape = SHAPES.find((s) => s.id === shapeId)!;
  const reduced = useReducedMotion();
  const active = stateTone === undefined ? live : stateTone === 'run' || stateTone === 'background';
  const blink = useSharedValue(1);
  useEffect(() => {
    // core.css f-blink: unchanged through 92%, closed at 95%, open at 100% of 5.2 s.
    blink.value =
      active && !reduced
        ? withRepeat(
            withSequence(
              withDelay(4784, withTiming(0.12, { duration: 156 })),
              withTiming(1, { duration: 260 }),
            ),
            -1,
          )
        : 1;
    return () => cancelAnimation(blink);
  }, [blink, active, reduced]);
  const eyeStyle = useAnimatedStyle(() => ({
    transform: [{ scaleY: blink.value * eyes }],
  }));
  return (
    <Animated.View style={[{ width: size, height: size }]}>
      <Svg width={size} height={size} viewBox="0 0 100 100" accessible={false}>
        <Path testID="mini-shape" d={shape.d} fill={color} />
      </Svg>
      <Animated.View
        style={[{ position: "absolute", width: size, height: size }, eyeStyle]}
      >
        <Svg
          width={size}
          height={size}
          viewBox="0 0 100 100"
          accessible={false}
        >
          <G fill={eyeColor}>
            {eyeRects(shape).map((e, i) => (
              <Rect key={i} x={e.x} y={e.y} width={e.w} height={e.h} rx={e.r} />
            ))}
          </G>
        </Svg>
      </Animated.View>
    </Animated.View>
  );
}
