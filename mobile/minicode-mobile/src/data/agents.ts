import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { childrenOf, descendantsOf, type SessionRow } from '@minicode/core';
import type { WatchedSession } from '@minicode/protocol';
import { machineSubscribe } from '../app/hostRuntime';
import type { MachineKey } from './machines';
import { useIndexValue, useSessionIndex } from './sessionIndex';
import { jsonEqual } from './storeKit';


/** Every session the machine's lists hold, archived ones too: the rows the agent tree is drawn from. */
export function useMachineSessions(machine: MachineKey): readonly SessionRow[] {
  return useIndexValue(useSessionIndex(machine), index => index.getSessions());
}

const sameRows = (a: readonly SessionRow[], b: readonly SessionRow[]) => a.length === b.length && a.every((row, index) => row === b[index]);

/**
 * A part of the machine's sessions, read again when its lists change: a read `isEqual` to the
 * previous one keeps the previous value, so the reader skips list changes outside its part, such as
 * another session streaming. `read` must be memoized: a new one reads again.
 */
function useSessionsPart<T>(machine: MachineKey, read: (sessions: readonly SessionRow[]) => T, isEqual: (a: T, b: T) => boolean, includeRoots = false): T {
  const index = useSessionIndex(machine);
  const last = useRef<{ sessions: readonly SessionRow[]; read: typeof read; value: T }>(undefined);
  return useSyncExternalStore(index.subscribe, () => {
    const sessions = includeRoots ? index.getSessions() : index.getAttachedSessions();
    const known = last.current;
    if (known && known.sessions === sessions && known.read === read) return known.value;
    const value = read(sessions);
    last.current = { sessions, read, value: known && isEqual(known.value, value) ? known.value : value };
    return last.current.value;
  });
}

/** The sessions `parentId` started, as core `childrenOf` orders them; the same array while none of them changed. */
export function useChildSessions(machine: MachineKey, parentId: string, order?: readonly string[]): readonly SessionRow[] {
  // `childrenOf` returns the rows it was given.
  return useSessionsPart(machine, useCallback(sessions => childrenOf(sessions, parentId, order) as SessionRow[], [parentId, order]), sameRows);
}

/** Of `useChildSessions`, the ones an agent list shows: an archived agent leaves. */
export function useListedChildSessions(machine: MachineKey, parentId: string, order?: readonly string[]): readonly SessionRow[] {
  // `childrenOf` returns the rows it was given.
  return useSessionsPart(machine, useCallback(sessions => (childrenOf(sessions, parentId, order) as SessionRow[]).filter(row => !row.archived), [parentId, order]), sameRows);
}

export function useTurnChildSessions(
  machine: MachineKey,
  parentId: string,
  windowStart: number,
  windowEnd: number,
  order?: readonly string[],
): readonly SessionRow[] {
  return useSessionsPart(
    machine,
    useCallback(
      sessions => (childrenOf(sessions, parentId, order) as SessionRow[]).filter(
        row => !row.archived && row.createdAt >= windowStart && row.createdAt < windowEnd,
      ),
      [parentId, windowStart, windowEnd, order],
    ),
    sameRows,
  );
}

type Start = Pick<SessionRow, 'id' | 'createdAt'>;
const sameStarts = (a: readonly Start[], b: readonly Start[]) => a.length === b.length && a.every((row, index) => row.id === b[index]!.id && row.createdAt === b[index]!.createdAt);
/** When each session `parentId` started was created: the same list while none is added or removed, whatever their status does. */
export function useChildStarts(machine: MachineKey, parentId: string): readonly Start[] {
  return useSessionsPart(machine, useCallback(sessions => childrenOf(sessions, parentId).map(({ id, createdAt }) => ({ id, createdAt })), [parentId]), sameStarts);
}

type Members = { agents: readonly SessionRow[]; driven: readonly SessionRow[] };
/**
 * Every agent below `rootId` (core `descendantsOf`), and the sessions in `extra` it drives that are
 * not among them; the same lists while none of their sessions changed.
 */
export function useAgentMembers(machine: MachineKey, rootId: string, extra: readonly string[]): Members {
  return useSessionsPart(machine, useCallback((sessions): Members => {
    // `descendantsOf` returns the rows it was given.
    const agents = descendantsOf(sessions, rootId) as SessionRow[];
    return { agents, driven: sessions.filter(row => extra.includes(row.id) && row.id !== rootId && !agents.includes(row)) };
  }, [rootId, extra]), (a, b) => sameRows(a.agents, b.agents) && sameRows(a.driven, b.driven), extra.length > 0);
}

/**
 * The sessions `sessionId` started or watches (`agents.watching`), children first in start order,
 * while `enabled`; undefined until the first list arrives. The topic is the machine's, so it opens
 * again after a reconnect.
 */
export function useWatching(machine: MachineKey, sessionId: string, enabled: boolean): readonly WatchedSession[] | undefined {
  const [list, setList] = useState<{ key: string; sessions: readonly WatchedSession[] }>();
  const key = `${machine}\n${sessionId}`;
  useEffect(() => {
    if (!enabled) return;
    let last: readonly WatchedSession[] | undefined;
    const receive = (value: { sessions: WatchedSession[] }) => {
      if (last && jsonEqual(last, value.sessions)) return;
      last = value.sessions;
      setList({ key, sessions: value.sessions });
    };
    const subscription = machineSubscribe('agents.watching', { sessionId }, { snapshot: receive, event: receive }, machine);
    return () => subscription.close();
  }, [machine, sessionId, enabled, key]);
  return enabled && list?.key === key ? list.sessions : undefined;
}
