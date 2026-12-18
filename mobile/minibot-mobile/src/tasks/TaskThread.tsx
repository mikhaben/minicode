import * as Haptics from "expo-haptics";
import type { ThreadPosition } from "../composer/useThreadPosition";
import {
  FlatList,
  Keyboard,
  Pressable,
  Text,
  View,
  StyleSheet,
} from "react-native";
import { FIXTURE, type SideTaskState, type TaskItem } from "@minicode/minibot/demo";
import { useDispatch, useMinibot } from "@minicode/minibot/demoReact";
import { Item, type ThreadNavigation } from "../home/Thread";
import { Steps } from "../home/items/Steps";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
export function TaskThread({
  task,
  position,
  ...navigation
}: { task: SideTaskState; position: ThreadPosition<TaskItem> } & ThreadNavigation) {
  const dispatch = useDispatch();
  const online = useMinibot((s) => s.connection.kind === "online");
  const { list, nearBottom } = position;
  return (
    <FlatList
      testID="task-thread"
      ref={list}
      data={task.thread}
      keyExtractor={(item, index) =>
        "id" in item ? item.id : item.kind + index
      }
      keyboardDismissMode="on-drag"
      keyboardShouldPersistTaps="handled"
      onTouchEnd={() => Keyboard.dismiss()}
      contentContainerStyle={[styles.thread, { paddingBottom: position.dockHeight + 70 }]}
      onContentSizeChange={() => {
        if (nearBottom.current) list.current?.scrollToEnd({ animated: false });
      }}
      onScroll={position.scroll}
      onScrollBeginDrag={position.beginDrag}
      scrollEventThrottle={16}
      ListHeaderComponent={
        <View style={styles.brief}>
          <View style={styles.label}>
            <Icon name="sparkles" size={14} />
            <Text style={type.meta}>
              {task.withContext
                ? FIXTURE.copy.task.context
                : FIXTURE.copy.task.clean}
            </Text>
          </View>
          <Text style={type.body}>{task.brief}</Text>
        </View>
      }
      renderItem={({ item }) =>
        item.kind === "steps" ? (
          <Steps steps={item.steps} />
        ) : (
          <Item item={item} {...navigation} />
        )
      }
      ListFooterComponent={
        <>
          {task.question ? (
            <View style={styles.ask}>
              <View style={styles.tag}>
                <Icon name="circle-help" size={14} color={colors.askInk} />
                <Text style={styles.tagText}>Question</Text>
              </View>
              <Text style={styles.question}>{task.question.title}</Text>
              <View style={{ gap: 6 }}>
                {task.question.choices.map((choice, index) => (
                  <Pressable
                    key={choice}
                    accessibilityRole="button"
                    accessibilityLabel={"Answer " + (index + 1) + ": " + choice}
                    accessibilityState={{ disabled: !online }}
                    disabled={!online}
                    onPress={() => {
                      dispatch({ type: "answer", taskId: task.id, choice });
                      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                    }}
                    style={[styles.answer, !online && { opacity: 0.6 }]}
                  >
                    <Text style={styles.number}>{index + 1}</Text>
                    <Text style={styles.answerText}>{choice}</Text>
                  </Pressable>
                ))}
              </View>
            </View>
          ) : null}
          {task.status.kind === "done" ? (
            <Button
              label="Archive"
              variant="quiet"
              onPress={() =>
                dispatch({ type: "archive-task", taskId: task.id })
              }
            />
          ) : null}
        </>
      }
    />
  );
}
const styles = themed(() => StyleSheet.create({
  thread: { paddingTop: 6, paddingHorizontal: 14, gap: 14 },
  brief: {
    paddingVertical: 14,
    paddingHorizontal: 16,
    borderRadius: 22,
    backgroundColor: colors.sunk,
  },
  label: {
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
    marginBottom: 4,
  },
  ask: { padding: 18, borderRadius: 34, backgroundColor: colors.ask, gap: 12 },
  tag: {
    flexDirection: "row",
    alignItems: "center",
    alignSelf: "flex-start",
    gap: 6,
    height: 28,
    paddingHorizontal: 11,
    borderRadius: 999,
    backgroundColor: colors.ask2,
  },
  tagText: { ...type.label, fontSize: 12.5, color: colors.askInk },
  question: { ...type.title, color: colors.askInk },
  answer: {
    minHeight: 48,
    paddingHorizontal: 16,
    paddingVertical: 8,
    borderRadius: 18,
    backgroundColor: colors.ask2,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  number: {
    ...type.label,
    width: 24,
    height: 24,
    textAlign: "center",
    lineHeight: 24,
    borderRadius: 8,
    color: colors.askInk,
    backgroundColor: "rgba(0,0,0,.08)",
  },
  answerText: { ...type.body, color: colors.askInk, flex: 1 },
}));
