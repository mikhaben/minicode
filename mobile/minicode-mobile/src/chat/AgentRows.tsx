import { createContext, memo, useCallback, useContext, useEffect, useMemo, useState } from 'react';
import { Pressable, StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import { agentLiveStatus, agentRowStatus, backgroundWorkOf, harnessTitle, type AgentStatusFields, type AgentRowOutcome, type BuiltinRun, type SessionRowStatus, type SubAgentStatus, type WorkStatus, type SessionRow } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { WatchedTombstone } from '@minicode/protocol';
import { retained } from '../app/types';
import { useTurnChildSessions } from '../data/agents';
import type { MachineKey } from '../data/machines';
import { followSession, useSessionSelector, type SessionState } from '../data/sessionStore';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Orb } from '../orb/Orb';
import type { OrbState } from '../orb/orbModel';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { STATUS_LABEL, StatusDot } from '../ui/StatusDot';
import { RowLine, withoutTrailingDots } from '../features/home/RowBody';
import { SignatureLine } from './SignatureLine';
import { turnsOfSession, turnStatus, type AgentTurnView, type Turn } from './turns';
import { TICKER_LINE, WorkTicker } from './WorkTicker';


/**
 * What a chat's turns need to place the rows of the agents its session started (D237): each agent
 * turn's index among the turns that have a start time, those start times in order, and the order
 * `agents.watching` lists the children in. Absent where the machine serves no agents.
 */
export type AgentPlacement = {
  machineKey: MachineKey;
  parentId: string;
  turnStarts: readonly number[];
  turnIndex: ReadonlyMap<string, number>;
  historyStart?: number;
  historyEnd?: number;
  order?: readonly string[];
  open: (row: SessionRow) => void;
  openSender?: (sessionId: string, projectId?: string) => void;
  /** The harness's own runs by the id of the turn that spawned them, and what tapping one does. */
  runs: ReadonlyMap<string, readonly BuiltinRun[]>;
  openRun: (run: BuiltinRun) => void;
  rowed?: ReadonlySet<string>;
  tombstones?: ReadonlyMap<string, WatchedTombstone>;
};
export type AgentReportPlacement = Pick<AgentPlacement, 'rowed' | 'tombstones' | 'openSender'>;
export const AgentPlacementContext = createContext<AgentPlacement | undefined>(undefined);
export const AgentReportContext = createContext<AgentReportPlacement | undefined>(undefined);

/**
 * The runs each agent turn spawned, by turn id, in transcript order. While no turn gains or loses a
 * run and no run changes, it is `previous` itself, so a streaming delta re-places no rows.
 */
export function runsByTurn(turns: readonly { kind: string; id: string; blocks?: readonly { id: string }[] }[], runs: readonly BuiltinRun[], previous?: ReadonlyMap<string, readonly BuiltinRun[]>): ReadonlyMap<string, readonly BuiltinRun[]> {
  const byId = new Map<string, BuiltinRun[]>();
  for (const run of runs) {
    const id = run.blockId ?? run.id;
    byId.set(id, [...byId.get(id) ?? [], run]);
  }
  const next = new Map<string, BuiltinRun[]>();
  if (runs.length) for (const turn of turns) {
    if (turn.kind !== 'agent') continue;
    for (const block of turn.blocks ?? []) {
      const list = byId.get(block.id);
      if (list) next.set(turn.id, [...next.get(turn.id) ?? [], ...list]);
    }
  }
  const same = previous && previous.size === next.size
    && [...next].every(([id, list]) => { const old = previous.get(id); return old?.length === list.length && list.every((run, index) => old[index] === run); });
  return same ? previous : next;
}

/** Each agent turn with a start time and its index, for `turnForChild`'s windows. */
export function turnWindows(turns: readonly { kind: string; id: string; startedAt?: number; continuation?: boolean }[]): { turnStarts: number[]; turnIndex: Map<string, number> } {
  const turnStarts: number[] = [], turnIndex = new Map<string, number>();
  for (const turn of turns) {
    if (turn.kind !== 'agent' || turn.continuation || turn.startedAt === undefined) continue;
    turnIndex.set(turn.id, turnStarts.length);
    turnStarts.push(turn.startedAt);
  }
  return { turnStarts, turnIndex };
}


const NEEDS_LABEL: Record<string, string> = { approval: 'Waiting for approval…', question: 'Asking a question…' };
/** Before a running agent's own session arrives: core's first thinking words. */
const STARTING = agentLiveStatus({ status: 'running' }).work;

/**
 * An agent's status from its list row: what it waits on while it needs the user, else its own
 * background subagents, else a message of the user's it is sending (backend D276), else the
 * background commands its ended turn left running, else how that turn ended (core
 * `sessionRowStatus`'s order). A running agent's live words, and its background work's titles,
 * come from its session instead (`useAgentStatus`).
 */
export function settledStatus(row: AgentStatusFields, sheet = false): WorkStatus {
  const { state, work } = agentLiveStatus(row);
  if (sheet && state.kind === 'waiting') return { ...work, label: NEEDS_LABEL[row.attention?.kind ?? ''] ?? 'Waiting for you' };
  if (sheet && state.kind === 'ended' && !row.latestTurn && state.outcome === 'stopped') return { ...work, key: 'idle', label: 'Idle' };
  if (sheet && work.key === 'background') return { ...work, label: STATUS_LABEL.background };
  return sheet && state.kind === 'none' ? { ...work, label: 'Idle' } : work;
}

/**
 * A reader of the latest turn's work status, from the session the row follows while its agent
 * runs. It chains each read's turns into the next, so a delta regroups only the turns it changed.
 * A live status is keyed by its words, so a row rolls only when they change (D108): ten agents each
 * reading file after file would otherwise roll every row with every call.
 */
export function liveStatusReader(): (state: SessionState) => WorkStatus {
  let previous: readonly Turn[] | undefined;
  return state => {
    const value = retained(state);
    const turns = value && turnsOfSession(value.session, previous);
    previous = turns;
    const turn = turns?.findLast((item): item is AgentTurnView => item.kind === 'agent' && !item.compact);
    const status = turn ? turnStatus(turn) : STARTING;
    return status.live ? agentLiveStatus({ status: 'running' }, { turn: { ...status, key: status.label } }).work : status;
  };
}
const sameStatus = (a: WorkStatus, b: WorkStatus) => a.key === b.key && a.label === b.label && a.live === b.live && a.wave === b.wave;
/**
 * How often a running agent's row reads its session, at most (D108; owner policy, 2026-10-14): a
 * status holds at least `WORK_HOLD_MS` (850 ms) on screen, so a row shows at most about one a
 * second, and reading four times a second delays a new one by 250 ms at most. The throttle's
 * trailing read always lands the latest state.
 */
const ROW_READ_MS = 250;

/** The background work's status from the session a row follows, once it arrived. */
function backgroundStatusOf(state: SessionState): WorkStatus | undefined {
  const value = retained(state);
  const work = value && backgroundWorkOf(value.session);
  return work && agentLiveStatus({ backgroundTasks: 1 }, { background: work }).work;
}
const sameMaybeStatus = (a: WorkStatus | undefined, b: WorkStatus | undefined) => a === b || (!!a && !!b && sameStatus(a, b));

/**
 * An agent's row status (D237 row status): settled and waiting agents read their list row; only a
 * running one, or one whose background work runs, follows its session while its row is mounted,
 * for the live words or the work's titles, without entering the closed-session cache.
 */
function useAgentStatus(machineKey: MachineKey, row: SessionRow, sheet: boolean): WorkStatus {
  const status = agentRowStatus(row);
  const running = status.kind === 'running';
  const titles = status.kind === 'background' && !sheet;
  const follows = running || titles;
  useEffect(() => follows ? followSession(machineKey, row.id) : undefined, [follows, machineKey, row.id]);
  const [liveStatusOf] = useState(liveStatusReader);
  const live = useSessionSelector(machineKey, row.id, liveStatusOf, sameStatus, ROW_READ_MS);
  const titled = useSessionSelector(machineKey, row.id, backgroundStatusOf, sameMaybeStatus, ROW_READ_MS);
  if (running) return live;
  const settled = settledStatus(row, sheet);
  return (settled.key !== 'sending' && titles && titled) || settled;
}

/** The keys of a `subStatus` that waits on the user, which tone and dot like the row's own wait. */
const SUB_NEEDS = new Set(['needs', 'sub-needs', 'sub-question']);

/** A settled row's still status when a sub-agent places it (core `subAgentStatus`), in its words. */
function subStatus(sub: SubAgentStatus): WorkStatus {
  return { key: sub.kind === 'needs' ? sub.question ? 'sub-question' : 'sub-needs' : `sub-${sub.kind}`, label: sub.label, live: false, wave: false };
}

/** The keys of a status whose turn ended while only background commands run (core `backgroundWaitStatus`, backend D278). */
const BACKGROUND = new Set(['background', 'sub-background']);

/** No runs in a turn, one list for every such turn. */
const NO_RUNS: readonly BuiltinRun[] = [];
const AGENT_ORB = 14;
const AGENT_ORB_STATE: Record<SessionRowStatus, OrbState> = {
  working: 'working', sending: 'sending', background: 'background', needs: 'attention', failed: 'error', unseen: 'idle', idle: 'idle',
};
const QUESTION_KEYS = new Set(['question', 'sub-question']);
const SHEET_STATUS_MAX_WIDTH = '52%';

function CrewRow({ title, status, ended, tag, agent, asks, variant, onPress }: {
  title: string; status: WorkStatus; variant: 'chat' | 'sheet';
  ended?: AgentRowOutcome; tag?: string; agent?: string; asks?: boolean; onPress?: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const tone = useCallback((shown: WorkStatus) => shown.key === 'failed' ? theme.failed : SUB_NEEDS.has(shown.key) ? theme.needs : theme.textTertiary, [theme]);
  const sheet = variant === 'sheet';
  const indicator: SessionRowStatus = status.key === 'failed' ? 'failed' : SUB_NEEDS.has(status.key) || (status.live && !status.wave) ? 'needs'
    : status.key === 'sending' ? 'sending' : BACKGROUND.has(status.key) ? 'background' : status.live || status.key === 'sub-working' ? 'working' : ended === 'done' ? 'unseen' : 'idle';
  const orb: OrbState = indicator === 'needs' && (asks || QUESTION_KEYS.has(status.key)) ? 'question' : AGENT_ORB_STATE[indicator];
  if (!sheet) return <View style={styles.chatRow}>
    <SignatureLine wrap icon={<Orb testID={`agent-orb-${orb}`} state={orb} size={AGENT_ORB} inStepWith={agent} />}
      name={title} label={[title, tag, status.label].filter(Boolean).join(', ')} onPress={onPress} status={<>
        {tag && <><Text style={styles.meta}>{tag}</Text><Text style={styles.dot}>·</Text></>}
        {ended === 'done' && <Icon name="tick" size={14} color={theme.done} />}
        {status.label ? <WorkTicker status={status} style={styles.text} stillColor={tone} /> : null}
      </>} />
  </View>;
  const shown = withoutTrailingDots(status.label);
  const body = <RowLine title={title} trailMaxWidth={SHEET_STATUS_MAX_WIDTH} trail={<>
    {tag && <Text numberOfLines={1} style={styles.meta}>{tag}</Text>}
    {indicator === 'idle' ? <Text numberOfLines={1} style={styles.meta}>{shown}</Text>
      : <StatusDot status={indicator} label={shown} accessibilityLabel={shown} />}
  </>} />;
  const label = [title, tag, shown].filter(Boolean).join(', ');
  return onPress ? <Pressable accessibilityRole="button" accessibilityLabel={label} onPress={onPress}
    style={({ pressed }) => [styles.sheetRow, pressed && styles.sheetPressed]}>{body}</Pressable>
    : <View accessibilityLabel={label} style={styles.sheetRow}>{body}</View>;
}

/** A harness logo in a built-in run's footer. */
export function HarnessMark({ harness }: { harness: string }) {
  const theme = useTheme();
  return <View testID={`agent-harness:${harness}`}><HarnessLogo harness={harness} size={size.metaLogo} color={theme.textTertiary} /></View>;
}

/** "{harness} · {model} · {effort}", the built-in run's footer. */
export function runtimeLine(harness: string, model: string | undefined, level: string | undefined): string {
  return [harnessTitle(harness), model, level].filter(Boolean).join(' · ');
}

/**
 * An agent the session started. With `sub` (the agents sheet), a
 * row whose own turn is settled says why a sub-agent places it; its own wait, failure or run wins,
 * and so do its own sending and background work, except to a sub-agent waiting on the user or,
 * while it only sends or only background commands run, one at work.
 */
export const AgentRow = memo(function AgentRow({ machineKey, row, sub, onOpen, variant = 'chat' }: {
  machineKey: MachineKey; row: SessionRow; sub?: SubAgentStatus; onOpen: (row: SessionRow) => void; variant?: 'chat' | 'sheet';
}) {
  const own = useAgentStatus(machineKey, row, variant === 'sheet');
  // A sub-agent waiting on the user shows over the row's own background work, the user's way to it.
  const yields = own.key === 'sending' ? sub?.kind === 'needs' || sub?.kind === 'working'
    : !own.live || ((own.key === 'background' || own.key === 'background-agents') && sub?.kind === 'needs')
      || (own.key === 'background' && sub?.kind === 'working');
  const status = sub && yields && !row.archived && own.key !== 'needs' && own.key !== 'failed' ? subStatus(sub) : own;
  const rowStatus = agentRowStatus(row);
  const tag = status === own && (rowStatus.kind === 'running' || rowStatus.kind === 'background') ? rowStatus.tag : undefined;
  return <CrewRow title={row.title} status={status} ended={rowStatus.kind === 'ended' ? rowStatus.outcome : undefined} tag={tag} agent={row.id}
    asks={status === own && row.attention?.kind === 'question'} variant={variant} onPress={() => onOpen(row)} />;
});

export function DeletedAgentRow({ tombstone, variant = 'chat' }: { tombstone: WatchedTombstone; variant?: 'chat' | 'sheet' }) {
  return <CrewRow title={tombstone.title} variant={variant} status={settledStatus({ tombstone })} ended="deleted" />;
}

/** One of the harness's own runs. */
export const RunRow = memo(function RunRow({ run, onOpen, variant = 'chat' }: {
  run: BuiltinRun; onOpen: (run: BuiltinRun) => void; variant?: 'chat' | 'sheet';
}) {
  return <CrewRow title={run.name} status={run.status} tag={run.tag} agent={run.native?.id ?? run.blockId ?? run.id} ended={run.state === 'working' ? undefined : run.state} variant={variant} onPress={() => onOpen(run)} />;
});

/**
 * The agents `parentId` started that sit under turn `turnIndex` (D237 placement: the turn whose
 * window holds their `createdAt`), in the order `agents.watching` lists them, then the harness's
 * own `runs` the turn spawned, in transcript order; tapping one opens its thread or its run.
 */
function windowBounds(turnStarts: readonly number[], turnIndex: number | undefined, { historyStart = -Infinity, historyEnd = Infinity }: AgentPlacement): { windowStart: number; windowEnd: number } {
  if (turnIndex === undefined || !turnStarts.length) return { windowStart: Infinity, windowEnd: -Infinity };
  return {
    windowStart: turnIndex === 0 ? historyStart : turnStarts[turnIndex]!,
    windowEnd: Math.min(turnStarts[turnIndex + 1] ?? Infinity, historyEnd),
  };
}

const AgentRowsView = memo(function AgentRowsView({
  machineKey, parentId, turnIndex, windowStart, windowEnd, runs = NO_RUNS, order, tombstones, open, openRun, style,
}: {
  machineKey: MachineKey; parentId: string; turnIndex?: number; windowStart: number; windowEnd: number;
  runs?: readonly BuiltinRun[]; order?: readonly string[]; tombstones?: ReadonlyMap<string, WatchedTombstone>;
  open: (row: SessionRow) => void; openRun: (run: BuiltinRun) => void; style?: StyleProp<ViewStyle>;
}) {
  const styles = useStyles(makeStyles);
  const children = useTurnChildSessions(machineKey, parentId, windowStart, windowEnd, order);
  const rows = useMemo(() => {
    if (turnIndex === undefined) return [];
    const live = children.filter(row => !tombstones?.has(row.id)).map(row => ({ id: row.id, createdAt: row.createdAt, row, tombstone: undefined }));
    const deleted = [...tombstones ?? []].flatMap(([id, tombstone]) =>
      tombstone.createdAt != null && tombstone.createdAt >= windowStart && tombstone.createdAt < windowEnd
        ? [{ id, createdAt: tombstone.createdAt, row: undefined, tombstone }] : []);
    return [...live, ...deleted].sort((a, b) => {
      const ai = order?.indexOf(a.id) ?? -1, bi = order?.indexOf(b.id) ?? -1;
      return ai >= 0 && bi >= 0 ? ai - bi : a.createdAt - b.createdAt;
    });
  }, [children, turnIndex, windowStart, windowEnd, tombstones, order]);
  if (!rows.length && !runs.length) return null;
  return <View testID={`agents:${turnIndex ?? -1}`} style={[styles.rows, style]}>
    {rows.map(item => item.row ? <AgentRow key={item.id} machineKey={machineKey} row={item.row} onOpen={open} />
      : <DeletedAgentRow key={item.id} tombstone={item.tombstone!} />)}
    {runs.map(run => <RunRow key={run.id} run={run} onOpen={openRun} />)}
  </View>;
});

export function AgentRows({ parentId, turnIndex, turnStarts, runs = NO_RUNS, style }: {
  parentId: string; turnIndex?: number; turnStarts: readonly number[]; runs?: readonly BuiltinRun[]; style?: StyleProp<ViewStyle>;
}) {
  const placement = useContext(AgentPlacementContext)!;
  const { windowStart, windowEnd } = windowBounds(turnStarts, turnIndex, placement);
  return <AgentRowsView machineKey={placement.machineKey} parentId={parentId} turnIndex={turnIndex} windowStart={windowStart} windowEnd={windowEnd}
    runs={runs} order={placement.order} tombstones={placement.tombstones} open={placement.open} openRun={placement.openRun} style={style} />;
}

/** Turn `turnId`'s agent rows, where the chat places agents and runs. */
export const TurnAgents = memo(function TurnAgents({ turnId, style }: { turnId: string; style?: StyleProp<ViewStyle> }) {
  const placement = useContext(AgentPlacementContext);
  const index = placement?.turnIndex.get(turnId);
  const runs = placement?.runs.get(turnId) ?? NO_RUNS;
  if (!placement || (index === undefined && !runs.length)) return null;
  const { windowStart, windowEnd } = windowBounds(placement.turnStarts, index, placement);
  return <AgentRowsView machineKey={placement.machineKey} parentId={placement.parentId} turnIndex={index} windowStart={windowStart} windowEnd={windowEnd}
    runs={runs} order={placement.order} tombstones={placement.tombstones} open={placement.open} openRun={placement.openRun} style={style} />;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  rows: { marginHorizontal: -8 },
  // Approved mobile feed .crow: 40 pt minimum with 5/8 pt insets.
  chatRow: { minHeight: 40, paddingVertical: 5, paddingHorizontal: 8 },
  sheetRow: { marginTop: 2, borderRadius: radius.md },
  sheetPressed: { backgroundColor: theme.surfacePress },
  dot: { color: theme.textFaint },
  meta: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  text: { fontSize: font.bodySmall, lineHeight: TICKER_LINE },
});
