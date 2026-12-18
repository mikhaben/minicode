import { useState } from "react";
import { View, Text, Pressable, StyleSheet } from "react-native";
import type { ThreadItem } from "@minicode/minibot/demo";
import { type } from "../../theme/type";
import { colors, themed } from "../../theme/tokens";
import { Icon } from "../../ui/Icon";
export function TraceItem({
  item,
}: {
  item: Extract<ThreadItem, { kind: "trace" }>;
}) {
  const [expanded, setExpanded] = useState(false);
  return (
    <View style={styles.trace}>
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded }}
        onPress={() => setExpanded(!expanded)}
        style={styles.summary}
      >
        <Icon name="search" size={15} />
        <Text style={[type.meta, { color: colors.ink2, flexShrink: 1 }]}>
          {item.summary}
        </Text>
        <Icon
          name="chevron-down"
          size={15}
          style={{ transform: [{ rotate: expanded ? "180deg" : "0deg" }] }}
        />
      </Pressable>
      {expanded ? (
        <View style={styles.lines}>
          {item.lines.map((line) => (
            <View key={line.text} style={styles.line}>
              <Icon name={line.icon} size={14} />
              <Text style={[type.mono, { flex: 1 }]}>{line.text}</Text>
            </View>
          ))}
        </View>
      ) : null}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  trace: { gap: 8 },
  summary: {
    alignSelf: "flex-start",
    paddingVertical: 6,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    borderRadius: 999,
    backgroundColor: colors.sunk,
  },
  lines: {
    gap: 5,
    borderLeftWidth: 2,
    borderColor: colors.line2,
    paddingLeft: 12,
  },
  line: { flexDirection: "row", alignItems: "center", gap: 8 },
}));
