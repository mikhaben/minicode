import { useRef } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { BottomSheetScrollView, type BottomSheetScrollViewMethods } from '@gorhom/bottom-sheet';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { taskListProgressLabel } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { MachineKey } from '../data/machines';
import { TasksSection } from '../features/pins/TasksSection';
import { useSessionTaskList } from '../features/pins/taskList';
import { font, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export type TasksSheetProps = { machineKey: MachineKey; sessionId: string };

export function TasksSheet({ machineKey, sessionId }: SheetContentProps<'tasks'>) {
  const styles = useStyles(makeStyles);
  const insets = useSafeAreaInsets();
  const scroll = useRef<BottomSheetScrollViewMethods>(null);
  const reveal = useRef({ viewport: 0, header: 0, top: 0, height: 0, finished: false });
  const tasks = useSessionTaskList(machineKey, sessionId);
  const progress = tasks?.items.length ? taskListProgressLabel(tasks.items) : '';

  const revealWorking = () => {
    const { viewport, header, top, height, finished } = reveal.current;
    if (finished || !height || !header || viewport <= header) return;
    reveal.current.finished = true;
    const offset = Math.min(top, top + height + header - viewport);
    if (offset > 0) scroll.current?.scrollTo({ y: offset, animated: false });
  };

  return <BottomSheetScrollView testID="tasks-scroll" ref={scroll} showsVerticalScrollIndicator={false}
    onScrollBeginDrag={() => { reveal.current.finished = true; }}
    onLayout={event => { reveal.current.viewport = event.nativeEvent.layout.height; revealWorking(); }}
    stickyHeaderIndices={[0]} contentContainerStyle={{ paddingBottom: insets.bottom + space.bottom }}>
    <View style={styles.header}>
      <SheetHeader title="Tasks" trailing={!!progress && <Text style={[styles.progress, progress === 'Complete' && styles.complete]}>{progress}</Text>} />
    </View>
    <View testID="tasks-content" style={styles.content} onLayout={event => { reveal.current.header = event.nativeEvent.layout.y; revealWorking(); }}>
      {tasks && <TasksSection list={tasks} onWorkingLayout={event => {
        const { y, height } = event.nativeEvent.layout;
        reveal.current.top = y;
        reveal.current.height = height;
        revealWorking();
      }} />}
    </View>
  </BottomSheetScrollView>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  header: { paddingHorizontal: space.sheet, backgroundColor: theme.surfaceSheet },
  progress: { color: theme.textSecondary, fontSize: font.bodySmall, fontVariant: ['tabular-nums'], alignSelf: 'center' },
  complete: { color: theme.done },
  content: { paddingHorizontal: space.page },
});
