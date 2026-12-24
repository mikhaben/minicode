import { useCallback, useRef, useSyncExternalStore } from 'react';
import { AppState } from 'react-native';
import type { QueuedSends, SessionRef } from '@minicode/client';
import { nativeClient, resetNativeClient } from './clientRuntime';
import { open, closed, copies, saved, keyOf, LOADING, type Entry, type SessionHistoryState, type SessionState } from './sessionStoreState';
import { isKnownBlock, type Block, type HostSession, type EndReason } from '@minicode/protocol';
import { reasonText } from '../app/failure';
import { retained } from '../app/types';
import type { MachineKey } from './machines';
import { frameBatch, throttle } from './storeKit';
import { dropTranscriptState, flushTranscripts, forgetTranscript, hasTranscript, noteLiveSessions, queueTranscript, readTranscript, retainTranscriptsWhile, saveTranscript } from './transcriptCache';

export { CLOSED_SESSIONS, type SessionHistoryState, type SessionState } from './sessionStoreState';
export const INITIAL_SESSION_WINDOW_TURNS = 20;
export const PREFETCH_SESSION_WINDOW_TURNS = 10;

const listeners = new Map<string, Set<() => void>>();
const dirty = new Set<string>();
const batch = frameBatch(() => {
  const keys = [...dirty]; dirty.clear();
  for (const key of keys) for (const listener of [...listeners.get(key) ?? []]) listener();
});
const refOf = (entry: Pick<Entry, 'machineKey' | 'sessionId'>): SessionRef => ({ environmentId: entry.machineKey, sessionId: entry.sessionId });
function changed(key: string) { dirty.add(key); batch.schedule(); }
function inFlight(block: Block): boolean {
  if (isKnownBlock(block) && block.role === 'user') return block.turn?.state === 'running' || block.turn?.state === 'submitted';
  return (block as { streaming?: boolean }).streaming === true;
}
function idleCopy(copy: HostSession): HostSession {
  const blocks = copy.session.blocks ?? [];
  if (copy.status !== 'running' && !copy.session.busy && !blocks.some(inFlight)) return copy;
  return { ...copy, status: copy.status === 'running' ? 'idle' : copy.status,
    session: { ...copy.session, busy: false, blocks: blocks.map((block): Block => {
      if (!inFlight(block)) return block;
      if (isKnownBlock(block) && block.role === 'user' && block.turn) return { ...block, turn: { ...block.turn, state: 'unknown' } };
      return { ...block, streaming: false } as Block;
    }) },
  };
}
function unavailable(code: EndReason, previous: HostSession | undefined): SessionState {
  const reason = reasonText(code);
  return { kind: 'error', message: `Conversation unavailable: ${reason}`, previous, reason,
    ...(code === 'environment_offline' ? { offline: true } : {}), ...(code === 'not_found' ? { gone: true } : {}) };
}
function sameSessionHistory(a: SessionHistoryState | undefined, b: SessionHistoryState | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.hasOlder === b.hasOlder && a.loadingOlder === b.loadingOlder && a.firstBlockId === b.firstBlockId && a.error === b.error;
}
function receive(entry: Entry) {
  if (entry.closed) return;
  const value = entry.lease.getSnapshot();
  const previous = retained(entry.state);
  switch (value.kind) {
    case 'loading': entry.state = LOADING; break;
    case 'live': {
      entry.synced = true;
      noteLiveSessions(entry.machineKey, [{ id: entry.sessionId, revision: value.value.revision, archived: value.value.archived }]);
      const history = value.history;
      entry.state = entry.state.kind === 'ready' && entry.state.data === value.value && sameSessionHistory(entry.state.history, history)
        ? entry.state
        : { kind: 'ready', data: value.value, ...(history === undefined ? {} : { history }) };
      break;
    }
    case 'stale': {
      const history = value.history;
      const withHistory = history === undefined ? {} : { history };
      entry.state = value.cause === 'saved'
        ? { kind: 'error', message: 'Saved copy', previous: idleCopy(value.value), savedAt: value.savedAt, ...withHistory }
        : value.cause === 'resync'
          ? { kind: 'error', message: 'Resyncing conversation', previous: value.value, resyncing: true, ...withHistory }
          : { ...unavailable('environment_offline', value.value), ...withHistory };
      break;
    }
    case 'missing':
      forgetTranscript(entry.machineKey, entry.sessionId);
      entry.state = unavailable('not_found', previous);
      break;
    case 'error':
      entry.state = unavailable(value.message as EndReason, value.previous ?? previous);
  }
  changed(keyOf(entry.machineKey, entry.sessionId));
}
export function saveSessionsNow() {
  for (const [key, entry] of open) {
    const copy = copies.get(key);
    if (copy && entry.synced && !entry.transient && entry.state.kind === 'ready') {
      queueTranscript(entry.machineKey, {
        session: copy.value,
        ...(copy.cursor === undefined ? {} : { cursor: copy.cursor }),
        ...(copy.window === undefined ? {} : { window: copy.window }),
      });
    }
  }
  flushTranscripts();
}
const unanswered = (machineKey: MachineKey, sessionId: string) =>
  nativeClient.queuedSends?.getSnapshot().some(send => send.environmentId === machineKey && send.sessionId === sessionId && send.phase !== 'accepted') ?? false;
retainTranscriptsWhile(unanswered);
function saveQueuedConversation(machineKey: MachineKey, sessionId: string) {
  const key = keyOf(machineKey, sessionId);
  const copy = copies.get(key) ?? closed.peek(key)?.copy;
  if (!copy || copy.savedAt !== undefined || hasTranscript(machineKey, sessionId, copy.value.revision)) return;
  saveTranscript(machineKey, {
    session: copy.value,
    ...(copy.cursor === undefined ? {} : { cursor: copy.cursor }),
    ...(copy.window === undefined ? {} : { window: copy.window }),
  });
}
let queueWatch: { sends: QueuedSends; stop(): void } | undefined;
function watchQueuedSends() {
  const sends = nativeClient.queuedSends;
  if (!sends || queueWatch?.sends === sends) return;
  queueWatch?.stop();
  const save = () => { for (const send of sends.getSnapshot()) if (unanswered(send.environmentId, send.sessionId)) saveQueuedConversation(send.environmentId, send.sessionId); };
  queueWatch = { sends, stop: sends.subscribe(save) };
  save();
}
let watching = false;
function watchAppState() {
  if (watching) return;
  watching = true;
  let previous = AppState.currentState;
  AppState.addEventListener('change', state => {
    if (previous === 'active' && state !== 'active') saveSessionsNow();
    previous = state;
  });
}
function seed(machineKey: MachineKey, sessionId: string) {
  const key = keyOf(machineKey, sessionId);
  if (closed.peek(key)) return;
  const copy = readTranscript(machineKey, sessionId);
  if (copy) {
    saved.set(key, {
      value: copy.session,
      ...(copy.cursor === undefined ? {} : { cursor: copy.cursor }),
      savedAt: copy.savedAt,
      ...(copy.window === undefined ? {} : { window: copy.window }),
    });
  }
}
export function retrySession(machineKey: MachineKey, sessionId: string) {
  const entry = open.get(keyOf(machineKey, sessionId));
  if (!entry || entry.closed || entry.state.kind !== 'error' || entry.state.resyncing) return;
  nativeClient.sessions.retry(refOf(entry), 'chat');
}
export function loadOlderSession(machineKey: MachineKey, sessionId: string, limit?: number): Promise<void> {
  return nativeClient.sessions.loadOlder({ environmentId: machineKey, sessionId }, 'chat', limit);
}
export function acquireSession(machineKey: MachineKey, sessionId: string): () => void { return acquire(machineKey, sessionId, false); }
export function warmSession(machineKey: MachineKey, sessionId: string): () => void {
  const key = keyOf(machineKey, sessionId);
  return open.has(key) || closed.peek(key) ? () => {} : acquire(machineKey, sessionId, true);
}
export function followSession(machineKey: MachineKey, sessionId: string): () => void { return acquire(machineKey, sessionId, true); }
export function sessionSynced(machineKey: MachineKey, sessionId: string): boolean { return open.get(keyOf(machineKey, sessionId))?.synced ?? false; }
function acquire(
  machineKey: MachineKey,
  sessionId: string,
  transient: boolean,
  windowTurns = INITIAL_SESSION_WINDOW_TURNS,
  priority: 0 | 1 | 2 | 3 = transient ? 1 : 0,
): () => void {
  const key = keyOf(machineKey, sessionId);
  watchAppState();
  watchQueuedSends();
  let entry = open.get(key);
  if (!transient && (!entry || entry.transient)) seed(machineKey, sessionId);
  if (!entry) {
    const lease = nativeClient.sessions.acquire(
      { environmentId: machineKey, sessionId },
      { view: 'chat', retention: transient ? 'transient' : 'opened', window: { turns: windowTurns }, priority },
    );
    entry = { machineKey, sessionId, refs: 0, state: LOADING, lease, stop: () => {}, synced: false, transient, closed: false };
    open.set(key, entry);
    const created = entry;
    created.stop = lease.subscribe(() => receive(created));
    receive(created);
  } else if (!transient) {
    entry.transient = false;
    const promotion = nativeClient.sessions.acquire(refOf(entry), {
      view: 'chat',
      retention: 'opened',
      window: { turns: windowTurns },
      priority,
    });
    promotion.release();
  }
  if (!transient) closed.delete(key);
  const held = entry;
  held.refs++;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (held.closed || --held.refs > 0) return;
    held.stop(); held.lease.release(); held.closed = true;
    open.delete(key); copies.delete(key); saved.delete(key);
    changed(key);
  };
}
export function prefetchSession(machineKey: MachineKey, sessionId: string): () => void {
  const key = keyOf(machineKey, sessionId);
  if (open.has(key) || closed.peek(key)) return () => {};
  const release = acquire(machineKey, sessionId, false, PREFETCH_SESSION_WINDOW_TURNS, 3);
  let held = true;
  const done = () => {
    if (!held) return;
    held = false; stop(); release();
  };
  const stop = subscribeSession(machineKey, sessionId, () => {
    const state = sessionState(machineKey, sessionId);
    if (state.kind !== 'loading' && state.savedAt === undefined) done();
  });
  return done;
}
export function sessionState(machineKey: MachineKey, sessionId: string): SessionState {
  const key = keyOf(machineKey, sessionId);
  return open.get(key)?.state ?? closed.peek(key)?.state ?? LOADING;
}
export function subscribeSession(machineKey: MachineKey, sessionId: string, listener: () => void): () => void {
  const key = keyOf(machineKey, sessionId), set = listeners.get(key) ?? new Set();
  set.add(listener); listeners.set(key, set);
  return () => { set.delete(listener); if (!set.size && listeners.get(key) === set) listeners.delete(key); };
}
export function useSessionSelector<T>(machineKey: MachineKey, sessionId: string, selector: (state: SessionState) => T, isEqual: (a: T, b: T) => boolean = Object.is, every?: number): T {
  const key = keyOf(machineKey, sessionId);
  const memo = useRef<{ key: string; state: SessionState; selector: typeof selector; isEqual: typeof isEqual; value: T }>(undefined);
  const subscribe = useCallback((listener: () => void) => {
    if (every === undefined) return subscribeSession(machineKey, sessionId, listener);
    const gate = throttle(listener, every);
    const stop = subscribeSession(machineKey, sessionId, gate.call);
    return () => { stop(); gate.cancel(); };
  }, [machineKey, sessionId, every]);
  const getSnapshot = () => {
    const state = sessionState(machineKey, sessionId), last = memo.current;
    if (last && last.key === key && last.state === state && last.selector === selector && last.isEqual === isEqual) return last.value;
    const value = selector(state);
    memo.current = { key, state, selector, isEqual, value: last && last.key === key && isEqual(last.value, value) ? last.value : value };
    return memo.current.value;
  };
  return useSyncExternalStore(subscribe, getSnapshot);
}
export function disposeSessionStore(machine?: MachineKey) {
  dropTranscriptState(machine);
  if (machine !== undefined) {
    for (const entry of open.values()) if (entry.machineKey === machine) { entry.synced = false; entry.state = LOADING; }
    nativeClient.forgetMachine(machine);
  } else {
    resetNativeClient();
    for (const [key, entry] of open) { entry.closed = true; entry.stop(); changed(key); }
    open.clear(); copies.clear(); saved.clear();
    for (const key of [...closed.keys()]) { closed.delete(key); changed(key); }
  }
}
