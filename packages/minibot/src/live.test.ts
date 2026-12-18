import { createClient, valueKey, withValueCache, type ClientOptions, type ReadState, type SavedValue, type ValueCache } from "@minicode/client";
import type { HostStatus } from "@minicode/host";
import { createMockHost } from "@minicode/host/mock";
import { createManualScheduler } from "@minicode/host/mock";
import { createMinibotSource } from "./live";
import { homeState, resolveMachine, type HomeState, type MachinePreference, type MinibotCall } from "./home";
import * as entry from "./index";
jest.mock("./fixtures", () => { throw new Error("Live entry evaluated demo fixtures"); });

const agent = { harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" } as const;
const down: HostStatus = { kind: "failed", reason: "disconnected", message: "Synthetic machine is offline" };
/**
 * `offline` starts the machine unreachable: like a router failing a machine that is not open, each
 * subscription ends `environment_offline` and stays ended; `reconnect()` brings the machine back.
 */
function fixture({ app = "minibot", offline = false, preference = { read: async () => null, write: async () => {} }, values }: { app?: string; offline?: boolean; preference?: MachinePreference; values?: ValueCache } = {}) {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "empty", scheduler, environmentId: "a", app });
  const closed: string[] = [], subscribed: { topic: string; params: unknown }[] = [], watchers = new Set<(status: HostStatus) => void>();
  let online = !offline;
  const options: ClientOptions = { host, machines: { status: () => online ? host.status : down,
    subscribeStatus: (_env, fn) => {
      watchers.add(fn); const stop = host.onStatus(status => { if (online) fn(status); });
      return () => { watchers.delete(fn); stop(); };
    },
    subscribe: (topic, params, handlers, env, config) => {
      subscribed.push({ topic, params });
      if (!online) {
        let ended = false;
        queueMicrotask(() => { if (!ended) { ended = true; handlers.end?.("environment_offline"); } });
        return { close() { closed.push(topic); ended = true; }, restart() {}, input() {} };
      }
      const subscription = host.subscribe(topic, params, handlers, { ...config, env });
      return { ...subscription, close() { closed.push(topic); subscription.close(); } };
    } },
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } };
  if (values) options.machines = withValueCache(options.machines, (method, params, read) => host.read(method, params, read), values);
  const client = createClient(options);
  const call = jest.fn<ReturnType<MinibotCall>, Parameters<MinibotCall>>((method, params, environmentId, signal) => host.call(method, params, { env: environmentId, signal }));
  const source = createMinibotSource({ client, machines: options.machines, call: call as MinibotCall, preference });
  const settle = async () => { for (let i = 0; i < 8; i++) { scheduler.advance(0); await Promise.resolve(); } };
  const reconnect = () => { online = true; for (const fn of [...watchers]) fn(host.status); };
  return { host, scheduler, source, call, closed, subscribed, settle, reconnect, client };
}
const kind = (state: ReadState<HomeState>) => state.kind === "live" ? state.value.kind : state.kind;

test("the live entry loads without evaluating or exporting demo initializers", () => {
  expect(entry.createMinibotSource).toBe(createMinibotSource);
  expect("createMockMinibot" in entry).toBe(false);
});
test("publishes the persisted machine and does not let the boot read replace a later choice", async () => {
  let boot!: (id: string | null) => void;
  const writes: (string | null)[] = [];
  const f = fixture({ preference: { read: () => new Promise(resolve => { boot = resolve; }), write: async value => { writes.push(value); } } });
  await f.source.chooseMachine("a"); boot("b"); await Promise.resolve();
  expect(f.source.machine.getSnapshot()).toEqual({ kind: "live", value: "a" });
  expect(writes).toEqual(["a"]); f.source.dispose();
});
test("serializes machine writes and keeps the previous choice when storage fails", async () => {
  let release!: () => void;
  const writes: (string | null)[] = [];
  const f = fixture({ preference: { read: async () => null, write: async value => {
    writes.push(value); if (writes.length === 1) await new Promise<void>(resolve => { release = resolve; }); else throw new Error("Storage locked");
  } } });
  await Promise.resolve();
  const first = f.source.chooseMachine("a"), second = f.source.chooseMachine("b");
  await Promise.resolve(); expect(writes).toEqual(["a"]); release(); await first; await expect(second).rejects.toThrow("Storage locked");
  expect(f.source.machine.getSnapshot()).toEqual({ kind: "error", message: "Storage locked", previous: "a" }); f.source.dispose();
});
test("a disposed source cannot publish a late machine write", async () => {
  let release!: () => void;
  const f = fixture({ preference: { read: async () => null, write: () => new Promise<void>(resolve => { release = resolve; }) } });
  const write = f.source.chooseMachine("a"); await Promise.resolve(); f.source.dispose(); const before = f.source.machine.getSnapshot();
  release(); await write; expect(f.source.machine.getSnapshot()).toBe(before);
});
// Defect: a removed or never-chosen machine leaves Home blank instead of the D-MACHINE default.
test("uses the saved machine while it is listed, else the first listed one", () => {
  expect(resolveMachine("b", ["a", "b"])).toBe("b");
  expect(resolveMachine("gone", ["a", "b"])).toBe("a");
  expect(resolveMachine(null, ["a", "b"])).toBe("a");
  expect(resolveMachine("a", [])).toBeNull();
});
// Defect: the lease reports ready before onboarding finishes, or never leaves onboarding once it has.
test("moves a machine's home from loading through onboarding to ready", async () => {
  const f = fixture(); await f.settle();
  const home = f.source.home("a");
  expect(home.getSnapshot()).toEqual({ kind: "loading" });
  await f.settle();
  expect(home.getSnapshot()).toMatchObject({ kind: "live", value: { kind: "onboarding", home: null, profile: { name: "Mini", onboarded: false } } });
  const made = await f.source.ensureHome("a", agent); await f.settle();
  expect(home.getSnapshot()).toMatchObject({ kind: "live", value: { kind: "onboarding", home: made } });
  await f.source.updateProfile("a", { name: "Pip", tone: "brief", onboarded: true }); await f.settle();
  expect(home.getSnapshot()).toMatchObject({ kind: "live", value: { kind: "ready", home: made, profile: { name: "Pip", tone: "brief" } } });
  home.release(); f.source.dispose();
});
// Defect: an onboarded user whose home is being made again (the topic serves onboarded with no home) is sent back to first-run setup.
test("an onboarded profile without a home is preparing, not onboarding", () => {
  const profile = { name: "Pip", shape: "squircle", color: "#3EF0B1", tone: "brief", onboarded: true, updatedAt: 1 } as const;
  expect(homeState({ ...profile, home: null })).toEqual({ kind: "preparing", profile: { ...profile, home: null } });
  expect(homeState(profile)).toEqual({ kind: "preparing", profile });
  expect(homeState({ ...profile, onboarded: false })).toEqual({ kind: "onboarding", profile: { ...profile, onboarded: false }, home: null });
});
// Defect: a home first opened while its machine is unreachable stays on the offline error after the machine is back.
test("resubscribes a home opened offline once its machine reconnects, without remounting", async () => {
  const f = fixture({ offline: true }); await f.settle();
  const home = f.source.home("a"); await f.settle();
  expect(home.getSnapshot()).toEqual({ kind: "error", message: "environment_offline" });
  f.reconnect(); await f.settle();
  expect(kind(home.getSnapshot())).toBe("onboarding");
  expect(f.call).not.toHaveBeenCalled();
  home.release(); f.source.dispose();
});
// Defect: two screens opening one machine create two ensure calls; or a settled ensure is cached so a deleted home is never repaired.
test("joins ensures already in flight for a machine and calls again on the next open", async () => {
  const f = fixture(); await f.settle();
  const first = f.source.ensureHome("a", agent), second = f.source.ensureHome("a", { ...agent, model: "claude:opus-5" });
  expect(second).toBe(first);
  const made = await first;
  expect(f.call).toHaveBeenCalledTimes(1);
  expect(f.call.mock.calls[0]!.slice(0, 3)).toEqual(["minibot.home.ensure", { ...agent, modelSettings: undefined }, "a"]);
  expect(await f.source.ensureHome("a", agent)).toEqual(made);
  expect(f.call).toHaveBeenCalledTimes(2);
  f.source.dispose();
});
// Defect: a released or disposed lease leaves the profile topic open.
test("shares one profile subscription per machine and closes it on the last release and on dispose", async () => {
  const f = fixture(); await f.settle();
  const a = f.source.home("a"), b = f.source.home("a");
  a.release(); expect(f.closed).toEqual([]);
  b.release(); expect(f.closed).toEqual(["minibot.profile"]);
  f.source.home("a"); await f.settle();
  f.source.dispose(); expect(f.closed).toEqual(["minibot.profile", "minibot.profile"]);
});
test("shows the daemon's refusal when the machine knows this device as another app", async () => {
  const f = fixture({ app: "minicode" }); await f.settle();
  const home = f.source.home("a"); await f.settle();
  expect(home.getSnapshot()).toEqual({ kind: "error", message: expect.stringContaining("this connection acts for minicode. Pair MiniBot with this machine again.") });
  expect(kind(home.getSnapshot())).toBe("error");
  await expect(f.source.ensureHome("a", agent)).rejects.toMatchObject({ wire: { code: "forbidden", reason: "minibot_app_only" } });
  home.release(); f.source.dispose();
});

function memoryValues() {
  const held = new Map<string, SavedValue<unknown>>();
  const cache: ValueCache = {
    read: <T>(env: string, key: string) => held.get(`${env}|${key}`) as SavedValue<T> | undefined,
    write(env, key, saved) { held.set(`${env}|${key}`, saved); }, forget() {}, retainProjects() {},
  };
  return { cache, held };
}

test("an unreachable machine's home starts from its saved profile, stale and dated, and stays so through the offline end", async () => {
  const values = memoryValues();
  const profile = { name: "Saved Mini", shape: "squircle", color: "#3EF0B1", tone: "warm", onboarded: true, updatedAt: 1, home: { sessionId: "home", projectId: "project", cwd: "/synthetic" } };
  values.cache.write("a", valueKey("minibot.profile", {}), { value: profile, savedAt: 12 });
  const f = fixture({ offline: true, values: values.cache });
  const lease = f.source.home("a");
  expect(lease.getSnapshot()).toMatchObject({ kind: "stale", cause: "saved", savedAt: 12, value: homeState(profile as never) });
  expect(f.source.home("b").getSnapshot().kind).toBe("loading");
  await f.settle();
  expect(lease.getSnapshot()).toMatchObject({ kind: "stale", cause: "saved", savedAt: 12 });
  f.reconnect(); await f.settle();
  expect(lease.getSnapshot().kind).toBe("live");
  expect(values.held.get(`a|${valueKey("minibot.profile", {})}`)!.savedAt).not.toBe(12);
  lease.release();
});

const listedStore = (ids: readonly string[]) => ({ getSnapshot: () => ids, subscribe: () => () => {} });
const savedHome = () => {
  const values = memoryValues();
  values.cache.write("a", valueKey("minibot.profile", {}), { value: { name: "Saved Mini", shape: "squircle", color: "#3EF0B1", tone: "warm", onboarded: true, updatedAt: 1, home: { sessionId: "home", projectId: "project", cwd: "/synthetic" } }, savedAt: 12 });
  return values.cache;
};
const homeRef = { environmentId: "a", sessionId: "home" };
const chatsOpened = (subscribed: { topic: string; params: unknown }[]) => subscribed.filter(item => item.topic === "session").map(item => item.params);

test("the chosen machine's saved profile opens its home chat before any screen, and Home takes it over without a second subscription", async () => {
  const f = fixture({ offline: true, values: savedHome(), preference: { read: async () => "a", write: async () => {} } });
  const stop = f.source.holdChosenHome(listedStore(["a"]));
  await Promise.resolve();
  expect(chatsOpened(f.subscribed)).toEqual([{ sessionId: "home", view: "chat" }]);
  const screen = f.client.sessions.acquire(homeRef, { view: "chat", retention: "opened" }), shown = f.source.showing(homeRef);
  expect(chatsOpened(f.subscribed)).toHaveLength(1);
  expect(f.closed).not.toContain("session");
  screen.release(); shown();
  expect(f.closed).toContain("session");
  stop(); f.source.dispose();
});

test("a home already on screen is not held again", async () => {
  const f = fixture({ offline: true, values: savedHome(), preference: { read: async () => "a", write: async () => {} } });
  const screen = f.client.sessions.acquire(homeRef, { view: "chat", retention: "opened" }), shown = f.source.showing(homeRef);
  const stop = f.source.holdChosenHome(listedStore(["a"]));
  await Promise.resolve();
  screen.release(); shown();
  expect(f.closed).toContain("session");
  stop(); f.source.dispose();
});

test("no chat opens until a listed machine is chosen and its profile names a home", async () => {
  const f = fixture({ offline: true, preference: { read: async () => "a", write: async () => {} } });
  const stop = f.source.holdChosenHome(listedStore([]));
  await f.settle();
  expect(chatsOpened(f.subscribed)).toEqual([]);
  stop(); f.source.dispose();
});

test("a side chat held for its screen stays subscribed across the push, and a newer hold drops one never shown", async () => {
  const f = fixture({ offline: true });
  const side = { environmentId: "a", sessionId: "side" }, next = { environmentId: "a", sessionId: "next" };
  f.source.holdOpen("side", side);
  expect(chatsOpened(f.subscribed)).toEqual([{ sessionId: "side", view: "chat" }]);
  const screen = f.client.sessions.acquire(side, { view: "chat", retention: "opened" }), shown = f.source.showing(side);
  expect(chatsOpened(f.subscribed)).toHaveLength(1);
  expect(f.closed).not.toContain("session");
  f.source.holdOpen("side", next);
  f.source.holdOpen("side", { ...side, sessionId: "third" });
  expect(f.closed.filter(topic => topic === "session")).toHaveLength(1);
  screen.release(); shown();
  expect(f.closed.filter(topic => topic === "session")).toHaveLength(2);
  f.source.dispose();
  expect(f.closed.filter(topic => topic === "session")).toHaveLength(3);
});
