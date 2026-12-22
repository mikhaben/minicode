import type { CachedSession, Lease, ReadState, SessionCache } from '@minicode/client';
import type { HostSession } from '@minicode/protocol';
import type { LoadState } from '../app/types';
import type { MachineKey } from './machines';
import { Lru } from './storeKit';
import { queueTranscript } from './transcriptCache';
/** Five closed chats fit a few MB: the stress transcript is about 0.7 MB (perf.md P7, D46). */
export const CLOSED_SESSIONS = 5;
export type SessionHistoryState = { hasOlder: boolean; loadingOlder: boolean; firstBlockId?: string; error?: string };
export type SessionState = LoadState<HostSession> & { resyncing?: boolean; savedAt?: number; offline?: true; gone?: true; reason?: string; history?: SessionHistoryState };
export type Entry = {
  machineKey: MachineKey; sessionId: string; refs: number; state: SessionState;
  lease: Lease<ReadState<HostSession>>; stop: () => void; synced: boolean; transient: boolean; closed: boolean;
};
type Closed = { copy: CachedSession; state: SessionState };
export const LOADING: SessionState = { kind: 'loading' };
export const open = new Map<string, Entry>();
export const closed = new Lru<string, Closed>(CLOSED_SESSIONS);
export const copies = new Map<string, CachedSession>();
export const saved = new Map<string, CachedSession>();

export function keyOf(machineKey: MachineKey, sessionId: string) { return `${machineKey}\n${sessionId}`; }
export const nativeSessionCache: SessionCache = {
  read: ref => closed.peek(keyOf(ref.environmentId, ref.sessionId))?.copy ?? saved.get(keyOf(ref.environmentId, ref.sessionId)),
  keep(ref, _view, copy, promotion) {
    const key = keyOf(ref.environmentId, ref.sessionId);
    copies.set(key, copy);
    const history: SessionHistoryState | undefined = copy.window
      ? { hasOlder: copy.window.hasOlder, loadingOlder: false, ...(copy.window.firstBlockId === undefined ? {} : { firstBlockId: copy.window.firstBlockId }) }
      : undefined;
    const kept: Closed = { copy, state: { kind: 'ready', data: copy.value, ...(history === undefined ? {} : { history }) } };
    if (promotion === 'opened') {
      closed.set(key, kept);
      const entry = open.get(key);
      if (entry?.synced && !entry.transient && entry.state.kind === 'ready') {
        queueTranscript(ref.environmentId, {
          session: copy.value,
          ...(copy.cursor === undefined ? {} : { cursor: copy.cursor }),
          ...(copy.window === undefined ? {} : { window: copy.window }),
        });
      }
    } else closed.replace(key, kept);
  },
  forget(ref) {
    const key = keyOf(ref.environmentId, ref.sessionId);
    closed.delete(key); copies.delete(key); saved.delete(key);
  },
  forgetMachine(env) {
    for (const key of [...closed.keys()]) if (key.startsWith(`${env}\n`)) closed.delete(key);
    for (const map of [copies, saved]) for (const key of map.keys()) if (key.startsWith(`${env}\n`)) map.delete(key);
  },
};
