import type { ReactNode } from "react";
import { View, Text, StyleSheet } from "react-native";
import { Icon, type IconName } from "../ui/Icon";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";
export function StageTile({
  title,
  icon,
  time,
  value,
  sub,
  first = false,
  tint,
  children,
}: {
  title: string;
  icon: IconName;
  time?: string;
  value: ReactNode;
  sub?: string;
  first?: boolean;
  tint?: "hot" | "best";
  children?: ReactNode;
}) {
  const ink = tint ? colors.attnInk : colors.ink;
  return (
    <View
      style={[
        styles.tile,
        first && styles.first,
        tint && {
          backgroundColor: tint === "hot" ? colors.attn : colors.accent,
          borderColor: "transparent",
        },
      ]}
    >
      <View style={styles.top}>
        <View
          style={[styles.icon, tint && { backgroundColor: "rgba(0,0,0,.12)" }]}
        >
          <Icon name={icon} size={22} color={ink} />
        </View>
        {time ? (
          <Text
            style={[
              styles.time,
              tint && {
                color: ink,
                opacity: 0.75,
                borderColor: "rgba(0,0,0,.25)",
              },
            ]}
          >
            {time}
          </Text>
        ) : null}
      </View>
      <Text style={[styles.title, { color: ink }]}>{title}</Text>
      <Text style={[styles.big, first && styles.bigFirst, { color: ink }]}>
        {value}
      </Text>
      {children}
      {sub ? (
        <Text style={[styles.sub, tint && { color: ink, opacity: 0.75 }]}>
          {sub}
        </Text>
      ) : null}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  tile: {
    width: "48%",
    flexGrow: 1,
    padding: 16,
    borderRadius: 30,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.line,
    gap: 6,
  },
  first: { width: "100%", minHeight: 230 },
  top: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    marginBottom: "auto",
  },
  icon: {
    width: 42,
    height: 42,
    borderRadius: 999,
    backgroundColor: colors.sunk,
    alignItems: "center",
    justifyContent: "center",
  },
  time: {
    ...type.label,
    fontSize: 12.5,
    color: colors.ink2,
    paddingVertical: 6,
    paddingHorizontal: 12,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: colors.line2,
  },
  title: { ...type.label, fontSize: 15, marginTop: 18 },
  big: { ...type.body, fontSize: 40, lineHeight: 40, letterSpacing: -1.8 },
  bigFirst: { fontSize: 64, lineHeight: 64, letterSpacing: -2.88 },
  sub: { ...type.body, fontSize: 13, lineHeight: 18.85, color: colors.ink2 },
}));
