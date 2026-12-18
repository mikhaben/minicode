import { beforeEach, expect, it, vi } from "vitest";
import { createMockHost, createManualScheduler } from "@minicode/host/mock";
import { createWireValidator } from "@minicode/host/testing";
import type { SettingsSetResult, SettingsState } from "@minicode/protocol";
import type { SubscriptionHandlers } from "@minicode/host";

beforeEach(() => vi.resetModules());
async function setup() {
  const core = await import("./index");
  const runtime = await import("@minicode/host");
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  runtime.configureHost(source);
  const subscribe: import("./index").MachineSubscribe = (topic, params, handlers, env) => runtime.host.subscribe(topic, params, handlers, { env });
  const attach = (env?: string) => core.attachBackendSettings(env, subscribe);
  const prime = (env?: string) => core.primeBackendSettings(env);
  return { core, scheduler, source, attach, prime };
}

// Defect: the new machine policy is absent from fallback/prime keys or ignores topic updates.
it("idle compaction defaults on and follows machine reads and snapshots", async () => {
  const { core, scheduler, source, attach, prime } = await setup();
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(true);
  const calls = vi.spyOn(source, "call");
  await prime();
  expect(calls).toHaveBeenCalledWith("settings.get", expect.objectContaining({ keys: expect.arrayContaining(["sessions.idleCompaction"]) }), undefined);
  expect(core.backendSettingLoaded("sessions.idleCompaction")).toBe(true);
  const changed = vi.fn();
  const unsubscribe = core.subscribeBackendSetting("sessions.idleCompaction", changed);
  const stop = attach();
  scheduler.advance(0);
  await source.call("settings.set", { key: "sessions.idleCompaction", value: false });
  scheduler.advance(0);
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(false);
  expect(changed).toHaveBeenCalledOnce();
  source.simulateReconnect(); scheduler.advance(0);
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(false);
  unsubscribe(); stop();
});

it("primes every key and replaces consumers' values on topic events and reconnect snapshots", async () => {
  const { core, scheduler, source, attach, prime } = await setup();
  await prime();
  const changed = vi.fn();
  const unsubscribe = core.subscribeBackendSetting("accounts.manageCredentials", changed);
  const stop = attach();
  scheduler.advance(0);
  await source.call("settings.set", { key: "accounts.manageCredentials", value: true });
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
  expect(core.readBackendSetting("providers.claudeHooks")).toBe(true);
  expect(changed).toHaveBeenCalledOnce();
  source.simulateReconnect(); scheduler.advance(0);
  expect(changed).toHaveBeenCalledOnce();
  unsubscribe(); stop();
});

it("a saved value and revision prevent an older whole-state snapshot from reverting a save", async () => {
  const { core, source, attach, prime } = await setup();
  let handlers!: Parameters<typeof source.subscribe<"settings">>[2];
  vi.spyOn(source, "subscribe").mockImplementation((topic, _params, next) => {
    if (topic === "settings") handlers = next as typeof handlers;
    return { close() {}, restart() {}, input() {} };
  });
  attach();
  handlers.snapshot({ revision: 0, settings: {} }, "0");
  await core.writeBackendSetting({ key: "accounts.manageCredentials", value: true });
  handlers.snapshot({ revision: 0, settings: {} }, "0");
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
  handlers.event({ revision: 2, settings: {} }, "2");
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
});

it("rapid optimistic edits are serialized and an old receipt cannot replace a newer topic item", async () => {
  const { core, source, attach, prime } = await setup();
  let handlers!: Parameters<typeof source.subscribe<"settings">>[2];
  vi.spyOn(source, "subscribe").mockImplementation((topic, _params, next) => {
    if (topic === "settings") handlers = next as typeof handlers;
    return { close() {}, restart() {}, input() {} };
  });
  attach();
  handlers.snapshot({ revision: 0, settings: {} }, "0");
  let first!: (value: SettingsSetResult) => void;
  let second!: (value: SettingsSetResult) => void;
  const call = vi.spyOn(source, "call")
    .mockImplementationOnce(() => new Promise((resolve) => { first = resolve; }))
    .mockImplementationOnce(() => new Promise((resolve) => { second = resolve; }));
  core.saveBackendSetting({ key: "accounts.manageCredentials", value: true });
  core.saveBackendSetting({ key: "accounts.manageCredentials", value: false });
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
  await vi.waitFor(() => expect(first).toBeTypeOf("function"));
  expect(call).toHaveBeenCalledTimes(1);
  first({ saved: { key: "accounts.manageCredentials", value: true }, revision: 1 });
  await vi.waitFor(() => expect(second).toBeTypeOf("function"));
  handlers.event({ revision: 3, settings: { "accounts.manageCredentials": true } }, "3");
  second({ saved: { key: "accounts.manageCredentials", value: false }, revision: 2 });
  await vi.waitFor(() => expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true));
});

it("failed optimistic saves roll back, notify the app, and do not poison subsequent saves", async () => {
  const { core, source, attach, prime } = await setup();
  await prime();
  const failed = vi.fn();
  const stop = core.onBackendSettingsError(failed);
  const error = new Error("save refused");
  vi.spyOn(source, "call").mockRejectedValueOnce(error);
  core.saveBackendSetting({ key: "accounts.manageCredentials", value: true });
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
  await vi.waitFor(() => expect(failed).toHaveBeenCalledWith(error));
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
  core.saveBackendSetting({ key: "accounts.manageCredentials", value: true });
  await vi.waitFor(async () => expect(await source.call("settings.get", { keys: ["accounts.manageCredentials"] }))
    .toEqual({ values: [{ key: "accounts.manageCredentials", value: true }] }));
  stop();
});

it("a late key read cannot erase a save made while priming", async () => {
  const { core, source, attach, prime } = await setup();
  await prime();
  let finish!: (value: unknown) => void;
  vi.spyOn(source, "call").mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
  const primed = prime();
  await core.writeBackendSetting({ key: "accounts.manageCredentials", value: true });
  finish({ values: [{ key: "accounts.manageCredentials", value: false }] });
  await primed;
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
});

it("after the machine is forgotten, a second daemon's snapshot and events apply although its revisions are lower", async () => {
  const { core, scheduler, attach } = await setup();
  const stopFirst = attach();
  scheduler.advance(0);
  for (const value of [false, true, false]) await core.writeBackendSetting({ key: "providers.claudeHooks", value });
  await core.writeBackendSetting({ key: "accounts.manageCredentials", value: true });
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
  expect(core.readBackendSetting("providers.claudeHooks")).toBe(false);
  stopFirst();

  core.forgetBackendSettings(undefined);
  const runtime = await import("@minicode/host");
  const second = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  runtime.configureHost(second);
  const stop = attach();
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
  expect(core.readBackendSetting("providers.claudeHooks")).toBe(true);
  await second.call("settings.set", { key: "accounts.manageCredentials", value: true });
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
  stop();
});

it("a save still in flight to the earlier daemon cannot pin its revision after it is forgotten", async () => {
  const { core, scheduler, source, attach, prime } = await setup();
  await prime();
  let finish!: (value: SettingsSetResult) => void;
  vi.spyOn(source, "call").mockImplementationOnce(() => new Promise((resolve) => { finish = resolve as typeof finish; }));
  const failed = vi.fn();
  const stopErrors = core.onBackendSettingsError(failed);
  core.saveBackendSetting({ key: "accounts.manageCredentials", value: true });
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));

  core.forgetBackendSettings(undefined);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
  const runtime = await import("@minicode/host");
  const second = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  runtime.configureHost(second);
  const stop = attach();
  scheduler.advance(0);
  finish({ saved: { key: "accounts.manageCredentials", value: true }, revision: 9 });
  await vi.waitFor(() => expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false));
  await second.call("settings.set", { key: "accounts.manageCredentials", value: true });
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(true);
  await second.call("settings.set", { key: "accounts.manageCredentials", value: false });
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
  expect(failed).not.toHaveBeenCalled();
  stop(); stopErrors();
});

it("queued saves from a disposed source never write to the next daemon", async () => {
  const { core, scheduler, source, attach, prime } = await setup();
  await prime();
  let finish!: (value: SettingsSetResult) => void;
  vi.spyOn(source, "call").mockImplementationOnce(() => new Promise((resolve) => { finish = resolve as typeof finish; }));
  core.saveBackendSetting({ key: "accounts.manageCredentials", value: true });
  core.saveBackendSetting({ key: "providers.claudeHooks", value: false });
  await Promise.resolve();
  core.forgetBackendSettings(undefined);
  const runtime = await import("@minicode/host");
  const second = createMockHost({ scenario: "empty", scheduler });
  runtime.configureHost(second);
  const writes = vi.spyOn(second, "call");
  finish({ saved: { key: "accounts.manageCredentials", value: true }, revision: 9 });
  // Drain the two serialized saves without advancing a real clock.
  for (let step = 0; step < 12; step++) await Promise.resolve();
  expect(writes).not.toHaveBeenCalled();
  expect(await second.call("settings.get", { keys: ["providers.claudeHooks"] }))
    .toEqual({ values: [{ key: "providers.claudeHooks", value: true }] });
});

// Defect: one global settings state, so a write meant for one machine shows on, or is refused by the revisions of, another.
it("a write goes only to its machine", async () => {
  const { core, scheduler, source } = await setup();
  const runtime = await import("@minicode/host");
  const { createRouter } = await import("@minicode/host/router");
  const peer = createMockHost({ scenario: "empty", scheduler, environmentId: "peer", validate: createWireValidator() });
  const router = createRouter({ primary: source }); router.addPeer("peer", peer); runtime.configureHost(router);
  scheduler.advance(0);
  const subscribe: import("./index").MachineSubscribe = (topic, params, handlers, env) => runtime.host.subscribe(topic, params, handlers, { env });
  const stops = [core.attachBackendSettings(undefined, subscribe), core.attachBackendSettings("peer", subscribe)];
  await vi.waitFor(() => { scheduler.advance(0); expect(core.backendSettingLoaded("accounts.manageCredentials", "peer")).toBe(true); });
  for (const value of [false, true, false]) await core.writeBackendSetting({ key: "providers.claudeHooks", value });
  const peerChanged = vi.fn(), homeChanged = vi.fn();
  core.subscribeBackendSetting("accounts.manageCredentials", peerChanged, "peer"); core.subscribeBackendSetting("accounts.manageCredentials", homeChanged);
  await core.writeBackendSetting({ key: "accounts.manageCredentials", value: true }, "peer");
  scheduler.advance(0);
  expect(core.readBackendSetting("accounts.manageCredentials", "peer")).toBe(true);
  expect(core.readBackendSetting("accounts.manageCredentials")).toBe(false);
  expect(core.readBackendSetting("providers.claudeHooks", "peer")).toBe(true);
  expect(peerChanged).toHaveBeenCalled(); expect(homeChanged).not.toHaveBeenCalled();
  expect(await source.call("settings.get", { keys: ["accounts.manageCredentials"] })).toEqual({ values: [{ key: "accounts.manageCredentials", value: false }] });
  await core.saveBackendSetting({ key: "accounts.manageCredentials", value: false }, "peer");
  expect(await peer.call("settings.get", { keys: ["accounts.manageCredentials"] })).toEqual({ values: [{ key: "accounts.manageCredentials", value: false }] });
  for (const stop of stops) stop();
});

// Defect: the store owns its subscription, so a machine's first offline end leaves its values stale for good.
it("reconnect through the injected subscribe refreshes stale values", async () => {
  const { core } = await setup();
  let handlers!: SubscriptionHandlers<"settings">;
  const subscribe = vi.fn(((topic, _params, next, _env) => {
    if (topic === "settings") handlers = next as unknown as SubscriptionHandlers<"settings">;
    return { close() {}, restart() {}, input() {} };
  }) as import("./index").MachineSubscribe);
  core.attachBackendSettings("peer", subscribe);
  expect(subscribe).toHaveBeenCalledWith("settings", {}, expect.any(Object), "peer");
  const state = (value: boolean, revision: number): SettingsState => ({ revision, settings: { "accounts.manageCredentials": value } });
  handlers.snapshot(state(true, 1), "1");
  expect(core.readBackendSetting("accounts.manageCredentials", "peer")).toBe(true);
  handlers.end?.("environment_offline");
  expect(core.backendSettingsStale("peer")).toBe(true);
  expect(core.readBackendSetting("accounts.manageCredentials", "peer")).toBe(true);
  const changed = vi.fn(); core.subscribeBackendSetting("accounts.manageCredentials", changed, "peer");
  handlers.snapshot(state(false, 2), "2");
  expect(core.backendSettingsStale("peer")).toBe(false);
  expect(core.readBackendSetting("accounts.manageCredentials", "peer")).toBe(false);
  expect(changed).toHaveBeenCalledOnce();
  expect(core.backendSettingsStale()).toBe(false);
});

// Defect: a tap before the machine's values arrive throws in the press handler, or saves defaults plus the edit over the machine's value.
it("a write before the machine's values load is refused and sends nothing", async () => {
  const { core, scheduler, source, attach } = await setup();
  await source.call("settings.set", { key: "accounts.labels", value: { a: "A", b: "B" } });
  const call = vi.spyOn(source, "call");
  const failed = vi.fn();
  const stopErrors = core.onBackendSettingsError(failed);
  const stop = attach();
  expect(core.backendSettingLoaded("accounts.labels")).toBe(false);
  const changed = vi.fn();
  const stopChanged = core.subscribeBackendSetting("accounts.labels", changed);
  const saved = core.saveBackendSetting({ key: "accounts.labels", value: { c: "C" } });
  await expect(saved).resolves.toBeUndefined();
  expect(failed).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ message: "The machine's accounts.labels hasn't loaded yet, so it can't be changed." }));
  expect(core.readBackendSetting("accounts.labels")).toEqual({});
  expect(changed).not.toHaveBeenCalled();
  await expect(core.writeBackendSetting({ key: "accounts.labels", value: { c: "C" } })).rejects.toThrow("hasn't loaded yet");
  expect(call).not.toHaveBeenCalled();
  stopChanged();
  stopErrors();
  const loaded = vi.fn();
  core.subscribeBackendSetting("accounts.labels", loaded);
  scheduler.advance(0);
  expect(core.backendSettingLoaded("accounts.labels")).toBe(true);
  expect(loaded).toHaveBeenCalled();
  await core.saveBackendSetting({ key: "accounts.labels", value: { ...core.readBackendSetting("accounts.labels"), c: "C" } });
  expect(await source.call("settings.get", { keys: ["accounts.labels"] })).toEqual({ values: [{ key: "accounts.labels", value: { a: "A", b: "B", c: "C" } }] });
  stop();
});

// Defect: an app setting sent to the daemon's settings, which no longer holds it, or a late receipt reverting a newer document.
it("the app's settings live in its settings document, and an older document never replaces a newer one", async () => {
  const { core, scheduler, source, attach, prime } = await setup();
  await prime();
  const stop = attach();
  scheduler.advance(0);
  const calls = vi.spyOn(source, "call");
  await core.saveBackendSetting({ key: "editor.autosave", value: true });
  expect(calls.mock.calls.map(([method]) => method)).toEqual(["client.document.update"]);
  expect(core.readBackendSetting("editor.autosave")).toBe(true);
  const stored = await source.call("client.document.get", { key: "settings" });
  expect(stored.value).toEqual({ "editor.autosave": true });
  await source.call("client.document.update", { key: "settings", entry: "editor.formatOnSave", value: false });
  scheduler.advance(0);
  expect(core.readBackendSetting("editor.formatOnSave")).toBe(false);
  expect(core.readBackendSetting("editor.autosave")).toBe(true);
  let handlers!: SubscriptionHandlers<"client.document">;
  const subscribe = vi.fn(((topic, _params, next) => {
    if (topic === "client.document") handlers = next as unknown as SubscriptionHandlers<"client.document">;
    return { close() {}, restart() {}, input() {} };
  }) as import("./index").MachineSubscribe);
  const stopPeer = core.attachBackendSettings("peer", subscribe);
  handlers.snapshot({ key: "settings", value: { "editor.autosave": true }, updatedAt: 20 }, "20");
  handlers.event({ key: "settings", value: { "editor.autosave": false }, updatedAt: 10 }, "10");
  expect(core.readBackendSetting("editor.autosave", "peer")).toBe(true);
  stopPeer(); stop();
});

// Defects: Off read as zero days, a saved 14 dropped from the list, or a pluralized "1 days".
it("auto-archive choices keep Off, the ordinary durations and a saved custom one in order", async () => {
  const { autoArchiveChoices, autoArchiveLabel } = await import("./index");
  expect(autoArchiveChoices(7).map(autoArchiveLabel)).toEqual(["Off", "1 day", "7 days", "30 days"]);
  expect(autoArchiveChoices(null)).toEqual([null, 1, 7, 30]);
  expect(autoArchiveChoices(undefined)).toEqual([null, 1, 7, 30]);
  expect(autoArchiveChoices(14)).toEqual([null, 1, 7, 14, 30]);
  expect(autoArchiveChoices(90)).toEqual([null, 1, 7, 30, 90]);
});

it("a saved settings value and app document show at attach as stale, never as loaded, until the machine's snapshot replaces them", async () => {
  const { core, scheduler, source } = await setup();
  const runtime = await import("@minicode/host");
  const savedState = { revision: 99, settings: { "sessions.idleCompaction": false } } as unknown as SettingsState;
  const subscribe: import("./index").MachineSubscribe = (topic, params, handlers, env) => {
    if (topic === "settings") handlers.saved?.(savedState as never, 5);
    if (topic === "client.document") handlers.saved?.({ key: "settings", value: { "editor.autosave": true }, updatedAt: 3 } as never, 5);
    return runtime.host.subscribe(topic, params, handlers, { env });
  };
  const stop = core.attachBackendSettings(undefined, subscribe);
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(false);
  expect(core.readBackendSetting("editor.autosave")).toBe(true);
  expect(core.backendSettingsStale()).toBe(true);
  expect(core.backendSettingLoaded("sessions.idleCompaction")).toBe(false);
  await expect(core.writeBackendSetting({ key: "sessions.idleCompaction", value: true })).rejects.toThrow(/hasn't loaded yet/);
  scheduler.advance(0);
  expect(core.backendSettingsStale()).toBe(false);
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(true);
  expect(core.readBackendSetting("editor.autosave")).toBe(false);
  await source.call("settings.set", { key: "sessions.idleCompaction", value: false });
  scheduler.advance(0);
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(false);
  stop();
});

it("a saved value never replaces settings the machine already sent", async () => {
  const { core, scheduler, attach } = await setup();
  const stop = attach();
  scheduler.advance(0);
  const runtime = await import("@minicode/host");
  const late: import("./index").MachineSubscribe = (topic, params, handlers, env) => {
    if (topic === "settings") handlers.saved?.({ revision: 0, settings: { "sessions.idleCompaction": false } } as never, 1);
    return runtime.host.subscribe(topic, params, handlers, { env });
  };
  const again = core.attachBackendSettings(undefined, late);
  expect(core.readBackendSetting("sessions.idleCompaction")).toBe(true);
  expect(core.backendSettingsStale()).toBe(false);
  again(); stop();
});
