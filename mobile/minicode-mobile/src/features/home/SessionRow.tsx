import { createContext, memo, useCallback, useContext, useEffect, useRef } from 'react';
import { Pressable, StyleSheet, type AccessibilityActionEvent } from 'react-native';
import Animated, { Easing, ReduceMotion, useAnimatedStyle, useSharedValue, withDelay, withTiming } from 'react-native-reanimated';
import * as Haptics from 'expo-haptics';
import { sessionRowStatus, type SessionRow as Summary, type SessionRowStatus } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { clockState } from '../../motion/clock';
import { motion, radius } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { STATUS_LABEL } from '../../ui/StatusDot';
import { useRowWash, WASH_MS, WASH_REDUCED_MS } from './catchUp';
import { RowBody, rowIndicator, rowTitle, rowWaitingPrompt } from './RowBody';
import { useMachineState, type MachineKey } from '../../data/machines';
import { machineInfoLabel } from '../../ui/MachineMark';
import { openSheet } from '../../sheets/sheetContext';
import type { HomeRow } from '../../data/sessionIndex';


/** What a row can ask home to do; one stable object, so rows never take closures as props (PC-2). */
export type RowActions = {
  open(session: Summary, machine: MachineKey): void;
  /** Starts loading the session when a finger lands on its row; returns the release for a touch that does not open it. */
  warm?(session: Summary, machine: MachineKey): () => void;
  menu(session: Summary, machine: MachineKey): void;
  /** Resolves false when the archive did not go through. */
  archive(session: Summary, machine: MachineKey): Promise<boolean>;
};
export const RowActionsContext = createContext<RowActions | undefined>(undefined);
function useRowActions(): RowActions {
  const actions = useContext(RowActionsContext);
  if (!actions) throw new Error('RowActionsContext is missing');
  return actions;
}

/**
 * The row's content, memoized apart from the shell: a freshness change re-renders the press
 * handlers but not the content, so a reconnect's re-snapshot repaints nothing (perf test 3).
 */
const Body = memo(RowBody);
const FRESH_ACTIONS = [{ name: 'archive', label: 'Archive' }, { name: 'menu', label: 'Session menu' }];
const ARCHIVED_ACTIONS = [{ name: 'menu', label: 'Session menu' }];

/**
 * One session on home. Memoized on the row item, which the index reuses while the summary's
 * revision and freshness hold, so an upsert re-renders only its own row (PC-2, perf test 1). A
 * row whose project is not fresh in this connection is read-only: no menu or archive (PC-12).
 * Long press opens the session menu, which archives; an `archived` row (the Archived page) has no status.
 * VoiceOver reads the status the row shows, or Idle for its time.
 */
export const SessionRow = memo(function SessionRow({ item, reminder, inPinnedGroup, archived = false, showMachine = false }: {
  item: HomeRow; reminder: boolean; inPinnedGroup: boolean; archived?: boolean; showMachine?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const actions = useRowActions();
  const { machine, session, fresh } = item;
  const machineState = useMachineState(machine);
  const machineLabel = showMachine ? machineInfoLabel(machineState?.name ?? machine, machineState?.state) : undefined;
  const wash = useRowWash(item.key);
  const onPress = useCallback(() => actions.open(session, machine), [actions, session, machine]);
  // The touch's hold on the session ends after its own press handler, which takes its own hold when it opens the chat.
  const touch = useRef<() => void>(undefined);
  const onPressIn = useCallback(() => { touch.current?.(); touch.current = actions.warm?.(session, machine); }, [actions, session, machine]);
  const onPressOut = useCallback(() => { const release = touch.current; touch.current = undefined; if (release) setTimeout(release, 0); }, []);
  useEffect(() => () => touch.current?.(), []);
  const status = item.status ?? sessionRowStatus(session);
  const indicator = rowIndicator(session, status, item.agentsRunning);
  // The press that opens the menu taps back, as an iOS context menu does; VoiceOver's action does not.
  const onLongPress = useCallback(() => { void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium); actions.menu(session, machine); }, [actions, session, machine]);
  const onAction = useCallback((event: AccessibilityActionEvent) => {
    if (event.nativeEvent.actionName === 'machine-info') void openSheet('machine-info', { machine });
    else if (event.nativeEvent.actionName === 'archive') void actions.archive(session, machine);
    else if (event.nativeEvent.actionName === 'menu') actions.menu(session, machine);
  }, [actions, session, machine]);
  const waiting = indicator.kind === 'scheduled' && status === 'needs' ? `, ${STATUS_LABEL.needs}, ${rowWaitingPrompt(session, item.waiting)}` : '';
  const label = archived ? rowTitle(session) : `${rowTitle(session)}, ${indicator.kind === 'time' ? STATUS_LABEL.idle : indicator.label}${waiting}`;
  const accessibilityActions = fresh ? archived ? ARCHIVED_ACTIONS : FRESH_ACTIONS : undefined;
  return <Pressable accessibilityRole="button" accessibilityLabel={machineLabel ? `${label}, ${machineLabel}` : label}
    accessibilityActions={machineLabel ? [...(accessibilityActions ?? []), { name: 'machine-info', label: machineLabel }] : accessibilityActions} onAccessibilityAction={onAction}
    onPress={onPress} onPressIn={onPressIn} onPressOut={onPressOut} onLongPress={fresh ? onLongPress : undefined} delayLongPress={motion.longPress}
    style={({ pressed }) => [inPinnedGroup ? styles.pinnedPress : styles.press, pressed && styles.pressed]}>
    {wash && !archived && <Wash key={wash.landing} status={wash.status} />}
    <Body session={session} status={status} {...(showMachine ? { machine } : {})} {...(item.waiting ? { waiting: item.waiting } : {})} {...(item.agentsRunning ? { agentsRunning: item.agentsRunning } : {})} reminder={reminder} plain={archived} />
  </Pressable>;
});

const WASH_HOLD = 0.35;
const WASH_EASE = Easing.bezier(0, 0, 0.58, 1);
function washInk(theme: ThemeTokens, status: SessionRowStatus): { color: string; level: number } {
  if (status === 'needs') return { color: theme.needs, level: 0.14 };
  return { color: status === 'failed' ? theme.failed : status === 'unseen' ? theme.done : theme.working, level: 0.13 };
}

function Wash({ status }: { status: SessionRowStatus }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const ink = washInk(theme, status);
  const level = useSharedValue(ink.level);
  useEffect(() => {
    const duration = clockState().reduceMotion ? WASH_REDUCED_MS : WASH_MS;
    level.set(withDelay(duration * WASH_HOLD, withTiming(0, { duration: duration * (1 - WASH_HOLD), easing: WASH_EASE, reduceMotion: ReduceMotion.Never }), ReduceMotion.Never));
  }, [level]);
  const fade = useAnimatedStyle(() => ({ opacity: level.get() }));
  return <Animated.View testID={`wash-${status}`} pointerEvents="none" style={[styles.wash, { backgroundColor: ink.color }, fade]} />;
}

const pressLayout = { marginTop: 2, borderRadius: radius.md };
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  press: { ...pressLayout, backgroundColor: theme.bg },
  pinnedPress: pressLayout,
  pressed: { backgroundColor: theme.surfacePress },
  wash: { ...StyleSheet.absoluteFill, borderRadius: radius.md },
});
