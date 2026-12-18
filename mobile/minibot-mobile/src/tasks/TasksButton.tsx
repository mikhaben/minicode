import { Pressable, Text, View, StyleSheet } from "react-native";
import { useMinibot } from "@minicode/minibot/demoReact";
import { FloatSurface } from "../ui/FloatSurface";
import { Icon } from "../ui/Icon";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";

export function TasksButton({ onPress }: { onPress(): void }) {
  const state = useMinibot((s) => s);
  const tasks = state.tasks.filter((t) => !t.archived && !t.deleted);
  const attention =
    state.connection.kind !== "online" ||
    state.release === "pending" ||
    state.release === "running" ||
    tasks.some((t) => t.status.kind === "need");
  return (
    <FloatSurface>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={"Side chats, " + tasks.length}
        onPress={onPress}
        style={styles.button}
      >
        <Icon name="git-branch" size={15} />
        <Text style={type.label}>{tasks.length}</Text>
        {attention ? (
          <View testID="tasks-attention" style={styles.dot} />
        ) : null}
      </Pressable>
    </FloatSurface>
  );
}
const styles = themed(() => StyleSheet.create({
  button: {
    height: 46,
    paddingHorizontal: 16,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  dot: {
    position: "absolute",
    right: 4,
    top: 4,
    width: 8,
    height: 8,
    borderRadius: 4,
    backgroundColor: colors.attn,
  },
}));
