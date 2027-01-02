import { useState } from 'react';
import { View } from 'react-native';
import Animated, { Easing, FadeIn, FadeOut, LinearTransition } from 'react-native-reanimated';
import { AGENT_PRIORITY, childrenOf, descendantsOf, orderSessionsByPriority, sessionPlaces, sessionRowStatus, subAgentStatus, WORK_TICK_MS, type SessionPlaces, type SessionRow } from '@minicode/core';
import type { WatchedTombstone } from '@minicode/protocol';
import { AgentRow, DeletedAgentRow, RunRow, settledStatus } from '../chat/AgentRows';
import { retainedRunsReader } from '../chat/builtinRuns';
import { useMachineSessions, useWatching } from '../data/agents';
import type { MachineKey } from '../data/machines';
import { useSessionSelector } from '../data/sessionStore';
import { useMotionPlays } from '../motion/MotionProvider';
import { useHeldMap } from '../motion/useHeldMap';
import { motion } from '../theme/type';
import { GroupLabel } from '../ui/GroupLabel';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


export type AgentsSheetProps = {
  machineKey: MachineKey; sessionId: string;
  /** Opens the chat of one of the agents this session started. */
  onOpenSession: (sessionId: string, projectId: string) => void;
  /** Opens one native agent by its stable id, or a tool-only run by its block id. */
  onOpenRun: (runId: string) => void;
};

type Child = { id: string; row: SessionRow } | { id: string; tombstone: WatchedTombstone };

/**
 * The chat's agents sheet (D237), grouped by kind, with attention/errors, working, done, then idle;
 * a sub-agent waiting on the user or at work places its row too, and its row says so.
 * Live status stays current while position changes coalesce in core's hold.
 */
export function AgentsSheet({ machineKey, sessionId, onOpenSession, onOpenRun }: SheetContentProps<'agents'>) {
  const sessions = useMachineSessions(machineKey);
  const watching = useWatching(machineKey, sessionId, true);
  const deleted: Child[] = (watching ?? []).flatMap(item => item.relation === 'child' && item.tombstone ? [{ id: item.sessionId, tombstone: item.tombstone }] : []);
  const deletedIds = new Set(deleted.map(item => item.id));
  // `childrenOf` returns the rows it was given.
  const children: Child[] = [...(childrenOf(sessions, sessionId, watching?.map(item => item.sessionId)) as SessionRow[])
    .filter(row => !deletedIds.has(row.id) && !row.archived).map(row => ({ id: row.id, row })), ...deleted];
  const [runsOf] = useState(retainedRunsReader);
  const runs = useSessionSelector(machineKey, sessionId, runsOf);
  const plays = useMotionPlays();
  const [touching, setTouching] = useState(false);
  // `descendantsOf` returns the rows it was given.
  const subOf = (row: SessionRow) => subAgentStatus(descendantsOf(sessions, row.id) as SessionRow[]);
  const orderedChildren = useHeldAgentOrder(children, item => {
    if ('tombstone' in item) return AGENT_PRIORITY.done;
    const { row } = item;
    const status = sessionRowStatus(row);
    if (status === 'needs' || status === 'failed') return AGENT_PRIORITY.needs;
    if (row.archived) return AGENT_PRIORITY.done;
    const sub = subOf(row);
    if (sub?.kind === 'needs') return AGENT_PRIORITY.needs;
    if (status === 'working' || status === 'sending' || status === 'background' || sub) return AGENT_PRIORITY.working;
    return settledStatus(row, true).key !== 'idle' ? AGENT_PRIORITY.done : AGENT_PRIORITY.idle;
  }, plays, touching);
  const orderedRuns = useHeldAgentOrder(runs, run => run.state === 'failed' ? AGENT_PRIORITY.needs : run.state === 'working' ? AGENT_PRIORITY.working : AGENT_PRIORITY.done, plays, touching);
  const animate = { layout: plays ? MOVE : undefined, entering: plays ? ENTER : undefined, exiting: plays ? EXIT : undefined };
  return <View testID="agents-sheet" onTouchStart={() => setTouching(true)} onTouchEnd={() => setTouching(false)} onTouchCancel={() => setTouching(false)}>
    <SheetHeader title="Agents" />
    {children.length > 0 && <GroupLabel value="Minicode" />}
    {orderedChildren.map(item => <Animated.View key={item.id} {...animate}>{'row' in item
      ? <AgentRow machineKey={machineKey} row={item.row} sub={subOf(item.row)} variant="sheet" onOpen={row => onOpenSession(row.id, row.projectId)} />
      : <DeletedAgentRow tombstone={item.tombstone} variant="sheet" />}</Animated.View>)}
    {runs.length > 0 && <GroupLabel value="Built-in" />}
    {orderedRuns.map(run => <Animated.View key={run.id} {...animate}><RunRow run={run} variant="sheet" onOpen={item => onOpenRun(item.id)} /></Animated.View>)}
  </View>;
}

const MOVE = LinearTransition.duration(WORK_TICK_MS).easing(Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]));
const ENTER = FadeIn.duration(WORK_TICK_MS);
const EXIT = FadeOut.duration(WORK_TICK_MS);

function useHeldAgentOrder<Row extends { id: string }>(rows: readonly Row[], priority: (row: Row) => number, plays: boolean, paused: boolean): Row[] {
  const live: ReadonlyMap<string, number> = new Map(rows.map(row => [row.id, priority(row)]));
  const heldPriorities = useHeldMap(live, paused, !plays);
  const [places, setPlaces] = useState<SessionPlaces>(() => new Map());
  // Agent lists arrive in creation order, which seeds placement only once.
  const ranked = rows.map((row, index) => ({ id: row.id, updatedAt: rows.length - index, row }));
  const shown = (item: (typeof ranked)[number]) => heldPriorities.get(item.id) ?? live.get(item.id)!;
  const ordered = orderSessionsByPriority(ranked, shown, places);
  // Only new members and logical group entries change render-owned placement.
  if (ranked.some(item => places.get(item.id)?.priority !== shown(item))) {
    setPlaces(sessionPlaces(ordered, shown, places));
  }
  return ordered.map(item => item.row);
}
