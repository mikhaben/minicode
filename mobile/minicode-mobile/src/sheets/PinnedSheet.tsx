import { useMemo, useRef, useState } from 'react';
import { Keyboard, Pressable, StyleSheet, Text, View } from 'react-native';
import { BottomSheetScrollView, type BottomSheetScrollViewMethods } from '@gorhom/bottom-sheet';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { pinWaitsOnUser, resolvedPinsLabel, sessionPinGroups, taskListCounts, taskListProgressLabel } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { MachineKey } from '../data/machines';
import { PinCard, ResolvedPin } from '../features/pins/PinCard';
import { TasksSection } from '../features/pins/TasksSection';
import { refreshPins, usePinsFeed } from '../features/pins/feed';
import { useSessionTaskList } from '../features/pins/taskList';
import { font, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export type PinnedSheetProps = { machineKey: MachineKey; sessionId: string };
type Tab = 'tasks' | 'notes';
const INLINE_NOTE_LIMIT = 5;

export function PinnedSheet({ machineKey, sessionId }: SheetContentProps<'pinned'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const insets = useSafeAreaInsets();
  const scroll = useRef<BottomSheetScrollViewMethods>(null);
  const reveal = useRef({ viewport: 0, header: 0, top: 0, height: 0, finished: false });
  const tasks = useSessionTaskList(machineKey, sessionId);
  const feed = usePinsFeed(machineKey, sessionId, state => state);
  const groups = useMemo(() => sessionPinGroups(feed.notes), [feed.notes]);
  const [picked, setPicked] = useState<Tab>();
  const [openForm, setOpenForm] = useState<string>();
  const [showResolved, setShowResolved] = useState<boolean>();
  const [retrying, setRetrying] = useState(false);
  const retryPending = useRef(false);
  const hasTasks = !!tasks?.items.length;
  const hasNotes = feed.notes.length > 0;
  const waiting = groups.open.some(pinWaitsOnUser);
  const mixed = hasTasks && hasNotes;
  const firstTab = waiting ? 'notes' : 'tasks';
  if (mixed && picked === undefined) setPicked(firstTab);
  const active = mixed ? picked ?? firstTab : hasTasks ? 'tasks' : 'notes';
  const counts = tasks && taskListCounts(tasks.items);
  const progress = tasks ? taskListProgressLabel(tasks.items) : '';
  const complete = progress === 'Complete';
  const completed = counts?.completed ?? 0;
  const total = tasks?.items.length ?? 0;
  const actionable = total - (counts?.cancelled ?? 0);
  const openCount = groups.open.length;
  const ongoing = groups.open.some(note => note.id === openForm) ? openForm : undefined;
  if (active === 'notes' && groups.resolved.length > 0 && openCount === 0 && showResolved === undefined) setShowResolved(true);
  const resolvedOpen = showResolved ?? openCount === 0;
  const resolvedLabel = resolvedPinsLabel(groups.resolved.length);
  const failed = feed.error !== undefined;
  const loading = retrying || (!feed.loaded && !failed);

  const revealWorking = () => {
    const { viewport, header, top, height, finished } = reveal.current;
    if (finished || active !== 'tasks' || !height || !header || viewport <= header) return;
    reveal.current.finished = true;
    const offset = Math.min(top, top + height + header - viewport);
    if (offset > 0) scroll.current?.scrollTo({ y: offset, animated: false });
  };
  const select = (tab: Tab) => {
    if (active === tab) return;
    Keyboard.dismiss();
    reveal.current.height = 0;
    reveal.current.finished = false;
    scroll.current?.scrollTo({ y: 0, animated: false });
    setPicked(tab);
  };
  const open = (id: string) => {
    Keyboard.dismiss();
    setOpenForm(id);
  };
  const retry = () => {
    if (retryPending.current) return;
    retryPending.current = true;
    setRetrying(true);
    void refreshPins(machineKey, sessionId).finally(() => {
      retryPending.current = false;
      setRetrying(false);
    });
  };

  return <BottomSheetScrollView testID="pinned-scroll" ref={scroll} showsVerticalScrollIndicator={false} keyboardShouldPersistTaps="handled"
    onScrollBeginDrag={() => { reveal.current.finished = true; }}
    onLayout={event => { reveal.current.viewport = event.nativeEvent.layout.height; revealWorking(); }}
    stickyHeaderIndices={[0]} contentContainerStyle={{ paddingBottom: insets.bottom + space.bottom }}>
    <View style={styles.header}>
      {mixed ? <View accessibilityRole="tablist" style={styles.segment}>
        <TabButton label="Tasks" count={`${completed}/${actionable || total}`} accessibilityLabel={`Tasks, ${progress}`}
          selected={active === 'tasks'} onPress={() => select('tasks')} />
        <TabButton label="Sticky notes" count={openCount || undefined}
          accessibilityLabel={`Sticky notes${openCount ? `, ${openCount} open` : ''}${waiting ? ', waiting for you' : ''}`}
          waiting={waiting} selected={active === 'notes'} onPress={() => select('notes')} />
      </View> : <SheetHeader title={hasTasks ? 'Tasks' : 'Sticky notes'}
        trailing={hasTasks && <Text style={[styles.progress, complete && styles.complete]}>{progress}</Text>} />}
    </View>
    <View testID="pinned-content" style={styles.content} onLayout={event => { reveal.current.header = event.nativeEvent.layout.y; revealWorking(); }}>
      {hasTasks && <View style={active !== 'tasks' && styles.hidden} accessibilityElementsHidden={active !== 'tasks'} importantForAccessibility={active === 'tasks' ? 'auto' : 'no-hide-descendants'}>
        <TasksSection list={tasks} onWorkingLayout={event => {
          if (active !== 'tasks') return;
          const { y, height } = event.nativeEvent.layout;
          reveal.current.top = y;
          reveal.current.height = height;
          revealWorking();
        }} />
      </View>}
      {hasNotes && <View style={active !== 'notes' && styles.hidden} accessibilityElementsHidden={active !== 'notes'} importantForAccessibility={active === 'notes' ? 'auto' : 'no-hide-descendants'}>
        {groups.open.map((note, index) => <PinCard key={note.id} note={note} machineKey={machineKey} sessionId={sessionId} onOpen={open}
          last={index === openCount - 1 && !groups.resolved.length}
          collapsed={ongoing === undefined ? openCount > INLINE_NOTE_LIMIT : ongoing !== note.id} />)}
        {groups.resolved.length > 0 && <Pressable testID="pinned-resolved" accessibilityRole="button" accessibilityLabel={resolvedLabel}
          accessibilityState={{ expanded: resolvedOpen }} onPress={() => setShowResolved(!resolvedOpen)} style={({ pressed }) => [styles.fold, pressed && styles.pressed]}>
          <Icon name={resolvedOpen ? 'up' : 'down'} size={14} color={theme.textTertiary} />
          <Text style={styles.foldText}>{resolvedLabel}</Text>
        </Pressable>}
        {resolvedOpen && groups.resolved.map(note => <ResolvedPin key={note.id} note={note} />)}
      </View>}
      {(loading || failed) && <View style={styles.status}>
        <Text accessibilityRole={loading ? undefined : 'alert'} accessibilityLiveRegion="polite" style={styles.statusText}>
          {loading ? 'Loading sticky notes…' : 'Couldn’t load sticky notes.'}
        </Text>
        {!loading && <Pressable accessibilityRole="button" onPress={retry} style={({ pressed }) => [styles.retry, pressed && styles.pressed]}>
          <Text style={styles.link}>Retry</Text>
        </Pressable>}
      </View>}
      {!hasTasks && !hasNotes && feed.loaded && !loading && !failed && <Text style={styles.empty}>No sticky notes</Text>}
    </View>
  </BottomSheetScrollView>;
}

function TabButton({ label, count, accessibilityLabel, selected, waiting, onPress }: {
  label: string; count?: string | number; accessibilityLabel: string; selected: boolean; waiting?: boolean; onPress: () => void;
}) {
  const styles = useStyles(makeStyles);
  return <Pressable accessibilityRole="tab" accessibilityLabel={accessibilityLabel} accessibilityState={{ selected }} onPress={onPress}
    style={({ pressed }) => [styles.tab, selected && styles.selected, pressed && styles.pressed]}>
    <Text style={[styles.tabLabel, selected && styles.selectedLabel]}>{label}</Text>
    {count !== undefined && <Text style={styles.count}>{count}</Text>}
    {waiting && <View style={styles.dot} />}
  </Pressable>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  header: { paddingHorizontal: space.lg + space.xs, paddingBottom: space.sm, backgroundColor: theme.surfaceSheet },
  segment: { flexDirection: 'row', borderRadius: radius.md, padding: 3, backgroundColor: theme.fillHover },
  tab: { flex: 1, minHeight: size.hit - 6, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 7, borderRadius: radius.sm },
  selected: { backgroundColor: theme.fillSelected },
  tabLabel: { color: theme.textSecondary, flexShrink: 1, fontSize: font.bodySmall, fontWeight: '600' },
  selectedLabel: { color: theme.text },
  count: { color: theme.textSecondary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  dot: { width: 7, height: 7, borderRadius: radius.pill, backgroundColor: theme.needs },
  progress: { color: theme.textSecondary, fontSize: font.bodySmall, fontVariant: ['tabular-nums'], alignSelf: 'center' },
  complete: { color: theme.done },
  content: { paddingHorizontal: space.lg + space.xs },
  hidden: { display: 'none' },
  fold: { flexDirection: 'row', alignItems: 'center', gap: 9, minHeight: size.hit, marginTop: space.sm },
  foldText: { color: theme.textTertiary, fontSize: font.bodySmall, fontWeight: '500' },
  status: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: size.hit, marginTop: space.sm, borderTopWidth: 1, borderColor: theme.strokeControl },
  statusText: { flex: 1, color: theme.textSecondary, fontSize: font.bodySmall },
  retry: { minHeight: size.hit, justifyContent: 'center', paddingHorizontal: space.sm },
  link: { color: theme.link, fontSize: font.bodySmall, fontWeight: '500' },
  empty: { color: theme.textTertiary, fontSize: font.cardHeader, textAlign: 'center', paddingVertical: space.xl },
  pressed: { opacity: OPACITY.pressed },
});
