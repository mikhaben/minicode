import { Pressable, Text, View, StyleSheet } from "react-native";
import type { ModalContentProps } from "@minicode/modals";
import { useMinibot } from "@minicode/minibot/demoReact";
import { TaskRow } from "./TaskRow";
import { Icon } from "../ui/Icon";
import { Sheet } from "../modals/Sheet";
import type { MobileModalDefs } from "../modals/modals";
import { colors, themed } from "../theme/tokens";
import { type } from "../theme/type";
export function SideTasksSheet({
  resolve,
}: ModalContentProps<MobileModalDefs["side-tasks"]>) {
  const tasks = useMinibot((s) => s.tasks).filter(
    (t) => !t.archived && !t.deleted,
  );
  return (
    <Sheet title="Side chats">
      <View style={styles.body}>
        {tasks.map((t) => (
          <TaskRow key={t.id} title={t.title} detail={t.status.text} when={t.when} tone={t.tone}
            status={t.status.kind === "run" ? "running" : t.status.kind === "need" ? "need" : "done"}
            onPress={() => resolve({ open: t.id })} />
        ))}
        {!tasks.length ? (
          <Text style={type.body}>No side chats yet.</Text>
        ) : null}
        <Pressable
          accessibilityRole="button"
          onPress={() => resolve({ create: true })}
          style={styles.new}
        >
          <View style={styles.plus}>
            <Icon name="plus" />
          </View>
          <Text style={type.label}>New side chat</Text>
        </Pressable>
      </View>
    </Sheet>
  );
}
const styles = themed(() => StyleSheet.create({
  body: { marginHorizontal: -8, gap: 2 },
  new: {
    minHeight: 56,
    paddingVertical: 8,
    paddingHorizontal: 12,
    borderRadius: 20,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  plus: {
    width: 38,
    height: 38,
    borderRadius: 13,
    backgroundColor: colors.sunk,
    alignItems: "center",
    justifyContent: "center",
  },
}));
