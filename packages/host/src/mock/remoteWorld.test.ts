import { expect, it } from "vitest";
import type { AccountsSnapshot, SettingsState } from "@minicode/protocol";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";

const REMOTE = { env: "mock-remote" };

function host() {
  const scheduler = createManualScheduler();
  return Object.assign(createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }), { scheduler });
}

function accounts(mock: ReturnType<typeof host>, options?: { env: string }) {
  const seen: AccountsSnapshot[] = [];
  const subscription = mock.subscribe("accounts", { provider: "claude" }, { snapshot: (value) => seen.push(value), event: (value) => seen.push(value) }, options);
  mock.scheduler.advance(0);
  subscription.close();
  return seen.at(-1)!;
}

// Catches a remote env that falls back to this computer's pool, usage or CLIs.
it("a forwarded accounts read returns the remote world's logins", async () => {
  const mock = host();
  const remote = accounts(mock, REMOTE);
  const local = accounts(mock);
  expect(remote.accounts.map((account) => account.id)).toEqual(["gateway-ops", "gateway-token"]);
  expect(remote.places[0]!.path).toBe("/home/demo/.claude");
  expect(local.accounts.map((account) => account.id)).not.toContain("gateway-ops");

  const usage = (env?: string) =>
    mock.call("usage.get", { source: { kind: "place", provider: "claude", placeId: "default" } }, env ? { env } : {});
  const session = async (env?: string) => {
    const result = await usage(env);
    return result.kind === "fetch" ? result.usage.windows[0]?.usedPercent : undefined;
  };
  expect(await session(REMOTE.env)).toBe(9);
  expect(await session()).toBe(18);

  expect((await mock.call("providers.inspect", { provider: "claude" }, REMOTE)).path).toBe("/home/demo/.local/bin/claude");
  expect((await mock.call("providers.inspect", { provider: "claude" })).path).toBe("/mock/bin/claude");
});

// Catches one settings store shared by both machines.
it("a settings write to the remote world leaves this computer's value", async () => {
  const mock = host();
  const hooks = async (env?: string) =>
    (await mock.call("settings.get", { keys: ["providers.claudeHooks"] }, env ? { env } : {})).values[0]!.value;
  expect(await hooks(REMOTE.env)).toBe(false);
  expect(await hooks()).toBe(true);

  const local: SettingsState[] = [];
  const subscription = mock.subscribe("settings", {}, { snapshot: (value) => local.push(value), event: (value) => local.push(value) });
  mock.scheduler.advance(0);
  await mock.call("settings.set", { key: "providers.claudeHooks", value: true }, REMOTE);
  await mock.call("settings.set", { key: "accounts.manageCredentials", value: true }, REMOTE);
  mock.scheduler.advance(0);
  subscription.close();

  expect(await hooks(REMOTE.env)).toBe(true);
  const manage = await mock.call("settings.get", { keys: ["accounts.manageCredentials"] });
  expect(manage.values[0]!.value).toBe(false);
  expect(local).toHaveLength(1);
});
