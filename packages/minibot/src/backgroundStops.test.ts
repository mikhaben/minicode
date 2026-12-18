import { createClient, type ClientOptions } from "@minicode/client";
import { HostError, type HostDataSource, type HostStatus } from "@minicode/host";
import type { ActiveSession, HostSession, TopicName, WatchedSession } from "@minicode/protocol";
import { createMinibotSource } from "./live";

const target = { environmentId: "a", sessionId: "root" };
const value = (extra: Partial<HostSession["session"]> = {}): HostSession => ({ projectId: "p", revision: 1, createdAt: 0, updatedAt: 0, status: "idle",
  session: { id: "root", title: "Mini", cwd: "/synthetic", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", blocks: [], ...extra } });
const active = (id: string, parentSessionId: string, status: "idle" | "running" = "running"): ActiveSession => ({ id, revision: 1, row: { projectId: "p", title: id, harness: "claude", status, needsInput: false, createdAt: 1, parentSessionId } });
const child: WatchedSession = { sessionId: "child", relation: "child", reports: true, row: active("child", "root", "idle").row };

function fixture(style: "desktop" | "mobile" = "desktop") {
  type Handlers = { snapshot(value: unknown, cursor: string): void; event(value: unknown, cursor: string): void; end?(reason: string): void };
  const feeds: { topic: TopicName; env: string; params: object; handlers: Handlers; close: jest.Mock }[] = [];
  const statuses = new Map<string, HostStatus>(), watchers = new Map<string, Set<(status: HostStatus) => void>>();
  const call = jest.fn().mockResolvedValue({ sessionId: "root", revision: 2 });
  const machines: ClientOptions["machines"] = {
    status: env => statuses.get(env) ?? { kind: "open" },
    subscribeStatus(env, fn) { const group = watchers.get(env) ?? new Set(); watchers.set(env, group); group.add(fn); return () => { group.delete(fn); }; },
    subscribe: ((topic, params, handlers, env) => {
      const entry = { topic, params, handlers: handlers as unknown as Handlers, env, close: jest.fn() };
      feeds.push(entry); return { close: entry.close, restart() {}, input() {} };
    }) as ClientOptions["machines"]["subscribe"],
  };
  const client = createClient({ host: { call } as unknown as HostDataSource, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } });
  const source = createMinibotSource({ client, machines, call: async () => { throw new Error("No home calls"); }, preference: { read: async () => null, write: async () => {} }, backgroundStopKeyStyle: style });
  const feed = (topic: TopicName, ref = target) => feeds.filter(item => item.topic === topic && item.env === ref.environmentId && (!("sessionId" in item.params) || item.params.sessionId === ref.sessionId)).slice(-1)[0]!;
  let cursor = 0;
  const snapshot = (topic: TopicName, data: unknown, ref = target) => feed(topic, ref).handlers.snapshot(data, `c${++cursor}`);
  const ready = (session = value({ backgroundTasks: ["pnpm dev"] }), children: WatchedSession[] = [], agents: ActiveSession[] = [], ref = target) => {
    snapshot("projects", [{ id: "p", name: "Synthetic", path: "/synthetic" }], ref);
    snapshot("session", { kind: "snapshot", value: session }, ref);
    snapshot("agents.watching", { sessions: children }, ref);
    snapshot("agents.active", { sessions: agents }, ref);
  };
  const status = (online: boolean, env = "a") => { const state: HostStatus = online ? { kind: "open" } : { kind: "failed", reason: "disconnected", message: "Synthetic offline" }; statuses.set(env, state); for (const fn of [...watchers.get(env) ?? []]) fn(state); };
  return { source, client, call, machines, feeds, feed, snapshot, ready, status, watchers };
}

test("an idle root and child with only a running grandchild offer Stop and name it, deduplicated and environment-scoped", () => {
  const f = fixture(), a = f.source.backgroundStops.acquire(target);
  const unknownProject = active("unknown-project", "root"); unknownProject.row.projectId = "not-on-this-machine";
  f.ready(value(), [child], [active("child", "root"), active("grandchild", "child"), active("grandchild", "child"), unknownProject]);
  expect(a.getSnapshot()).toMatchObject({ scope: { kind: "idle-all" }, confirmable: true, body: "This stops 1 agent (grandchild)." });
  const bRef = { ...target, environmentId: "b" }, b = f.source.backgroundStops.acquire(bRef);
  f.ready(value(), [], [active("foreign", "root")], bRef);
  expect(a.getSnapshot().body).not.toContain("foreign");
  expect(b.getSnapshot().body).toContain("foreign");
  const second = f.source.backgroundStops.acquire({ ...target, sessionId: "another" });
  expect(f.feeds.filter(item => item.topic === "agents.active" && item.env === "a")).toHaveLength(1);
  a.release(); second.release(); b.release();
  expect(f.feeds.every(item => item.close.mock.calls.length === 1)).toBe(true);
  f.source.dispose();
});

test("kept-only work has an explanation without confirmability or an open-dialog state", async () => {
  const f = fixture(), lease = f.source.backgroundStops.acquire(target);
  f.ready(value({ harness: "opencode", backgroundTasks: ["pnpm dev"] }));
  expect(lease.getSnapshot()).toMatchObject({ title: "Stop all work?", action: "Stop all", errorTitle: "Backend session", scope: { kind: "idle-all" }, confirmable: false, body: "OpenCode can't stop its background work, so pnpm dev keeps running." });
  expect(lease.getSnapshot()).not.toHaveProperty("asking");
  expect(await f.source.backgroundStops.confirm(target)).toBeUndefined();
  expect(f.call).not.toHaveBeenCalled(); lease.release(); f.source.dispose();
});

test.each(["desktop", "mobile"] as const)("%s serializes only pending delivery across remount, sends recursive params and allows new confirmation after acceptance", async style => {
  const f = fixture(style), lease = f.source.backgroundStops.acquire(target); f.ready();
  let settle!: (value: unknown) => void;
  f.call.mockImplementationOnce(() => new Promise(resolve => { settle = resolve; }));
  const first = f.source.backgroundStops.confirm(target);
  lease.release();
  expect(f.feed("session").close).not.toHaveBeenCalled();
  const remount = f.source.backgroundStops.acquire(target);
  expect(remount.getSnapshot().confirmable).toBe(false);
  await f.source.backgroundStops.confirm(target);
  expect(f.call).toHaveBeenCalledTimes(1);
  expect(f.call.mock.calls[0]!.slice(0, 2)).toEqual(["sessions.cancel", { sessionId: "root", agents: true }]);
  const key = style === "mobile" ? '["a","root"]:backgroundstop' : '["a","root","background-stop"]';
  expect(f.client.commands.getSnapshot().get(key)?.kind).toBe("pending");
  settle({ sessionId: "root", revision: 2 }); await first;
  expect(remount.getSnapshot()).toMatchObject({ confirmable: true, scope: { kind: "idle-all" }, command: { kind: "accepted" } });
  await f.source.backgroundStops.confirm(target);
  expect(f.call).toHaveBeenCalledTimes(2);
  expect(f.call.mock.calls[0]![2].commandId).not.toBe(f.call.mock.calls[1]![2].commandId);
  remount.release(); f.source.dispose();
});

test("refusal releases delivery for a fresh locally confirmed attempt; uncertainty retries the captured envelope through external retry too", async () => {
  const f = fixture(), lease = f.source.backgroundStops.acquire(target); f.ready();
  f.call.mockRejectedValueOnce(new Error("Daemon refused"));
  expect(await f.source.backgroundStops.confirm(target)).toMatchObject({ kind: "refused", error: new Error("Daemon refused") });
  expect(lease.getSnapshot().confirmable).toBe(true);
  f.call.mockRejectedValueOnce(new HostError("Lost receipt", { uncertain: true }));
  const uncertain = await f.source.backgroundStops.confirm(target);
  expect(uncertain?.kind).toBe("uncertain");
  lease.release();
  const remount = f.source.backgroundStops.acquire(target);
  expect(remount.getSnapshot().confirmable).toBe(false);
  await f.client.commands.retry('["a","root","background-stop"]');
  expect(f.call.mock.calls[1]![2].commandId).toBe(f.call.mock.calls[2]![2].commandId);
  expect(f.call.mock.calls[0]![2].commandId).not.toBe(f.call.mock.calls[1]![2].commandId);
  expect(remount.getSnapshot().confirmable).toBe(true);
  f.call.mockRejectedValueOnce(new HostError("Lost again", { uncertain: true }));
  await f.source.backgroundStops.confirm(target);
  await f.source.backgroundStops.retry(target);
  expect(f.call.mock.calls[3]![2].commandId).toBe(f.call.mock.calls[4]![2].commandId);
  expect(f.call.mock.calls[4]![2].env).toBe("a");
  remount.release(); f.source.dispose();
});

// Review A-F2: a retry replays the captured envelope, not a new Stop. Defect: once work clears, the visible Retry does nothing.
test("an uncertain Stop retries its captured envelope after the work it named has cleared", async () => {
  const f = fixture(), lease = f.source.backgroundStops.acquire(target); f.ready();
  f.call.mockRejectedValueOnce(new HostError("Lost receipt", { uncertain: true }));
  expect((await f.source.backgroundStops.confirm(target))?.kind).toBe("uncertain");
  f.snapshot("session", { kind: "snapshot", value: value() });
  expect(lease.getSnapshot().scope.kind).toBe("none");
  expect((await f.source.backgroundStops.retry(target))?.kind).toBe("accepted");
  expect(f.call.mock.calls[1]![2].commandId).toBe(f.call.mock.calls[0]![2].commandId);
  lease.release(); f.source.dispose();
});

test("current scope updates body and confirmability together; stale, foreground and missing scopes cannot dispatch", async () => {
  const f = fixture(), lease = f.source.backgroundStops.acquire(target); f.ready();
  f.snapshot("session", { kind: "snapshot", value: value({ harness: "opencode", backgroundTasks: ["kept"] }) });
  expect(lease.getSnapshot()).toMatchObject({ body: "OpenCode can't stop its background work, so kept keeps running.", confirmable: false });
  f.snapshot("session", { kind: "snapshot", value: { ...value(), status: "running", session: { ...value().session, busy: true } } });
  expect(lease.getSnapshot().scope.kind).toBe("foreground");
  expect(await f.source.backgroundStops.confirm(target)).toBeUndefined();
  f.ready(); f.status(false);
  expect(await f.source.backgroundStops.confirm(target)).toBeUndefined();
  f.status(true); f.ready();
  const oldActive = f.feed("agents.active");
  oldActive.handlers.end?.("environment_offline");
  expect(await f.source.backgroundStops.confirm(target)).toBeUndefined();
  f.status(true);
  f.snapshot("agents.active", { sessions: [] });
  oldActive.handlers.snapshot({ sessions: [active("late", "root")] }, "late");
  expect(lease.getSnapshot().body).not.toContain("late");
  f.feed("session").handlers.end?.("not_found");
  expect(await f.source.backgroundStops.confirm(target)).toBeUndefined();
  expect(f.call).not.toHaveBeenCalled(); lease.release(); f.source.dispose();
});

test("source disposal releases owned leases and rejects late publication or dispatch", async () => {
  const f = fixture(), lease = f.source.backgroundStops.acquire(target); f.ready();
  const notified = jest.fn(); lease.subscribe(notified); const state = lease.getSnapshot();
  f.source.dispose(); notified.mockClear();
  f.feed("agents.active").handlers.snapshot({ sessions: [active("late", "root")] }, "late");
  expect(lease.getSnapshot()).toBe(state);
  expect(notified).not.toHaveBeenCalled();
  expect(f.feeds.every(item => item.close.mock.calls.length === 1)).toBe(true);
  expect(await f.source.backgroundStops.confirm(target)).toBeUndefined(); lease.release();
});
