import { expect, it, vi } from "vitest";
import type { SubscriptionHandlers } from "@minicode/host";
import type { HostModelCatalog } from "@minicode/protocol";
import { createModelCatalogStore } from "./modelCatalog";
import type { MachineSubscribe } from "./environments";

function fixture() {
  const catalog: HostModelCatalog = { models: { claude: [{ id: "claude:live", harness: "claude", name: "Live" }] }, errors: {} };
  const order: string[] = [];
  const read = vi.fn(async (_env: string | undefined, _project: string | undefined, _harness: string) => { order.push("read"); return catalog; });
  const store = createModelCatalogStore(read);
  const handlers = new Map<string, SubscriptionHandlers<"models.changed">>();
  const connections = new Map<string, (online: boolean) => void>();
  const closed = vi.fn();
  const subscribe: MachineSubscribe = (topic, _params, next, env) => {
    expect(topic).toBe("models.changed"); order.push("subscribe");
    handlers.set(env ?? "", next as SubscriptionHandlers<"models.changed">);
    return { close: closed, restart() {}, input() {} };
  };
  const attach = (env?: string) => {
    store.attach(env, subscribe, changed => { connections.set(env ?? "", changed); changed(true); return () => connections.delete(env ?? ""); });
  };
  const snapshot = (env = "", harnesses = ["claude"]) => handlers.get(env)!.snapshot({ harnesses }, "0");
  const event = (harnesses: string[], env = "") => handlers.get(env)!.event({ harnesses }, "1");
  return { store, read, catalog, order, handlers, connections, closed, attach, snapshot, event };
}

it("subscribes before reading and reads each scope once, retaining it after every observer releases", async () => {
  const f = fixture(); f.attach();
  const scope = f.store.scope(undefined, "project");
  const release = scope.subscribe(() => {});
  const loading = scope.load();
  expect(f.read).not.toHaveBeenCalled();
  f.snapshot(); await loading;
  release(); await scope.load();
  expect(f.order).toEqual(["subscribe", "read", "read", "read", "read", "read"]);
  expect(f.store.scope(undefined, "project")).toBe(scope);
  expect(scope.getSnapshot().catalog.models.claude).toEqual(f.catalog.models.claude);
  await f.store.scope(undefined, "other").load();
  expect(f.read.mock.calls.map(([, project]) => project)).toEqual([...Array(5).fill("project"), ...Array(5).fill("other")]);
});

it("invalidates only named harnesses in every retained project on that machine", async () => {
  const f = fixture(); f.attach(); f.attach("peer"); f.snapshot(); f.snapshot("peer");
  const local = f.store.scope(undefined, "same");
  const other = f.store.scope(undefined, "other");
  const peer = f.store.scope("peer", "same");
  await Promise.all([local.load(), other.load(), peer.load()]); f.read.mockClear();
  f.event(["pi", "unknown-future-harness"]);
  await Promise.all([local.load(["pi"]), other.load(["pi"])]);
  expect(f.read.mock.calls).toEqual([[undefined, "same", "pi"], [undefined, "other", "pi"]]);
  f.read.mockClear(); f.snapshot("", ["codex"]);
  await Promise.all([local.load(["codex"]), other.load(["codex"])]);
  expect(f.read.mock.calls).toEqual([[undefined, "same", "codex"], [undefined, "other", "codex"]]);
});

it("keeps verified offers across a failed refresh, and retries an unread CLI separately", async () => {
  const f = fixture(); f.attach(); f.snapshot();
  const scope = f.store.scope(undefined, "project"); await scope.load();
  f.read.mockRejectedValueOnce(new Error("discovery unavailable"));
  f.event(["claude"]); await scope.load(["claude"], true);
  expect(scope.getSnapshot().catalog.models.claude).toEqual(f.catalog.models.claude);
  expect(scope.getSnapshot().catalog.errors).toEqual({});
  expect(scope.getSnapshot().readErrors).toBeUndefined();
  expect(scope.getSnapshot().providers.claude.kind).toBe("ready");
  const cold = f.store.scope(undefined, "cold");
  f.read.mockRejectedValueOnce(new Error("discovery unavailable"));
  await cold.load(["claude"]);
  expect(cold.getSnapshot().readErrors?.claude).toBe("discovery unavailable");
  f.read.mockClear(); await scope.load(["claude"], true);
  expect(f.read.mock.calls).toEqual([[undefined, "project", "claude"]]);
  expect(scope.getSnapshot().readErrors).toBeUndefined();
});

it("keeps the models the daemon retained beside a refresh error", async () => {
  const f = fixture(); f.attach(); f.snapshot();
  const scope = f.store.scope(undefined, "fresh");
  f.read.mockResolvedValueOnce({ models: { claude: f.catalog.models.claude }, errors: { claude: "refresh failed" } });
  await scope.load(["claude"]);
  expect(scope.getSnapshot().catalog.models.claude).toEqual(f.catalog.models.claude);
  expect(scope.getSnapshot().catalog.errors.claude).toBe("refresh failed");
});

it("rereads each retained scope once after reconnect, without dropping offline values", async () => {
  const f = fixture(); f.attach(); f.snapshot();
  const scope = f.store.scope(undefined, "project"); await scope.load(); f.read.mockClear();
  const retained = scope.getSnapshot();
  f.connections.get("")!(false);
  expect(scope.getSnapshot().catalog).toBe(retained.catalog);
  expect(scope.getSnapshot()).toBe(retained);
  f.connections.get("")!(true); expect(f.read).not.toHaveBeenCalled();
  let release!: () => void;
  f.read.mockImplementationOnce(() => new Promise(resolve => { release = () => resolve(f.catalog); }));
  f.snapshot();
  expect(scope.getSnapshot()).toBe(retained);
  release(); await scope.load(undefined, true);
  expect(f.read).toHaveBeenCalledTimes(5);
  expect(scope.getSnapshot()).toEqual(retained);
  expect(f.closed).toHaveBeenCalledTimes(1);
});

it("falls back to one read per connection when the topic is not found", async () => {
  const f = fixture(); f.attach();
  const scope = f.store.scope(undefined); const loading = scope.load();
  f.handlers.get("")!.error!({ code: "not_found", message: "Unknown topic" });
  await loading; await scope.load();
  expect(f.read).toHaveBeenCalledTimes(5);
});

it("does not lose an invalidation received while the named harness is being read", async () => {
  const f = fixture(); f.attach(); f.snapshot();
  const scope = f.store.scope(undefined); await scope.load();
  let finish!: (value: HostModelCatalog) => void;
  f.read.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  f.event(["claude"]); const pending = scope.load(["claude"], true);
  f.event(["claude"]); f.read.mockClear();
  finish({ models: { claude: [] }, errors: {} }); await pending;
  await scope.load(["claude"]);
  expect(f.read).toHaveBeenCalledTimes(1);
  expect(scope.getSnapshot().catalog.models.claude).toEqual(f.catalog.models.claude);
});

it("forgetting a machine drops its data and prevents old reads from publishing", async () => {
  const f = fixture(); f.attach(); f.snapshot();
  const scope = f.store.scope(undefined); await scope.load();
  let finish!: (value: HostModelCatalog) => void;
  f.read.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const pending = scope.load(["claude"], true);
  f.store.forget(undefined); finish(f.catalog); await pending;
  expect(scope.getSnapshot().catalog).toEqual({ models: {}, errors: {} });
  expect(f.store.scope(undefined)).not.toBe(scope);
  expect(f.closed).toHaveBeenCalledTimes(1);
});

it("a scope starts from the saved catalog of each harness, marked saved, until every saved harness is read again", async () => {
  const saved: HostModelCatalog = { models: { claude: [{ id: "claude:saved", harness: "claude", name: "Saved" }] }, errors: {} };
  const read = vi.fn(async () => ({ models: { claude: [{ id: "claude:live", harness: "claude", name: "Live" }] }, errors: {} } as HostModelCatalog));
  const lookups: unknown[] = [];
  const store = createModelCatalogStore(read, (env, projectId, harness) => { lookups.push([env, projectId, harness]); return env === "a" && harness === "claude" ? { value: saved, savedAt: 4 } : undefined; });
  const scope = store.scope("a", "project");
  expect(scope.getSnapshot()).toMatchObject({ kind: "idle", savedAt: 4, catalog: { models: { claude: [{ id: "claude:saved" }] } } });
  expect(lookups).toContainEqual(["a", "project", "claude"]);
  expect(store.scope("b", "project").getSnapshot().catalog.models).toEqual({});
  let changed!: SubscriptionHandlers<"models.changed">;
  store.attach("a", ((_topic, _params, handlers) => { changed = handlers as SubscriptionHandlers<"models.changed">; return { close() {}, restart() {}, input() {} }; }) as MachineSubscribe, online => { online(true); return () => {}; });
  changed.snapshot({ harnesses: [] }, "0");
  await scope.load(["claude"]);
  expect(scope.getSnapshot().catalog.models.claude).toEqual([{ id: "claude:live", harness: "claude", name: "Live" }]);
  expect(scope.getSnapshot().savedAt).toBeUndefined();
});
