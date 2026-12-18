import { useEffect, type ReactNode } from "react";
import { Platform, StyleSheet, Text, View } from "react-native";
import Animated, { useAnimatedStyle, useSharedValue, withTiming } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { Button } from "../ui/Button";
import { useReducedMotion } from "../ui/useReducedMotion";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";

const BAND_FADE = 22;
const CONTENT_GAP = BAND_FADE + 6;
export function usePageInsets() {
  const inset = useSafeAreaInsets();
  const band = Math.max(50, inset.top) + 48;
  return { band, top: band + CONTENT_GAP, bottom: inset.bottom + 40 };
}
export function PageHeader({ title, face, lead, scrolled = false, trailing, onBack }: { title: string; face?: ReactNode; lead?: ReactNode; scrolled?: boolean; trailing?: ReactNode; onBack?: () => void }) {
  const { band } = usePageInsets(), inset = useSafeAreaInsets(), reduced = useReducedMotion();
  const shown = !face || scrolled;
  const visible = useSharedValue(shown ? 1 : 0);
  useEffect(() => { visible.value = reduced ? (shown ? 1 : 0) : withTiming(shown ? 1 : 0, { duration: 200 }); }, [shown, reduced, visible]);
  const titleMotion = useAnimatedStyle(() => ({ opacity: visible.value, transform: [{ translateY: (1 - visible.value) * 6 }] }));
  return <>
    <View testID="page-header-fade" pointerEvents="none" style={[styles.fade, { top: band }]} />
    <View testID="page-header-band" pointerEvents="box-none" style={[styles.band, { height: band }]}>
      <View pointerEvents="box-none" style={[styles.row, { paddingTop: Math.max(50, inset.top) }]}>
        {Platform.OS === "android" && onBack ? <Button label="Back" variant="ghost" small onPress={onBack} /> : null}
        {lead}
        <Animated.View accessible accessibilityRole="header" accessibilityLabel={title} style={[styles.title, titleMotion]}>{face}<Text numberOfLines={1} style={styles.text}>{title}</Text></Animated.View>
        {trailing}
      </View>
    </View>
  </>;
}
const styles = themed(() => StyleSheet.create({
  band: { position: "absolute", top: 0, left: 0, right: 0, zIndex: 5, backgroundColor: colors.bg },
  fade: { position: "absolute", left: 0, right: 0, zIndex: 5, height: BAND_FADE, experimental_backgroundImage: `linear-gradient(${colors.bg}, transparent)` },
  row: { flex: 1, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 20 },
  title: { flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 9 },
  text: { ...type.label, flexShrink: 1, fontSize: 19, lineHeight: 22.8, letterSpacing: -0.19, color: colors.ink },
}));
