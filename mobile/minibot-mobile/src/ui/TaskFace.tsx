import Svg, { Rect } from "react-native-svg";
import { TASK_FACE, type AgentTone } from "@minicode/minibot";
import { useEffect } from 'react';
import Animated, { cancelAnimation, useAnimatedStyle, useSharedValue, withDelay, withRepeat, withSequence, withTiming } from 'react-native-reanimated';
import { useReducedMotion } from './useReducedMotion';
import { colors } from "../theme/tokens";
export function TaskFace({ size, tone, stateTone }: { size: number; tone: "t1" | "t2" | "t3" | "t4"; stateTone?: AgentTone }) {
  const reduced = useReducedMotion(), blink = useSharedValue(1);
  const active = stateTone === 'run' || stateTone === 'background';
  useEffect(() => {
    // FaceGlyph's core.css f-blink timing.
    blink.value = active && !reduced ? withRepeat(withSequence(withDelay(4784, withTiming(0.12, { duration: 156 })), withTiming(1, { duration: 260 })), -1) : 1;
    return () => cancelAnimation(blink);
  }, [active, reduced, blink]);
  const eyes = useAnimatedStyle(() => ({ transform: [{ scaleY: blink.value }] }));
  const fill = {
    t1: colors.tone1,
    t2: colors.tone2,
    t3: colors.tone3,
    t4: colors.tone4,
  }[tone];
  const b = TASK_FACE.body;
  return (
    <Animated.View style={{ width: size, height: size }}>
    <Svg width={size} height={size} viewBox="0 0 40 40" accessible={false}>
      <Rect testID="task-face-body" x={b.x} y={b.y} width={b.w} height={b.h} rx={b.r} fill={fill} />
    </Svg>
    <Animated.View style={[{ position: 'absolute', width: size, height: size }, eyes]}>
    <Svg width={size} height={size} viewBox="0 0 40 40" accessible={false}>
      {TASK_FACE.eyes.map((e, i) => (
        <Rect
          key={i}
          x={e.x}
          y={e.y}
          width={e.w}
          height={e.h}
          rx={e.r}
          fill={colors.faceEye}
        />
      ))}
    </Svg>
    </Animated.View>
    </Animated.View>
  );
}
