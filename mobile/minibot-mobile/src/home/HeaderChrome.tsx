import type { ReactNode } from "react";
import { Pressable, Text, View, StyleSheet } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { Icon } from "../ui/Icon";
import { FloatSurface } from "../ui/FloatSurface";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
/** `status` shows under the name: what the bot's session is doing (polish mock item 1, the who pill). */
export function HeaderChrome({ name, status, face, machine, taskCount, attention, connection, onSettings, onTasks }: {
  name: string; status?: ReactNode; face: ReactNode; machine?: ReactNode; taskCount: number; attention: boolean; connection?: ReactNode;
  onSettings(): void; onTasks(): void;
}) {
  const inset = useSafeAreaInsets();
  return (
    <View
      testID="home-chat-header"
      pointerEvents="box-none"
      style={[styles.header, { paddingTop: Math.max(54, inset.top) }]}
    >
      <FloatSurface style={styles.whoSurface}>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Settings"
          onPress={onSettings}
          style={styles.who}
        >
          {face}
          <View style={styles.text}>
            <Text numberOfLines={1} style={styles.name}>{name}</Text>
            {status}
          </View>
        </Pressable>
      </FloatSurface>
      <View style={{ flex: 1 }} />
      {machine}
      <FloatSurface>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={"Side chats, " + taskCount}
          onPress={onTasks}
          style={styles.tasks}
        >
          <Icon name="git-branch" size={15} />
          <Text style={type.label}>{taskCount}</Text>
          {attention ? (
            <View testID="tasks-attention" style={styles.dot} />
          ) : null}
        </Pressable>
      </FloatSurface>
      {connection}
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  header: {
    position: "absolute",
    top: 0,
    left: 0,
    right: 0,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  // Round-5 r5.css .ph .hd-pill: 50pt tall with a 7pt leading inset.
  who: {
    minHeight: 50,
    paddingVertical: 5,
    paddingLeft: 7,
    paddingRight: 16,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  text: { flexShrink: 1, gap: 1 },
  whoSurface: { flexShrink: 1, minWidth: 0 },
  name: { ...type.label, fontSize: 15.5, lineHeight: 19.4, letterSpacing: -0.155 },
  tasks: {
    height: 50,
    paddingHorizontal: 16,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  dot: {
    position: "absolute",
    right: 8,
    top: 8,
    width: 8,
    height: 8,
    backgroundColor: colors.attn,
    borderRadius: 4,
  },
}));
