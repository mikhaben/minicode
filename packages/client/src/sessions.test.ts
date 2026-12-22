import { expect, it, vi } from "vitest";
import type { HostDataSource, HostStatus, SubscriptionHandlers } from "@minicode/host";
import type { Block, HostSession } from "@minicode/protocol";
import { createSessionStore } from "./sessions";
import type { RecoveringOptions } from "./subscriptions";
import type { CachedSession, ClientOptions, FeedOptions, SessionRef } from "./types";

function fixture(machine: HostStatus["kind"] = "connecting", call?: HostDataSource["call"]) {
  const opened: { params: unknown; handlers: SubscriptionHandlers<"session">; cursor?: string; config?: RecoveringOptions; close: ReturnType<typeof vi.fn>; restart: ReturnType<typeof vi.fn> }[] = [];
  const saved = new Map<string, CachedSession>();
  const key = (ref: SessionRef, view: FeedOptions["view"]) => JSON.stringify([ref.environmentId, ref.sessionId, view]);
  const options: ClientOptions = {
    host: { call: call ?? (vi.fn() as unknown as HostDataSource["call"]) } as HostDataSource,
    machines: {
      status: () => ({ kind: machine }) as HostStatus, subscribeStatus: () => () => {},
      subscribe: ((_topic, params, handlers, _env, opts) => {
        const entry = { params, handlers: handlers as SubscriptionHandlers<"session">, cursor: opts?.cursor, config: opts, close: vi.fn(), restart: vi.fn() };
        opened.push(entry);
        return { close: entry.close, restart: entry.restart, input() {} };
      }) as ClientOptions["machines"]["subscribe"],
    },
    cache: {
      read: (ref, view) => saved.get(key(ref, view)),
      keep: (ref, view, copy) => { saved.set(key(ref, view), copy); },
      forget: ref => { for (const view of ["full", "chat"] as const) saved.delete(key(ref, view)); },
      forgetMachine() { saved.clear(); },
    },
    notify: run => { run(); return () => {}; },
  };
  return { opened, options, store: createSessionStore(options) };
}
const ref = { environmentId: "a", sessionId: "same" };
const value = (text: string, revision = 1): HostSession => ({ projectId: "p", revision, createdAt: 0, updatedAt: 0, status: "idle", session: { id: "same", cwd: "/repo", harness: "claude", model: "model", blocks: [{ id: "reply", role: "assistant", text }] } } as HostSession);

it("shares only equal machine/session/view leases and releases each view independently", () => {
  const f = fixture();
  const full = f.store.acquire(ref, { view: "full", retention: "opened" });
  const second = f.store.acquire(ref, { view: "full", retention: "transient" });
  const chat = f.store.acquire(ref, { view: "chat", retention: "opened" });
  expect(f.opened.map(entry => entry.params)).toEqual([{ sessionId: "same" }, { sessionId: "same", view: "chat" }]);
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: value("full tool output") }, "full:1");
  f.opened[1].handlers.snapshot({ kind: "snapshot", value: value("chat") }, "chat:1");
  expect(full.getSnapshot()).toMatchObject({ kind: "live", value: value("full tool output") });
  expect(chat.getSnapshot()).toMatchObject({ kind: "live", value: value("chat") });
  full.release(); full.release();
  expect(f.opened[0].close).not.toHaveBeenCalled();
  second.release();
  expect(f.opened[0].close).toHaveBeenCalledOnce();
  expect(f.opened[1].close).not.toHaveBeenCalled();
  chat.release();
});

it("disposes the old source without late callbacks changing a new equal-ID source or released listeners", () => {
  const old = fixture(), next = fixture();
  const lease = old.store.acquire(ref, { view: "chat", retention: "opened" });
  const notified = vi.fn();
  lease.subscribe(notified);
  old.store.dispose();
  const current = next.store.acquire(ref, { view: "chat", retention: "opened" });
  next.opened[0].handlers.snapshot({ kind: "snapshot", value: value("new") }, "new:1");
  old.opened[0].handlers.snapshot({ kind: "snapshot", value: value("old") }, "old:1");
  expect(current.getSnapshot()).toMatchObject({ kind: "live", value: value("new") });
  expect(notified).not.toHaveBeenCalled();
  expect(old.opened[0].close).toHaveBeenCalledOnce();
  current.release();
});

it("drops its resume cursor after a bad base, ignores interim deltas, and shares equal snapshots", () => {
  const f = fixture();
  const lease = f.store.acquire(ref, { view: "chat", retention: "opened" });
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: value("same") }, "c1");
  const known = lease.getSnapshot();
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: value("same") }, "c1");
  expect(lease.getSnapshot()).toBe(known);
  f.opened[0].handlers.event({ kind: "delta", base: 99, value: value("bad", 2), blocks: [] }, "bad");
  f.opened[0].handlers.event({ kind: "delta", base: 1, value: value("interim", 2), blocks: [] }, "interim");
  expect(f.opened[0].restart).toHaveBeenCalledOnce();
  expect(lease.getSnapshot()).toMatchObject({ kind: "stale", cause: "resync", value: value("same") });
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: value("fresh", 3) }, "c3");
  expect(lease.getSnapshot()).toMatchObject({ kind: "live", value: value("fresh", 3) });
  lease.release();
});

// Owner report (MiniBot): reopening a run flashed the offline banner. Defects: a copy kept from an earlier open reads as
// offline while its machine is connected, a persisted copy stops reading as saved, or a copy restored while the machine
// is not connected stops reading as offline.
it("restores a kept copy as a refresh on a connected machine, as offline on one that isn't, and a persisted copy as saved", () => {
  const kept = (machine: HostStatus["kind"], copy: CachedSession) => { const f = fixture(machine); f.options.cache.keep(ref, "chat", copy, "opened"); return f; };
  const open = kept("open", { value: value("kept"), cursor: "c1" });
  expect(open.store.acquire(ref, { view: "chat", retention: "opened" }).getSnapshot()).toMatchObject({ kind: "stale", cause: "resync", value: value("kept") });
  const away = kept("reconnecting", { value: value("kept"), cursor: "c1" });
  expect(away.store.acquire(ref, { view: "chat", retention: "opened" }).getSnapshot()).toMatchObject({ kind: "stale", cause: "offline", value: value("kept") });
  const saved = kept("open", { value: value("saved"), savedAt: 5 });
  expect(saved.store.acquire(ref, { view: "chat", retention: "opened" }).getSnapshot()).toMatchObject({ kind: "stale", cause: "saved", savedAt: 5 });
  // A transient follow that has not loaded yet picks the kept copy up when the conversation opens.
  const late = fixture("open");
  const follow = late.store.acquire(ref, { view: "chat", retention: "transient" });
  late.options.cache.keep(ref, "chat", { value: value("kept"), cursor: "c1" }, "opened");
  late.store.acquire(ref, { view: "chat", retention: "opened" });
  expect(follow.getSnapshot()).toMatchObject({ kind: "stale", cause: "resync", value: value("kept") });
});

it("lists the synced copies of opened conversations to save, never a transient follow, a resyncing one or a saved copy", () => {
  const f = fixture("open");
  const other = { environmentId: "a", sessionId: "other" }, saved = { environmentId: "a", sessionId: "saved" };
  const opened = f.store.acquire(ref, { view: "chat", retention: "opened" });
  const follow = f.store.acquire(other, { view: "chat", retention: "transient" });
  f.options.cache.keep(saved, "chat", { value: value("on disk"), savedAt: 3 }, "opened");
  const restored = f.store.acquire(saved, { view: "chat", retention: "opened" });
  expect(f.store.openedCopies("chat")).toEqual([]);
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: value("read") }, "c1");
  f.opened[1].handlers.snapshot({ kind: "snapshot", value: { ...value("followed"), session: { ...value("followed").session, id: "other" } } }, "o1");
  expect(f.store.openedCopies("chat")).toEqual([{ ref, copy: { value: value("read"), cursor: "c1" } }]);
  expect(f.store.openedCopies("full")).toEqual([]);
  f.opened[0].handlers.event({ kind: "delta", base: 99, value: value("bad", 2), blocks: [] }, "bad");
  expect(f.store.openedCopies("chat")).toEqual([]);
  opened.release(); follow.release(); restored.release();
});

const block = (id: string, text: string): Block => ({ id, role: "assistant", text });
const sessionWith = (blocks: Block[], revision = 1): HostSession => ({
  projectId: "p", revision, createdAt: 0, updatedAt: revision, status: "idle",
  session: { id: "same", cwd: "/repo", harness: "claude", model: "model", blocks },
} as HostSession);

it("opens windowed sessions with priority, preserves window metadata in cache, loads older blocks, and keeps them across live deltas", async () => {
  const calls: Array<{ method: string; params: unknown; options: unknown }> = [];
  let resolveHistory!: (result: { blocks: Block[]; before?: string | null }) => void;
  const f = fixture("open", ((method: string, params: unknown, options: unknown) => {
    calls.push({ method, params, options });
    return new Promise(resolve => { resolveHistory = resolve; });
  }) as HostDataSource["call"]);
  const lease = f.store.acquire(ref, { view: "chat", retention: "opened", window: { turns: 20 } });
  expect(f.opened[0].params).toEqual({ sessionId: "same", view: "chat", window: { turns: 20 } });
  expect(f.opened[0].config).toMatchObject({ priority: 0 });
  const follow = f.store.acquire({ environmentId: "a", sessionId: "bg" }, { view: "chat", retention: "transient" });
  expect(f.opened[1].config).toMatchObject({ priority: 1 });
  follow.release();

  f.opened[0].handlers.snapshot({ kind: "snapshot", value: sessionWith([block("b3", "three"), block("b4", "four")], 1), window: { hasOlder: true, firstBlockId: "b3" } }, "c1");
  expect(lease.getSnapshot()).toMatchObject({
    kind: "live",
    history: { hasOlder: true, loadingOlder: false, firstBlockId: "b3" },
  });
  expect(f.options.cache.read(ref, "chat")).toMatchObject({ cursor: "c1", window: { hasOlder: true, firstBlockId: "b3" } });

  const loading = f.store.loadOlder(ref, "chat", 50);
  expect(lease.getSnapshot()).toMatchObject({ kind: "live", history: { hasOlder: true, loadingOlder: true, firstBlockId: "b3" } });
  expect(calls).toEqual([{ method: "sessions.history", params: { sessionId: "same", before: "b3", limit: 50, view: "chat" }, options: { env: "a" } }]);
  resolveHistory({ blocks: [block("b1", "one"), block("b2", "two"), block("b3", "dup")], before: "b1" });
  await loading;
  const afterLoad = lease.getSnapshot();
  expect(afterLoad).toMatchObject({ kind: "live", history: { hasOlder: true, loadingOlder: false, firstBlockId: "b1" } });
  if (afterLoad.kind !== "live") throw new Error("expected live");
  expect(afterLoad.value.session.blocks?.map(item => item.id)).toEqual(["b1", "b2", "b3", "b4"]);

  f.opened[0].handlers.event({
    kind: "delta",
    base: 1,
    value: sessionWith([], 2),
    blockIds: ["b3", "b4", "b5"],
    blocks: [block("b5", "five")],
  }, "c2");
  const afterDelta = lease.getSnapshot();
  if (afterDelta.kind !== "live") throw new Error("expected live");
  expect(afterDelta.value.session.blocks?.map(item => item.id)).toEqual(["b1", "b2", "b3", "b4", "b5"]);
  lease.release();

  const restoredLease = f.store.acquire(ref, { view: "chat", retention: "opened", window: { turns: 20 } });
  expect(restoredLease.getSnapshot()).toMatchObject({
    kind: "stale",
    history: { hasOlder: true, loadingOlder: false, firstBlockId: "b1" },
  });
  restoredLease.release();
});

it("recovers from history_anchor_gone by reopening windowed once and falling back to unwindowed if it recurs", async () => {
  const anchorGone = Object.assign(new Error("Anchor gone"), { wire: { code: "bad_request", reason: "history_anchor_gone", message: "Anchor gone", retryable: false, uncertain: false } });
  const f = fixture("open", (async () => { throw anchorGone; }) as unknown as HostDataSource["call"]);
  const lease = f.store.acquire(ref, { view: "chat", retention: "opened", window: { turns: 20 } });
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: sessionWith([block("b3", "three")], 1), window: { hasOlder: true, firstBlockId: "b3" } }, "c1");
  await f.store.loadOlder(ref, "chat");
  expect(f.opened).toHaveLength(2);
  expect(f.opened[1].params).toEqual({ sessionId: "same", view: "chat", window: { turns: 20 } });
  f.opened[1].handlers.snapshot({ kind: "snapshot", value: sessionWith([block("b4", "four")], 2), window: { hasOlder: true, firstBlockId: "b4" } }, "c2");
  await f.store.loadOlder(ref, "chat");
  expect(f.opened).toHaveLength(3);
  expect(f.opened[2].params).toEqual({ sessionId: "same", view: "chat" });
  lease.release();
});

it("reuses unchanged block references across revision snapshots without requiring identical revisions", () => {
  const f = fixture("open");
  const lease = f.store.acquire(ref, { view: "chat", retention: "opened" });
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: sessionWith([block("b1", "kept"), block("b2", "old")], 1) }, "c1");
  const first = lease.getSnapshot();
  if (first.kind !== "live") throw new Error("expected live");
  f.opened[0].handlers.snapshot({ kind: "snapshot", value: sessionWith([block("b1", "kept"), block("b2", "updated")], 2) }, "c2");
  const second = lease.getSnapshot();
  if (second.kind !== "live") throw new Error("expected live");
  expect(second.value.session.blocks?.[0]).toBe(first.value.session.blocks?.[0]);
  expect(second.value.session.blocks?.[1]).not.toBe(first.value.session.blocks?.[1]);
  lease.release();
});
