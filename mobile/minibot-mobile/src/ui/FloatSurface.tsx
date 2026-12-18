import type { ReactNode } from "react";
import { StyleSheet, View, type StyleProp, type ViewStyle } from "react-native";
import { colors, shadows, themed } from "../theme/tokens";

export function FloatSurface({ children, style, radius = 999 }: {
  children?: ReactNode; style?: StyleProp<ViewStyle>; radius?: number;
}) {
  return <View style={[shadows.float, styles.surface, { borderRadius: radius }, style]}>{children}</View>;
}
const styles = themed(() => StyleSheet.create({
  surface: { backgroundColor: colors.raised, outlineWidth: 1, outlineColor: colors.line },
}));
