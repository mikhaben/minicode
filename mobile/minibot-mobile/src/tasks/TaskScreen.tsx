import { useEffect } from "react";
import { Text, View, StyleSheet } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import { useMinibot } from "@minicode/minibot/demoReact";
import type { Routes } from "../app/linking";
import { modals } from "../modals/modals";
import { ComposerDock } from "../composer/ComposerDock";
import { useThreadPosition } from "../composer/useThreadPosition";
import type { TaskItem } from "@minicode/minibot/demo";
import { TaskFace } from "../ui/TaskFace";
import { HomeButton } from "./HomeButton";
import { TasksButton } from "./TasksButton";
import { TaskThread } from "./TaskThread";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
export function TaskScreen({
  ...props
}: NativeStackScreenProps<Routes, "Task">) {
  return <TaskPage key={props.route.params.id} {...props} />;
}
function TaskPage({
  route,
  navigation,
}: NativeStackScreenProps<Routes, "Task">) {
  const task = useMinibot((s) =>
    s.tasks.find((t) => t.id === route.params.id && !t.archived && !t.deleted),
  );
  const position = useThreadPosition<TaskItem>(false);
  const inset = useSafeAreaInsets();
  useEffect(() => {
    if (!task) navigation.popTo("Home");
  }, [task, navigation]);
  async function tasks() {
    const result = await modals.open("side-tasks", {});
    if (result && "open" in result && result.open !== task?.id)
      navigation.navigate("Task", { id: result.open });
    else if (result && "create" in result) {
      const id = await modals.open("new-task", {});
      if (id) navigation.navigate("Task", { id });
    }
  }
  if (!task) return null;
  return (
    <View style={{ flex: 1 }}>
      <View style={[styles.header, { paddingTop: Math.max(54, inset.top) }]}>
        <HomeButton onPress={() => navigation.popTo("Home")} />
        <TaskFace size={30} tone={task.tone} />
        <View style={styles.title}>
          <Text style={styles.name} numberOfLines={1}>
            {task.title}
          </Text>
          <Text
            style={[
              styles.status,
              {
                color: task.status.kind === "need" ? colors.attn : colors.ink2,
              },
            ]}
            numberOfLines={1}
          >
            {task.status.text}
          </Text>
        </View>
        <TasksButton
          onPress={() => {
            void tasks();
          }}
        />
      </View>
      <TaskThread
        position={position}
        task={task}
        onTask={(id) => {
          if (id !== task.id) navigation.navigate("Task", { id });
        }}
        onCard={(card) => navigation.navigate("Cards", { card })}
        onRoutine={(id) => navigation.navigate("Routine", { id })}
        onPhoto={(images, index, messageId) => navigation.navigate("Photo", { images, index, messageId })}
      />
      <ComposerDock position={position} taskId={task.id} />
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  header: {
    paddingLeft: 10,
    paddingRight: 12,
    paddingBottom: 10,
    gap: 10,
    flexDirection: "row",
    alignItems: "center",
  },
  title: { flex: 1, minWidth: 0 },
  name: { ...type.title, fontSize: 17, lineHeight: 21.25 },
  status: { ...type.body, fontSize: 13 },
}));
