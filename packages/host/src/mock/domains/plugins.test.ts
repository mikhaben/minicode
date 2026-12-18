import { expect, it } from "vitest";
import { createManualScheduler, createMockHost, SCENARIO_NAMES } from "../index";
import { createWireValidator } from "../validate.testHelpers";

it("lists the fixture plugins with none enabled", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const result = await host.call("plugins.list", {});
  expect(result.folder).toBe("/synthetic/minicode/plugins");
  expect(result.truncated).toBe(false);
  expect(result.plugins.map(plugin => [plugin.id, plugin.enabled, plugin.changed])).toEqual([
    ["broken", false, false], ["ci-status", false, false], ["edited", false, true], ["git-dirty", false, false],
  ]);
  expect(result.plugins.find(plugin => plugin.id === "git-dirty")?.badges).toEqual([{ key: "changes", command: ["./changes.sh"] }]);
  expect(result.plugins.find(plugin => plugin.id === "ci-status")?.lastError).toEqual({
    at: expect.any(Number), badgeKey: "status", message: expect.any(String),
  });
  expect(result.plugins.find(plugin => plugin.id === "broken")).toMatchObject({
    digest: "", badges: [], problem: expect.any(String),
  });
  for (const plugin of result.plugins.filter(plugin => plugin.id !== "broken"))
    expect(plugin.digest).toMatch(/^[0-9a-f]{64}$/);
  expect((await host.call("settings.get", { keys: ["plugins.enabled"] })).values).toEqual([
    { key: "plugins.enabled", value: [{ id: "edited", digest: "0".repeat(64) }] },
  ]);
});

it("follows the enabled setting by id and digest", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const initial = await host.call("plugins.list", {});
  const git = initial.plugins.find(plugin => plugin.id === "git-dirty")!;
  await host.call("settings.set", { key: "plugins.enabled", value: [{ id: git.id, digest: git.digest }] });
  let result = await host.call("plugins.list", {});
  expect(result.plugins.find(plugin => plugin.id === git.id)).toMatchObject({ enabled: true, changed: false });
  expect(result.plugins.filter(plugin => plugin.enabled).map(plugin => plugin.id)).toEqual(["git-dirty"]);
  expect(result.plugins.find(plugin => plugin.id === "edited")).toMatchObject({ enabled: false, changed: false });
  await host.call("settings.set", { key: "plugins.enabled", value: [{ id: "ci-status", digest: git.digest }] });
  result = await host.call("plugins.list", {});
  expect(result.plugins.find(plugin => plugin.id === git.id)).toMatchObject({ enabled: false, changed: false });
  expect(result.plugins.find(plugin => plugin.id === "ci-status")).toMatchObject({ enabled: false, changed: true });
  await host.call("settings.set", { key: "plugins.enabled", value: [{ id: git.id, digest: "0".repeat(64) }] });
  result = await host.call("plugins.list", {});
  expect(result.plugins.find(plugin => plugin.id === git.id)).toMatchObject({ enabled: false, changed: true });
  expect(result.plugins.every(plugin => !plugin.enabled)).toBe(true);
  await host.call("settings.set", { key: "plugins.enabled", value: [] });
  result = await host.call("plugins.list", {});
  expect(result.plugins.every(plugin => !plugin.enabled && !plugin.changed)).toBe(true);
});

it("lists the setting values in use and refuses ones that don't fit", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const values = async () => {
    const { plugins } = await host.call("plugins.list", {});
    return plugins.find(plugin => plugin.id === "git-dirty")!.settings!.map(({ control }) => control.kind === "unknown" ? undefined : control.value);
  };
  const write = (settingId: string, value?: boolean | string, pluginId = "git-dirty") =>
    host.call("plugins.settings.set", { pluginId, settingId, value });
  expect(await values()).toEqual([true, "all", ""]);
  await Promise.all([write("short", false), write("scope", "staged")]);
  expect(await values()).toEqual([false, "staged", ""]);
  await expect(write("scope", "gone")).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(write("colour", "red")).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(write("short", true, "missing")).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(write("prefix", "x".repeat(1025))).rejects.toMatchObject({ wire: { code: "limit_exceeded" } });
  await expect(host.call("settings.set", { key: "plugins.settings", value: {} })).rejects.toMatchObject({
    wire: { code: "bad_request", reason: "use_plugins_settings_set" },
  });
  await write("short");
  expect(await values()).toEqual([true, "staged", ""]);
});

it("validates against the wire schema", async () => {
  const validate = createWireValidator();
  for (const scenario of SCENARIO_NAMES) {
    const host = createMockHost({ scenario, scheduler: createManualScheduler(), validate });
    const result = await host.call("plugins.list", {});
    expect(validate("#/methods/plugins.list/result", result)).toBeNull();
    if (scenario === "empty") {
      expect(result.plugins).toEqual([]);
      expect((await host.call("settings.get", { keys: ["plugins.enabled"] })).values).toEqual([
        { key: "plugins.enabled", value: [] },
      ]);
    }
    const git = result.plugins.find(plugin => plugin.id === "git-dirty");
    if (git) {
      await host.call("settings.set", { key: "plugins.enabled", value: [{ id: git.id, digest: git.digest }] });
      const enabled = await host.call("plugins.list", {});
      expect(validate("#/methods/plugins.list/result", enabled)).toBeNull();
      expect(enabled.plugins.find(plugin => plugin.id === git.id)?.enabled).toBe(true);
    }
  }
});
