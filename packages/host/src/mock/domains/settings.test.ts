import { expect, it } from "vitest";
import type { SettingKey, SettingsState } from "@minicode/protocol";
import schema from "@minicode/protocol/schema";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";

it.each(["demo", "empty", "stress"] as const)("%s serves every wire key, ordered reads and whole-state revision updates", async (scenario) => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario, scheduler, validate: createWireValidator() });
  const states: SettingsState[] = [];
  const sub = host.subscribe("settings", {}, {
    snapshot: (state) => states.push(state), event: (state) => states.push(state),
  });
  expect(states).toEqual([]);
  scheduler.advance(0);
  expect(Object.keys(states[0].settings).sort()).toEqual(Object.keys(schema.$defs.Settings.properties).sort());
  expect(await host.call("settings.get", { keys: ["accounts.manageCredentials", "providers.claudeHooks", "accounts.manageCredentials"] }))
    .toEqual({ values: [
      { key: "accounts.manageCredentials", value: false }, { key: "providers.claudeHooks", value: true },
      { key: "accounts.manageCredentials", value: false },
    ] });
  const result = await host.call("settings.set", { key: "accounts.manageCredentials", value: true });
  expect(result).toEqual({ saved: { key: "accounts.manageCredentials", value: true }, revision: states[0].revision + 1 });
  scheduler.advance(0);
  expect(states).toHaveLength(2);
  expect(states[1].revision).toBe(result.revision);
  expect(states[1].settings["accounts.manageCredentials"]).toBe(true);
  expect(states[0].settings["accounts.manageCredentials"]).toBe(false);
  expect(states[1].settings["providers.claudeHooks"]).toBe(true);
  host.simulateReconnect(); scheduler.advance(0);
  expect(states[2]).toEqual(states[1]);
  sub.close();
});

it.each(["demo", "empty", "stress"] as const)("%s defaults idle compaction on and publishes edits", async (scenario) => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario, scheduler, validate: createWireValidator() });
  const states: SettingsState[] = [];
  const sub = host.subscribe("settings", {}, {
    snapshot: (state) => states.push(state), event: (state) => states.push(state),
  });
  scheduler.advance(0);
  expect(await host.call("settings.get", { keys: ["sessions.idleCompaction"] }))
    .toEqual({ values: [{ key: "sessions.idleCompaction", value: true }] });
  const saved = await host.call("settings.set", { key: "sessions.idleCompaction", value: false });
  expect(saved.saved).toEqual({ key: "sessions.idleCompaction", value: false });
  scheduler.advance(0);
  expect(states.map(state => state.settings["sessions.idleCompaction"])).toEqual([true, false]);
  host.simulateReconnect(); scheduler.advance(0);
  expect(states[2].settings["sessions.idleCompaction"]).toBe(false);
  sub.close();
});

it("unknown setting keys fail bad_request even without the optional validator", async () => {
  const host = createMockHost({ scenario: "empty", scheduler: createManualScheduler() });
  await expect(host.call("settings.get", { keys: ["no.such.key" as SettingKey] }))
    .rejects.toMatchObject({ wire: { code: "bad_request", message: expect.stringContaining("no.such.key") } });
  await expect(host.call("settings.set", { key: "no.such.key", value: false } as never))
    .rejects.toMatchObject({ wire: { code: "bad_request" } });
  expect(await host.call("settings.get", { keys: ["accounts.manageCredentials"] }))
    .toEqual({ values: [{ key: "accounts.manageCredentials", value: false }] });
});

it("a malformed setting value is rejected by wire validation before a revision or event changes", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  const changed: SettingsState[] = [];
  host.subscribe("settings", {}, { snapshot: (state) => changed.push(state), event: (state) => changed.push(state) });
  scheduler.advance(0);
  await expect(host.call("settings.set", { key: "accounts.manageCredentials", value: "true" } as never))
    .rejects.toMatchObject({ wire: { code: "bad_request" } });
  scheduler.advance(0);
  expect(changed).toHaveLength(1);
  expect(changed[0].revision).toBe(0);
});

// Plan 2026-10-30-auto-archive task 1.3. Defects: the mock accepts what the daemon refuses, or names another limit.
it.each(["sessions.autoArchiveDays.minicode", "sessions.autoArchiveDays.minibot"] as const)("%s refuses 0 and over ten years, and saves a day count or off", async key => {
  const host = createMockHost({ scenario: "empty", scheduler: createManualScheduler() });
  await expect(host.call("settings.set", { key, value: 0 })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(host.call("settings.set", { key, value: 3651 })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "auto_archive_days=3650, asked for 3651", limit: { name: "auto_archive_days", max: 3650, actual: 3651 } } });
  expect((await host.call("settings.set", { key, value: 30 })).saved).toEqual({ key, value: 30 });
  expect((await host.call("settings.set", { key, value: null })).saved).toEqual({ key, value: null });
});

// Backend model-fallback plan D401. Defects: the mock accepts a list the daemon refuses, or names another limit.
it("models.fallbacks refuses a sixth entry and an empty model, and saves an ordered list", async () => {
  const host = createMockHost({ scenario: "empty", scheduler: createManualScheduler() });
  const entry = (index: number) => ({ harness: "pi", model: `pi:m${index}` });
  await expect(host.call("settings.set", { key: "models.fallbacks", value: Array.from({ length: 6 }, (_, index) => entry(index)) }))
    .rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "setting models.fallbacks: too many fallback models. models_fallbacks=5, asked for 6", limit: { name: "models_fallbacks", max: 5, actual: 6 } } });
  await expect(host.call("settings.set", { key: "models.fallbacks", value: [{ harness: "pi", model: "" }] })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  const list = [entry(1), entry(0)];
  expect((await host.call("settings.set", { key: "models.fallbacks", value: list })).saved).toEqual({ key: "models.fallbacks", value: list });
});

it("worktree policies round trip on the chosen machine and reject unsafe values", async () => {
  const host = createMockHost({ scenario: "empty", scheduler: createManualScheduler(), validate: createWireValidator() });
  expect((await host.call("settings.get", { keys: ["worktrees.keepLocalChanges", "worktrees.keepUnpushed"] })).values).toEqual([
    { key: "worktrees.keepLocalChanges", value: "uncommitted-changes" },
    { key: "worktrees.keepUnpushed", value: true },
  ]);
  expect((await host.call("settings.set", { key: "worktrees.branchNamingMode", value: "semantic" })).saved).toEqual({ key: "worktrees.branchNamingMode", value: "semantic" });
  await expect(host.call("settings.set", { key: "worktrees.inactiveDays", value: 0 })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(host.call("settings.set", { key: "worktrees.settledDays", value: 3651 })).rejects.toMatchObject({ wire: { code: "limit_exceeded" } });
  await expect(host.call("settings.set", { key: "worktrees.branchPrefix", value: "../main" })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  expect((await host.call("settings.set", { key: "worktrees.settledDays", value: 0 })).saved).toEqual({ key: "worktrees.settledDays", value: 0 });
  await expect(host.call("worktrees.cleanup", { apply: true })).rejects.toMatchObject({ wire: { reason: "mock_cleanup_unsupported" } });
});
