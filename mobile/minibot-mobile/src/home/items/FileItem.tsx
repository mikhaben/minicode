import { Pressable, Text, View, StyleSheet } from "react-native";
import type { ThreadItem } from "@minicode/minibot/demo";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Icon } from "../../ui/Icon";
import { type } from "../../theme/type";
import { colors, themed } from "../../theme/tokens";
export function FileItem({
  item,
}: {
  item: Extract<ThreadItem, { kind: "file" }>;
}) {
  const undone = useMinibot((s) => s.fileUndone);
  const dispatch = useDispatch();
  return (
    <View style={[styles.row, { opacity: undone ? 0.55 : 1 }]}>
      <Icon name="file-text" size={15} />
      <Text
        style={[
          type.mono,
          { textDecorationLine: undone ? "line-through" : "none" },
        ]}
      >
        {item.name}
      </Text>
      <Text style={[type.meta, { color: colors.ok }]}>+{item.added}</Text>
      <Text style={[type.meta, { color: colors.attn }]}>−{item.removed}</Text>
      <Pressable
        accessibilityRole="button"
        onPress={() => dispatch({ type: "toggle-file-undo" })}
        style={styles.undo}
      >
        <Text style={type.meta}>{undone ? "Restore" : "Undo"}</Text>
      </Pressable>
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  row: {
    alignSelf: "flex-start",
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    padding: 8,
    paddingLeft: 12,
    backgroundColor: colors.surface,
    borderRadius: 16,
    borderWidth: 1,
    borderColor: colors.line,
  },
  undo: {
    backgroundColor: colors.sunk,
    borderRadius: 999,
    paddingVertical: 5,
    paddingHorizontal: 11,
  },
}));
