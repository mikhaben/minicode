import { applySessionSync } from "@minicode/core";
import type { Subscription } from "@minicode/host";
import type { HostSession, SessionSync } from "@minicode/protocol";
import type { CachedSession, ClientOptions, FeedOptions, Managed, ReadState, SessionRef, SessionStore } from "./types";

type RecordState = {
  ref: SessionRef; view: FeedOptions["view"]; state: ReadState<HostSession>; known?: HostSession; cursor?: string;
  savedAt?: number; waiting: boolean; synced: boolean; opened: boolean; refs: number;
  subscription?: Subscription; stopStatus?: () => void; listeners: Set<() => void>; cancel?: () => void; generation: number;
};
const keyOf = (ref: SessionRef, view: FeedOptions["view"]) => JSON.stringify([ref.environmentId, ref.sessionId, view]);
const loading: ReadState<HostSession> = { kind: "loading" };

function equal(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  const keys = Object.keys(left).filter(key => left[key] !== undefined);
  return keys.length === Object.keys(right).filter(key => right[key] !== undefined).length && keys.every(key => equal(left[key], right[key]));
}
function share(known: HostSession | undefined, next: HostSession): HostSession {
  if (!known) return next;
  if (equal(known, next)) return known;
  const previous = new Map((known.session.blocks ?? []).map(block => [block.id, block]));
  const blocks = next.session.blocks?.map(block => {
    const old = previous.get(block.id);
    return old && equal(old, block) ? old : block;
  });
  const same = blocks && known.session.blocks && blocks.length === known.session.blocks.length && blocks.every((block, index) => block === known.session.blocks![index]);
  return { ...next, session: { ...next.session, blocks: same ? known.session.blocks : blocks } };
}

export function createSessionStore(options: ClientOptions): Managed<SessionStore> {
  const records = new Map<string, RecordState>();
  const reads = new Set<() => void>();
  let disposed = false;
  const current = (record: RecordState) => !disposed && records.get(keyOf(record.ref, record.view)) === record;
  const publish = (record: RecordState, state: ReadState<HostSession>) => {
    if (record.state === state || (state.kind === "live" && record.state.kind === "live" && state.value === record.state.value)) return;
    record.state = state;
    record.cancel?.();
    record.cancel = options.notify(() => { for (const listener of [...record.listeners]) listener(); });
  };
  const cache = (record: RecordState, promotion: "opened" | "in-place") => {
    if (record.known && !record.known.archived && record.savedAt === undefined)
      options.cache.keep(record.ref, record.view, { value: record.known, cursor: record.waiting ? undefined : record.cursor }, promotion);
  };
  const listen = (record: RecordState) => {
    const generation = ++record.generation;
    const live = () => current(record) && generation === record.generation;
    const receive = (sync: SessionSync, cursor: string) => {
      if (!live() || (record.waiting && sync.kind !== "snapshot")) return;
      const result = applySessionSync(record.known, sync);
      if (result.kind === "resubscribe") {
        record.waiting = true;
        record.cursor = undefined;
        publish(record, record.known ? { kind: "stale", value: record.known, cause: "resync" } : loading);
        record.subscription?.restart();
        return;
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
      publish(record, { kind: "live", value: record.known });
    };
    const subscription = options.machines.subscribe("session", { sessionId: record.ref.sessionId, ...(record.view === "chat" ? { view: "chat" as const } : {}) }, {
      snapshot: receive, event: receive,
      end(reason, cursor) {
        if (!live()) return;
        if (reason === "unsubscribed") return;
        if (reason === "not_found") {
          options.cache.forget(record.ref);
          for (const other of [...records.values()]) if (other.ref.environmentId === record.ref.environmentId && other.ref.sessionId === record.ref.sessionId) {
            other.generation++;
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
          publish(record, record.known ? { kind: "stale", value: record.known, cause: "offline" } : { kind: "error", message: reason });
        } else {
          publish(record, { kind: "error", message: reason, previous: record.known });
        }
      },
    }, record.ref.environmentId, { first: true, cursor: record.waiting ? undefined : record.cursor, resumeCursor: () => record.waiting ? undefined : record.cursor });
    if (!live()) subscription.close();
    else record.subscription = subscription;
  };
  /** A cached copy until its feed answers: a persisted one is saved, a kept one is being refreshed unless its machine is not connected. */
  const restored = (ref: SessionRef, saved: CachedSession): ReadState<HostSession> => ({ kind: "stale", value: saved.value, savedAt: saved.savedAt,
    cause: saved.savedAt !== undefined ? "saved" : options.machines.status(ref.environmentId)?.kind === "open" ? "resync" : "offline" });
  const acquire: SessionStore["acquire"] = (ref, config) => {
    if (disposed) throw new Error("Client source is disposed");
    const key = keyOf(ref, config.view);
    let record = records.get(key);
    if (!record) {
      const saved = options.cache.read(ref, config.view);
      record = { ref: { ...ref }, view: config.view, known: saved?.value, cursor: saved?.cursor, savedAt: saved?.savedAt,
        state: saved ? restored(ref, saved) : loading,
        waiting: !saved?.cursor, synced: false, opened: config.retention === "opened", refs: 0, listeners: new Set(), generation: 0 };
      records.set(key, record);
      const active = record;
      active.stopStatus = options.machines.subscribeStatus(ref.environmentId, status => {
        if (!current(active) || !active.known) return;
        const state = active.state;
        if (state.kind !== "live" && (state.kind !== "stale" || state.cause === "saved")) return;
        const cause = status.kind === "open" ? "resync" : "offline";
        if (state.kind === "live" ? status.kind === "open" : state.cause === cause) return;
        publish(active, { kind: "stale", value: active.known, cause });
      });
      listen(record);
    } else if (config.retention === "opened") {
      record.opened = true;
      if (!record.known) {
        const saved = options.cache.read(ref, config.view);
        if (saved) {
          record.known = saved.value;
          record.savedAt = saved.savedAt;
          publish(record, restored(ref, saved));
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
    }, ref.environmentId, { first: true, cursor: base?.cursor, resumeCursor: () => waiting ? undefined : base?.cursor });
    if (done) subscription.close();
  });
  const retry: SessionStore["retry"] = (ref, view) => {
    const record = records.get(keyOf(ref, view));
    if (!record || disposed) return;
    record.generation++; record.subscription?.close();
    record.waiting = true; record.cursor = undefined;
    publish(record, record.known ? { kind: "stale", value: record.known, cause: "resync" } : loading);
    listen(record);
  };
  return {
    acquire, read, retry,
    openedCopies: view => [...records.values()].flatMap(record => record.view === view && record.opened && record.synced && !record.waiting && record.known && !record.known.archived && record.savedAt === undefined
      ? [{ ref: { ...record.ref }, copy: { value: record.known, ...(record.cursor === undefined ? {} : { cursor: record.cursor }) } }] : []),
    forgetMachine(environmentId) {
      options.cache.forgetMachine(environmentId);
      for (const record of records.values()) if (record.ref.environmentId === environmentId) {
        record.generation++; record.subscription?.close();
        record.known = undefined; record.cursor = undefined; record.savedAt = undefined; record.synced = false; record.waiting = true;
        publish(record, loading); listen(record);
      }
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      for (const record of records.values()) { record.generation++; record.stopStatus?.(); record.subscription?.close(); record.cancel?.(); record.listeners.clear(); }
      records.clear();
      for (const abort of [...reads]) abort();
    },
  };
}
