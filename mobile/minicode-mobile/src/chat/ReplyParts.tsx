import { memo, useMemo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { taskListItems, taskListProgressLabel, type TaskListItem } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { KnownBlock } from '@minicode/protocol';
import { Visual, type VisualLook } from '@minicode/ui-native';
import { font, fontFamily, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { GeneratedImage } from './GeneratedImage';
import { useChat } from './chatContext';


type Known<R extends KnownBlock['role']> = Extract<KnownBlock, { role: R }>;
const STATE_LABEL: Record<TaskListItem['status'], string> = { completed: 'Completed', in_progress: 'In progress', pending: 'Pending', cancelled: 'Cancelled' };

/**
 * An agent's task list (desktop TaskListPreview.tsx): "Tasks" with its progress ("2 of 3",
 * "Complete"), the explanation, then each item with its state; done and cancelled items are struck
 * through. Items the wire could not decode are left out, as the desktop's mapper does.
 */
export const TasksPart = memo(function TasksPart({ block }: { block: Known<'tasks'> }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const items = taskListItems(block);
  return <View accessibilityLabel="Task progress" style={styles.card}>
    <View style={styles.header}>
      <Icon name="checkList" size={16} color={theme.textTertiary} />
      <Text style={styles.title}>Tasks</Text>
      <Text style={styles.meta}>{taskListProgressLabel(items)}</Text>
    </View>
    {block.explanation ? <Text style={styles.explanation}>{block.explanation}</Text> : null}
    {items.map((item, index) => <TaskRow key={index} item={item} />)}
  </View>;
});

const TaskRow = memo(function TaskRow({ item }: { item: TaskListItem }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const done = item.status === 'completed', dropped = item.status === 'cancelled';
  return <View accessible accessibilityLabel={`${STATE_LABEL[item.status]}: ${item.text}`} style={styles.item}>
    <View style={[styles.box, done && styles.boxDone, item.status === 'in_progress' && styles.boxActive]}>
      {done ? <Icon name="tick" size={11} color={theme.done} strokeWidth={2.5} /> : dropped ? <View style={styles.dash} /> : null}
    </View>
    <Text style={[styles.itemText, item.status === 'in_progress' && styles.itemActive, (done || dropped) && styles.itemDone]}>{item.text}</Text>
  </View>;
});

/** An image the agent generated (desktop `GeneratedImage`), from the blob file cache (D49). */
export const ImagePart = memo(function ImagePart({ block }: { block: Known<'image'> }) {
  const chat = useChat();
  return <GeneratedImage machineKey={chat.machineKey} image={block.image} />;
});

export function visualLook(theme: ThemeTokens): VisualLook {
  return {
    ground: theme.bg, frame: theme.fillSubtle, frameRing: theme.strokeControl,
    text: theme.text, textSecondary: theme.textSecondary, muted: theme.textTertiary, accent: theme.accent,
    good: theme.done, bad: theme.failed, warn: theme.needs, radius: radius.lg,
    fonts: { regular: {}, medium: { fontWeight: '500' }, semibold: { fontWeight: '600' }, mono: { fontFamily: fontFamily.mono } },
  };
}

export const VisualPart = memo(function VisualPart({ block }: { block: Known<'visual'> }) {
  const theme = useTheme();
  const look = useMemo(() => visualLook(theme), [theme]);
  return <Visual block={block} look={look} />;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, borderWidth: 1, borderColor: theme.strokeControl, paddingVertical: 10, paddingHorizontal: 12, gap: 6 },
  header: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 24 },
  title: { flex: 1, color: theme.text, fontSize: font.bodySmall, fontWeight: '600' },
  meta: { color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  explanation: { color: theme.textTertiary, fontSize: font.meta, lineHeight: 18 },
  item: { flexDirection: 'row', alignItems: 'flex-start', gap: 10, paddingVertical: 3 },
  box: { width: 16, height: 16, marginTop: 1, borderRadius: radius.pill, borderWidth: 1.5, borderColor: theme.textTertiary, alignItems: 'center', justifyContent: 'center' },
  boxDone: { borderColor: theme.done },
  boxActive: { borderColor: theme.working },
  dash: { width: 7, height: 1.5, backgroundColor: theme.textTertiary },
  itemText: { flex: 1, color: theme.textSecondary, fontSize: font.bodySmall, lineHeight: 19 },
  itemActive: { color: theme.text },
  itemDone: { color: theme.textTertiary, textDecorationLine: 'line-through' },
});
