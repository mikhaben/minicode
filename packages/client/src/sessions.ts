import { applySessionSync } from "@minicode/core";
import type { SubscribePriority, Subscription } from "@minicode/host";
import type { Block, HostSession, SessionSync, WireError } from "@minicode/protocol";
import type { CachedSession, ClientOptions, FeedOptions, Managed, ReadState, SessionHistoryState, SessionRef, SessionStore, SessionWindow } from "./types";

type RecordState = {
  ref: SessionRef; view: FeedOptions["view"]; state: ReadState<HostSession>; known?: HostSession; cursor?: string;
  savedAt?: number; waiting: boolean; synced: boolean; opened: boolean; refs: number;
  window?: SessionWindow; priority: SubscribePriority;
  olderCount: number; firstBlockId?: string; hasOlder: boolean; loadingOlder: boolean; olderError?: string; anchorReopened: boolean;
  historyGeneration: number;
  subscription?: Subscription; stopStatus?: () => void; listeners: Set<() => void>; cancel?: () => void; generation: number;
};
const keyOf = (ref: SessionRef, view: FeedOptions["view"]) => JSON.stringify([ref.environmentId, ref.sessionId, view]);
const loading: ReadState<HostSession> = { kind: "loading" };
const DEFAULT_HISTORY_LIMIT = 100;
const HISTORY_ANCHOR_GONE = "history_anchor_gone";

function sameValue(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let index = 0; index < a.length; index++) if (!sameValue(a[index], b[index])) return false;
    return true;
  }
  if (Array.isArray(b)) return false;
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  let leftCount = 0;
  for (const key in left) {
    if (!Object.prototype.hasOwnProperty.call(left, key) || left[key] === undefined) continue;
    leftCount++;
    if (!sameValue(left[key], right[key])) return false;
  }
  let rightCount = 0;
  for (const key in right) {
    if (!Object.prototype.hasOwnProperty.call(right, key) || right[key] === undefined) continue;
    rightCount++;
  }
  return leftCount === rightCount;
}
function sameObjectExcept(a: Record<string, unknown>, b: Record<string, unknown>, skip: string): boolean {
  let leftCount = 0;
  for (const key in a) {
    if (key === skip || !Object.prototype.hasOwnProperty.call(a, key) || a[key] === undefined) continue;
    leftCount++;
    if (!sameValue(a[key], b[key])) return false;
  }
  let rightCount = 0;
  for (const key in b) {
    if (key === skip || !Object.prototype.hasOwnProperty.call(b, key) || b[key] === undefined) continue;
    rightCount++;
  }
  return leftCount === rightCount;
}
function sameBlock(a: Block, b: Block): boolean {
  if (a === b) return true;
  if (a.role !== b.role || a.id !== b.id) return false;
  if (a.role === "assistant" && b.role === "assistant") return a.text === b.text && a.streaming === b.streaming;
  if (a.role === "reasoning" && b.role === "reasoning") {
    return a.text === b.text && a.streaming === b.streaming && sameValue(a, b);
  }
  return sameValue(a, b);
}
function share(known: HostSession | undefined, next: HostSession): HostSession {
  if (!known) return next;
  if (known === next) return known;
  const knownBlocks = known.session.blocks;
  const nextBlocks = next.session.blocks;
  let blocks = nextBlocks;
  let sameBlocks = knownBlocks === nextBlocks;
  if (!sameBlocks && knownBlocks && nextBlocks) {
    const previous = new Map<string, Block>();
    for (const block of knownBlocks) previous.set(block.id, block);
    const merged = nextBlocks.map(block => {
      const old = previous.get(block.id);
      return old && sameBlock(old, block) ? old : block;
    });
    sameBlocks = merged.length === knownBlocks.length && merged.every((block, index) => block === knownBlocks[index]);
    blocks = sameBlocks ? knownBlocks : merged;
  }
  if (
    sameBlocks
    && known.revision === next.revision
    && sameObjectExcept(known as unknown as Record<string, unknown>, next as unknown as Record<string, unknown>, "session")
    && sameObjectExcept(known.session as unknown as Record<string, unknown>, next.session as unknown as Record<string, unknown>, "blocks")
  ) return known;
  return { ...next, session: { ...next.session, blocks } };
}
function preserveOlderInDelta(known: HostSession | undefined, olderCount: number, sync: SessionSync): { sync: SessionSync; olderCount: number } {
  if (olderCount === 0 || sync.kind !== "delta" || !sync.blockIds) return { sync, olderCount };
  const knownBlocks = known?.session.blocks;
  if (!knownBlocks) return { sync, olderCount: 0 };
  const prefixLen = Math.min(olderCount, knownBlocks.length);
  const windowSet = new Set(sync.blockIds);
  const combined: string[] = [];
  for (let index = 0; index < prefixLen; index++) {
    const id = knownBlocks[index]!.id;
    if (!windowSet.has(id)) combined.push(id);
  }
  const keptOlder = combined.length;
  for (const id of sync.blockIds) combined.push(id);
  return { sync: { ...sync, blockIds: combined }, olderCount: keptOlder };
}
function sameHistory(a: SessionHistoryState | undefined, b: SessionHistoryState | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.hasOlder === b.hasOlder && a.loadingOlder === b.loadingOlder && a.firstBlockId === b.firstBlockId && a.error === b.error;
}
function historyOf(record: RecordState): SessionHistoryState | undefined {
  if (record.window === undefined && !record.hasOlder && !record.loadingOlder && record.firstBlockId === undefined && record.olderError === undefined) return undefined;
  return {
    hasOlder: record.hasOlder,
    loadingOlder: record.loadingOlder,
    ...(record.firstBlockId === undefined ? {} : { firstBlockId: record.firstBlockId }),
    ...(record.olderError === undefined ? {} : { error: record.olderError }),
  };
}
function historyField(record: RecordState): { history?: SessionHistoryState } {
  const history = historyOf(record);
  return history === undefined ? {} : { history };
}
function cachedCopy(record: RecordState): CachedSession {
  const cursor = record.waiting || record.olderCount > 0 ? undefined : record.cursor;
  const hasWindow = record.hasOlder || record.firstBlockId !== undefined;
  return {
    value: record.known!,
    ...(cursor === undefined ? {} : { cursor }),
    ...(hasWindow ? { window: { hasOlder: record.hasOlder, ...(record.firstBlockId === undefined ? {} : { firstBlockId: record.firstBlockId }) } } : {}),
  };
}
function wireErrorOf(error: unknown): WireError | undefined {
  if (!error || typeof error !== "object" || !("wire" in error)) return undefined;
  return (error as { wire?: WireError }).wire;
}

export function createSessionStore(options: ClientOptions): Managed<SessionStore> {
  const records = new Map<string, RecordState>();
  const reads = new Set<() => void>();
  let disposed = false;
  const current = (record: RecordState) => !disposed && records.get(keyOf(record.ref, record.view)) === record;
  const publish = (record: RecordState, state: ReadState<HostSession>) => {
    const prev = record.state;
    if (prev === state) return;
    if (state.kind === "live" && prev.kind === "live" && state.value === prev.value && sameHistory(state.history, prev.history)) return;
    if (state.kind === "stale" && prev.kind === "stale" && state.value === prev.value && state.cause === prev.cause && state.savedAt === prev.savedAt && sameHistory(state.history, prev.history)) return;
    record.state = state;
    record.cancel?.();
    record.cancel = options.notify(() => { for (const listener of [...record.listeners]) listener(); });
  };
  const publishCurrent = (record: RecordState) => {
    if (!record.known) return;
    if (record.state.kind === "live") {
      publish(record, { kind: "live", value: record.known, ...historyField(record) });
    } else if (record.state.kind === "stale") {
      publish(record, {
        kind: "stale",
        value: record.known,
        cause: record.state.cause,
        ...(record.state.savedAt === undefined ? {} : { savedAt: record.state.savedAt }),
        ...historyField(record),
      });
    }
  };
  const cache = (record: RecordState, promotion: "opened" | "in-place") => {
    if (record.known && !record.known.archived && record.savedAt === undefined)
      options.cache.keep(record.ref, record.view, cachedCopy(record), promotion);
  };
  const reopen = (record: RecordState) => {
    record.generation++;
    record.historyGeneration++;
    record.subscription?.close();
    record.subscription = undefined;
    record.waiting = true;
    record.cursor = undefined;
    record.loadingOlder = false;
    record.olderError = undefined;
    publish(record, record.known ? { kind: "stale", value: record.known, cause: "resync", ...historyField(record) } : loading);
    listen(record);
  };
  const listen = (record: RecordState) => {
    const generation = ++record.generation;
    const live = () => current(record) && generation === record.generation;
    const receive = (sync: SessionSync, cursor: string) => {
      if (!live() || (record.waiting && sync.kind !== "snapshot")) return;
      const adjusted = preserveOlderInDelta(record.known, record.olderCount, sync);
      const result = applySessionSync(record.known, adjusted.sync);
      if (result.kind === "resubscribe") {
        record.waiting = true;
        record.cursor = undefined;
        record.historyGeneration++;
        record.loadingOlder = false;
        publish(record, record.known ? { kind: "stale", value: record.known, cause: "resync", ...historyField(record) } : loading);
        record.subscription?.restart();
        return;
      }
      if (sync.kind === "snapshot") {
        record.historyGeneration++;
        record.olderCount = 0;
        record.hasOlder = !!sync.window?.hasOlder;
        record.firstBlockId = sync.window?.firstBlockId ?? undefined;
        record.loadingOlder = false;
        record.olderError = undefined;
      } else {
        record.olderCount = adjusted.olderCount;
      }
      let next = sync.kind === "snapshot" ? share(record.known, result.next) : result.next;
      const before = record.known?.session.blocks, blocks = next.session.blocks;
      if (blocks && before && blocks !== before && blocks.length === before.length && blocks.every((block, index) => block === before[index]))
        next = { ...next, session: { ...next.session, blocks: before } };
      record.known = next;
      record.cursor = cursor;
      record.waiting = false;
      record.synced = true;
      record.savedAt = undefined;
      if (record.known.archived) options.cache.forget(record.ref);
      else cache(record, "in-place");
      publish(record, { kind: "live", value: record.known, ...historyField(record) });
    };
    const subscription = options.machines.subscribe(
      "session",
      {
        sessionId: record.ref.sessionId,
        ...(record.view === "chat" ? { view: "chat" as const } : {}),
        ...(record.window ? { window: record.window } : {}),
      },
      {
        snapshot: receive, event: receive,
        end(reason, cursor) {
          if (!live()) return;
          if (reason === "unsubscribed") return;
          if (reason === "not_found") {
            options.cache.forget(record.ref);
            for (const other of [...records.values()]) if (other.ref.environmentId === record.ref.environmentId && other.ref.sessionId === record.ref.sessionId) {
              other.generation++;
              other.historyGeneration++;
              other.stopStatus?.(); other.subscription?.close();
              other.known = undefined;
              other.cursor = undefined;
              publish(other, { kind: "missing" });
              records.delete(keyOf(other.ref, other.view));
            }
            return;
          }
          if (cursor !== undefined && !record.waiting) record.cursor = cursor;
          if (reason === "environment_offline") {
            if (record.state.kind === "stale" && record.state.cause === "saved") return;
            publish(record, record.known ? { kind: "stale", value: record.known, cause: "offline", ...historyField(record) } : { kind: "error", message: reason });
          } else {
            publish(record, { kind: "error", message: reason, previous: record.known });
          }
        },
      },
      record.ref.environmentId,
      {
        first: record.priority <= 1,
        priority: record.priority,
        cursor: record.waiting ? undefined : record.cursor,
        resumeCursor: () => record.waiting ? undefined : record.cursor,
      },
    );
    if (!live()) subscription.close();
    else record.subscription = subscription;
  };
  /** A cached copy until its feed answers: a persisted one is saved, a kept one is being refreshed unless its machine is not connected. */
  const restored = (ref: SessionRef, saved: CachedSession, record: RecordState): ReadState<HostSession> => ({
    kind: "stale",
    value: saved.value,
    savedAt: saved.savedAt,
    cause: saved.savedAt !== undefined ? "saved" : options.machines.status(ref.environmentId)?.kind === "open" ? "resync" : "offline",
    ...historyField(record),
  });
  const acquire: SessionStore["acquire"] = (ref, config) => {
    if (disposed) throw new Error("Client source is disposed");
    const key = keyOf(ref, config.view);
    let record = records.get(key);
    if (!record) {
      const saved = options.cache.read(ref, config.view);
      const priority: SubscribePriority = config.priority ?? (config.retention === "opened" ? 0 : 1);
      record = {
        ref: { ...ref },
        view: config.view,
        known: saved?.value,
        cursor: saved?.cursor,
        savedAt: saved?.savedAt,
        state: loading,
        waiting: !saved?.cursor,
        synced: false,
        opened: config.retention === "opened",
        refs: 0,
        ...(config.window ? { window: config.window } : {}),
        priority,
        olderCount: 0,
        hasOlder: saved?.window?.hasOlder ?? false,
        ...(saved?.window?.firstBlockId === undefined ? {} : { firstBlockId: saved.window.firstBlockId }),
        loadingOlder: false,
        anchorReopened: false,
        historyGeneration: 0,
        listeners: new Set(),
        generation: 0,
      };
      if (saved) record.state = restored(ref, saved, record);
      records.set(key, record);
      const active = record;
      active.stopStatus = options.machines.subscribeStatus(ref.environmentId, status => {
        if (!current(active) || !active.known) return;
        const state = active.state;
        if (state.kind !== "live" && (state.kind !== "stale" || state.cause === "saved")) return;
        const cause = status.kind === "open" ? "resync" : "offline";
        if (state.kind === "live" ? status.kind === "open" : state.cause === cause) return;
        publish(active, { kind: "stale", value: active.known, cause, ...historyField(active) });
      });
      listen(record);
    } else if (config.retention === "opened") {
      record.opened = true;
      record.priority = Math.min(record.priority, config.priority ?? 0) as SubscribePriority;
      if (!record.known) {
        const saved = options.cache.read(ref, config.view);
        if (saved) {
          record.known = saved.value;
          record.savedAt = saved.savedAt;
          if (saved.window) {
            record.hasOlder = saved.window.hasOlder;
            record.firstBlockId = saved.window.firstBlockId;
          }
          publish(record, restored(ref, saved, record));
        }
      }
    }
    const held = record;
    held.refs++;
    let released = false;
    const listeners = new Set<() => void>();
    return {
      getSnapshot: () => held.state,
      subscribe(fn) {
        if (released || disposed) return () => {};
        listeners.add(fn); held.listeners.add(fn);
        return () => { listeners.delete(fn); held.listeners.delete(fn); };
      },
      release() {
        if (released) return;
        released = true;
        for (const listener of listeners) held.listeners.delete(listener);
        listeners.clear();
        if (--held.refs || !current(held)) return;
        held.generation++;
        held.historyGeneration++;
        held.stopStatus?.(); held.subscription?.close(); held.cancel?.();
        cache(held, held.opened ? "opened" : "in-place");
        records.delete(key);
      },
    };
  };
  const read: SessionStore["read"] = (ref, view, signal) => new Promise((resolve, reject) => {
    if (disposed || signal.aborted) { reject(new Error("Session read aborted")); return; }
    const record = records.get(keyOf(ref, view));
    const base: CachedSession | undefined = record?.synced && !record.waiting && record.known ? { value: record.known, cursor: record.cursor } : options.cache.read(ref, view);
    let done = false, waiting = false;
    let subscription: Subscription | undefined;
    const abort = () => finish(null, new Error("Session read aborted"));
    const finish = (value: HostSession | null, error?: Error) => {
      if (done) return;
      done = true; subscription?.close(); signal.removeEventListener("abort", abort); reads.delete(abort);
      if (error) reject(error); else resolve(value);
    };
    const receive = (sync: SessionSync, cursor: string) => {
      if (done || disposed || (waiting && sync.kind !== "snapshot")) return;
      const result = applySessionSync(base?.value, sync);
      if (result.kind === "resubscribe") { waiting = true; subscription?.restart(); return; }
      if (!records.has(keyOf(ref, view))) options.cache.keep(ref, view, { value: result.next, cursor }, "opened");
      finish(result.next);
    };
    reads.add(abort); signal.addEventListener("abort", abort, { once: true });
    subscription = options.machines.subscribe("session", { sessionId: ref.sessionId, ...(view === "chat" ? { view: "chat" as const } : {}) }, {
      snapshot: receive, event: receive,
      end(reason) { if (reason === "not_found") finish(null); else if (reason !== "unsubscribed") finish(null, new Error(`Backend session: ${reason}`)); },
    }, ref.environmentId, { first: true, priority: 0, cursor: base?.cursor, resumeCursor: () => waiting ? undefined : base?.cursor });
    if (done) subscription.close();
  });
  const retry: SessionStore["retry"] = (ref, view) => {
    const record = records.get(keyOf(ref, view));
    if (!record || disposed) return;
    reopen(record);
  };
  const loadOlder: SessionStore["loadOlder"] = async (ref, view, limit = DEFAULT_HISTORY_LIMIT) => {
    if (disposed) return;
    const record = records.get(keyOf(ref, view));
    if (!record || !record.hasOlder || record.loadingOlder || !record.firstBlockId || !record.known) return;
    const before = record.firstBlockId;
    const generation = record.generation;
    const historyGeneration = record.historyGeneration;
    const live = () => current(record) && record.generation === generation && record.historyGeneration === historyGeneration;
    record.loadingOlder = true;
    record.olderError = undefined;
    publishCurrent(record);
    try {
      const result = await options.host.call("sessions.history", { sessionId: ref.sessionId, before, limit, view }, { env: ref.environmentId });
      if (!live() || !record.known) return;
      const existingBlocks = record.known.session.blocks ?? [];
      const seen = new Set(existingBlocks.map(block => block.id));
      const prepended: Block[] = [];
      for (const block of result.blocks) {
        if (seen.has(block.id)) continue;
        seen.add(block.id);
        prepended.push(block);
      }
      record.olderCount += prepended.length;
      record.firstBlockId = result.before ?? undefined;
      record.hasOlder = result.before != null;
      record.loadingOlder = false;
      record.olderError = undefined;
      record.anchorReopened = false;
      if (prepended.length > 0) {
        record.known = {
          ...record.known,
          session: {
            ...record.known.session,
            blocks: [...prepended, ...existingBlocks],
          },
        };
        if (!record.known.archived) cache(record, "in-place");
      }
      publishCurrent(record);
    } catch (error) {
      if (!live()) return;
      record.loadingOlder = false;
      const wire = wireErrorOf(error);
      if (wire?.reason === HISTORY_ANCHOR_GONE) {
        if (!record.anchorReopened) {
          record.anchorReopened = true;
          reopen(record);
        } else {
          record.anchorReopened = false;
          record.window = undefined;
          record.hasOlder = false;
          record.firstBlockId = undefined;
          record.olderCount = 0;
          reopen(record);
        }
        return;
      }
      record.olderError = error instanceof Error ? error.message : String(error);
      publishCurrent(record);
    }
  };
  return {
    acquire, read, retry, loadOlder,
    openedCopies: view => [...records.values()].flatMap(record => record.view === view && record.opened && record.synced && !record.waiting && record.known && !record.known.archived && record.savedAt === undefined
      ? [{ ref: { ...record.ref }, copy: cachedCopy(record) }] : []),
    forgetMachine(environmentId) {
      options.cache.forgetMachine(environmentId);
      for (const record of records.values()) if (record.ref.environmentId === environmentId) {
        record.generation++; record.historyGeneration++; record.subscription?.close();
        record.known = undefined; record.cursor = undefined; record.savedAt = undefined; record.synced = false; record.waiting = true;
        record.olderCount = 0; record.hasOlder = false; record.firstBlockId = undefined; record.loadingOlder = false; record.olderError = undefined; record.anchorReopened = false;
        publish(record, loading); listen(record);
      }
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      for (const record of records.values()) { record.generation++; record.historyGeneration++; record.stopStatus?.(); record.subscription?.close(); record.cancel?.(); record.listeners.clear(); }
      records.clear();
      for (const abort of [...reads]) abort();
    },
  };
}
