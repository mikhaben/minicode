import { useState } from 'react';
import { Pressable, StyleSheet, Text, View, type LayoutChangeEvent } from 'react-native';
import { TASK_LIST_FOLD, type TaskList, type TaskListItem } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, radius, size } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Icon } from '../../ui/Icon';


const STATE_LABEL: Record<TaskListItem['status'], string> = {
  completed: 'Completed', in_progress: 'In progress', pending: 'Pending', cancelled: 'Cancelled',
};

type RowLayout = (event: LayoutChangeEvent) => void;

export function TasksSection({ list, onWorkingLayout }: { list: TaskList; onWorkingLayout?: RowLayout }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [showCompleted, setShowCompleted] = useState<boolean>();
  const leadingCompleted = list.items.findIndex(item => item.status !== 'completed');
  const activeIndex = list.items.findIndex(item => item.status === 'in_progress');
  const working = activeIndex >= 0;
  const canFold = list.items.length > TASK_LIST_FOLD.above && leadingCompleted > 0 &&
    (working || list.items.some(item => item.status === 'pending'));
  if (canFold && !working && showCompleted === undefined) setShowCompleted(true);
  const expanded = showCompleted ?? !working;
  const hidden = canFold && !expanded ? leadingCompleted : 0;
  return <View testID="pinned-tasks">
    {list.explanation ? <Text style={styles.explanation}>{list.explanation}</Text> : null}
    {canFold && <Pressable accessibilityRole="button" accessibilityState={{ expanded }}
      onPress={() => setShowCompleted(!expanded)} style={({ pressed }) => [styles.fold, pressed && styles.pressed]}>
      <Icon name="check" size={size.icon} color={theme.done} />
      <Text style={styles.foldText}>{leadingCompleted} completed</Text>
      <Icon name={expanded ? 'up' : 'down'} size={14} color={theme.textTertiary} />
    </Pressable>}
    {list.items.slice(hidden).map((item, index) => <TrailRow key={index + hidden} item={item} last={index + hidden === list.items.length - 1}
      onLayout={index + hidden === activeIndex ? onWorkingLayout : undefined} />)}
  </View>;
}

function TrailRow({ item, last, onLayout }: { item: TaskListItem; last: boolean; onLayout: RowLayout | undefined }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const done = item.status === 'completed';
  const working = item.status === 'in_progress';
  const cancelled = item.status === 'cancelled';
  return <View accessible accessibilityLabel={`${STATE_LABEL[item.status]}: ${item.text}`} style={styles.row} onLayout={onLayout}>
    {!last && <View style={[styles.trail, done && styles.trailDone]} />}
    <View style={styles.symbol}>
      {done ? <Icon name="check" size={size.rowIcon} color={theme.done} /> :
        <View style={[styles.ring, working && styles.ringWorking]}>
          {working && <View style={styles.dot} />}
          {cancelled && <View style={styles.dash} />}
        </View>}
    </View>
    <Text style={[styles.task, working && styles.working, (done || cancelled) && styles.quiet]}>{item.text}</Text>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'flex-start', gap: 12, paddingVertical: 14 },
  symbol: { width: size.rowIcon, height: 22, alignItems: 'center', justifyContent: 'center' },
  trail: { position: 'absolute', width: 1, left: size.rowIcon / 2 - 0.5, top: 39, bottom: -11, backgroundColor: theme.strokeStrong },
  trailDone: { backgroundColor: theme.done, opacity: 0.4 },
  ring: { width: 17, height: 17, borderRadius: radius.pill, borderWidth: 1.5, borderColor: theme.textTertiary, alignItems: 'center', justifyContent: 'center' },
  ringWorking: { borderWidth: 2, borderColor: theme.working },
  dot: { width: 7, height: 7, borderRadius: radius.pill, backgroundColor: theme.working },
  dash: { width: 7, height: 1.5, backgroundColor: theme.textTertiary },
  task: { flex: 1, color: theme.text, fontSize: font.rowTitleSmall, lineHeight: 22 },
  working: { fontWeight: '600' },
  quiet: { color: theme.textSecondary },
  explanation: { color: theme.textSecondary, fontSize: font.bodySmall, lineHeight: 20, marginTop: 6 },
  fold: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: size.hit },
  foldText: { color: theme.textSecondary, fontSize: font.bodySmall, fontWeight: '500' },
  pressed: { opacity: OPACITY.pressed },
});
