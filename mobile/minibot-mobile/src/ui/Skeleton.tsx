import { useEffect, type ReactNode } from "react";
import { StyleSheet, View, type DimensionValue } from "react-native";
import Animated, { cancelAnimation, Easing, useAnimatedStyle, useSharedValue, withRepeat, withTiming } from "react-native-reanimated";
import { colors, themed } from "../theme/tokens";
import { useReducedMotion } from "./useReducedMotion";

/** Placeholder shapes that breathe together while their content loads; still under reduced motion. */
export function Pulse({ label, children }: { label: string; children: ReactNode }) {
  const reduced = useReducedMotion(), value = useSharedValue(1);
  useEffect(() => {
    value.value = reduced ? 1 : withRepeat(withTiming(0.45, { duration: 900, easing: Easing.inOut(Easing.quad) }), -1, true);
    return () => cancelAnimation(value);
  }, [reduced, value]);
  const style = useAnimatedStyle(() => ({ opacity: value.value }));
  return <Animated.View accessible accessibilityRole="progressbar" accessibilityLabel={label} style={[styles.pulse, style]}>{children}</Animated.View>;
}
export function Bone({ width = "100%", height = 14, radius = 7, align }: { width?: DimensionValue; height?: number; radius?: number; align?: "flex-start" | "flex-end" }) {
  return <View style={{ width, height, borderRadius: radius, backgroundColor: colors.sunk, alignSelf: align }} />;
}
/** A settings-group's shape: rows with a tile and two text lines. */
export function RowsSkeleton({ label, rows = 3 }: { label: string; rows?: number }) {
  return <Pulse label={label}><View style={styles.group}>{Array.from({ length: rows }, (_, index) => <View key={index} style={styles.row}><Bone width={36} height={36} radius={11} /><View style={styles.lines}><Bone width="58%" /><Bone width="36%" height={11} /></View></View>)}</View></Pulse>;
}
const styles = themed(() => StyleSheet.create({
  pulse: { gap: 12 },
  group: { borderRadius: 26, backgroundColor: colors.surface, paddingVertical: 6 },
  row: { flexDirection: "row", alignItems: "center", gap: 14, paddingHorizontal: 16, paddingVertical: 12 },
  lines: { flex: 1, gap: 8 },
}));
