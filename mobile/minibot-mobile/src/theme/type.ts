import { StyleSheet } from "react-native";
import { colors, themed } from "./tokens";
export const type = themed(() => StyleSheet.create({
  body: {
    fontFamily: "Inter-Regular",
    fontSize: 15,
    lineHeight: 22.5,
    color: colors.ink,
  },
  label: { fontFamily: "Inter-SemiBold", fontSize: 14.5, color: colors.ink },
  meta: { fontFamily: "Inter-Medium", fontSize: 12.5, color: colors.ink3 },
  title: {
    fontFamily: "Inter-Medium",
    fontSize: 21,
    lineHeight: 25.2,
    letterSpacing: -0.735,
    color: colors.ink,
  },
  mono: {
    fontFamily: "IBMPlexMono-Regular",
    fontSize: 12.5,
    color: colors.ink2,
  },
}));
