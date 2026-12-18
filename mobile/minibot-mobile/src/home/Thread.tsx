import {
  FlatList,
  Keyboard,
  Pressable,
  Text,
  View,
  StyleSheet,
} from "react-native";
import { useMinibot } from "@minicode/minibot/demoReact";
import type { Attachment, CardId, ThreadItem } from "@minicode/minibot/demo";
import type { ThreadPosition } from "../composer/useThreadPosition";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { type } from "../theme/type";
import { colors, themed } from "../theme/tokens";
import { PreviewTag } from "../ui/PreviewTag";
import { TaskFace } from "../ui/TaskFace";
import { Icon } from "../ui/Icon";
import { Bubble } from "./items/Bubble";
import { InlineText } from "./items/InlineText";
import { CardItem } from "./items/CardItem";
import { TraceItem } from "./items/TraceItem";
import { FileItem } from "./items/FileItem";
import { ReleaseBlock } from "./ReleaseBlock";
import { Hello } from "./Hello";
export type ThreadNavigation = {
  onTask(id: string): void;
  onCard(card: CardId): void;
  onRoutine(id: string): void;
  onPhoto?(images: Attachment[], index: number, messageId: string): void;
};
export function Item({
  item,
  onTask,
  onCard,
  onRoutine,
  onPhoto,
}: { item: ThreadItem } & ThreadNavigation) {
  const tasks = useMinibot((s) => s.tasks);
  switch (item.kind) {
    case "note":
      return <Text style={styles.note}>{item.text}</Text>;
    case "day":
      return <Text style={styles.day}>{item.text}</Text>;
    case "user":
      return <Bubble user attachments={item.attachments} onPhoto={(images, index) => onPhoto?.(images, index, item.id)}>{item.text}</Bubble>;
    case "bot":
      return (
        <Bubble text={item.text.map(part => "text" in part ? part.text : "bold" in part ? part.bold : part.code).join("")}>
          <InlineText value={item.text} />
        </Bubble>
      );
    case "card":
      return (
        <CardItem
          card={item.card}
          onOpen={onCard}
          onRoutine={item.routine ? () => onRoutine(item.routine!) : undefined}
        />
      );
    case "trace":
      return <TraceItem item={item} />;
    case "file":
      return <FileItem item={item} />;
    case "release":
      return <ReleaseBlock />;
    case "task-card": {
      const task = tasks.find(
        (t) => t.id === item.taskId && !t.archived && !t.deleted,
      );
      return task ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => onTask(task.id)}
          style={styles.task}
        >
          <TaskFace size={36} tone={task.tone} />
          <View style={{ flex: 1 }}>
            <Text style={type.label} numberOfLines={1}>
              {task.title}
            </Text>
            <Text
              style={[
                type.meta,
                {
                  color:
                    task.status.kind === "run"
                      ? colors.accent
                      : task.status.kind === "need"
                        ? colors.attn
                        : colors.ink3,
                },
              ]}
              numberOfLines={1}
            >
              {task.status.text}
            </Text>
          </View>
          <Icon name="chevron-right" />
        </Pressable>
      ) : null;
    }
  }
}
export function Thread({
  onFill,
  position,
  ...navigation
}: { onFill(text: string): void; position: ThreadPosition<ThreadItem> } & ThreadNavigation) {
  const preview = useMinibot(state => state.preview);
  const items = useMinibot((s) => s.thread);
  const online = useMinibot((s) => s.connection.kind === "online");
  const inset = useSafeAreaInsets();
  const { list, nearBottom } = position;
  return (
    <FlatList
      testID="main-thread"
      ref={list}
      inverted={items.length > 0}
      data={[...items].reverse()}
      keyExtractor={(item) =>
        "id" in item ? item.id : item.kind + "-" + items.indexOf(item)
      }
      renderItem={({ item }) => <Item item={item} {...navigation} />}
      contentContainerStyle={[
        styles.thread,
        {
          paddingTop: items.length
            ? inset.bottom + position.dockHeight + 40
            : Math.max(54, inset.top) + 62,
          paddingBottom: items.length
            ? Math.max(54, inset.top) + 62
            : inset.bottom + 100,
          opacity: online ? 1 : 0.6,
        },
      ]}
      ListHeaderComponent={items.length ? <PreviewTag message={preview.message} /> : null}
      ListEmptyComponent={<><PreviewTag message={preview.message} />{preview.scenario !== "loading" && preview.scenario !== "error" && <Hello onFill={onFill} />}</>}
      maintainVisibleContentPosition={{
        minIndexForVisible: 0,
        autoscrollToTopThreshold: 120,
      }}
      onTouchEnd={() => Keyboard.dismiss()}
      keyboardDismissMode="on-drag"
      keyboardShouldPersistTaps="handled"
      onContentSizeChange={() => {
        if (nearBottom.current)
          list.current?.scrollToOffset({ offset: 0, animated: false });
      }}
      onScroll={position.scroll}
      onScrollBeginDrag={position.beginDrag}
      scrollEventThrottle={16}
    />
  );
}
const styles = themed(() => StyleSheet.create({
  thread: { paddingHorizontal: 14, gap: 12 },
  note: {
    ...type.meta,
    alignSelf: "center",
    borderRadius: 999,
    backgroundColor: colors.sunk,
    paddingVertical: 6,
    paddingHorizontal: 12,
  },
  day: { ...type.meta, alignSelf: "center", marginTop: 10, marginBottom: 2 },
  task: {
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.line,
    borderRadius: 22,
    padding: 14,
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
}));
