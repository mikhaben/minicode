import { expect, it } from "vitest";
import type { AccountProvider, AccountsSnapshot } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function setup() {
  const clock = createManualScheduler();
  const source = createMockHost({ scenario: "demo", scheduler: clock, validate: createWireValidator() });
  const snapshots = (provider: AccountProvider, env?: string) => {
    const values: AccountsSnapshot[] = [];
    const subscription = source.subscribe("accounts", { provider }, { snapshot: value => values.push(value), event: value => values.push(value) }, { env });
    clock.advance(0);
    return { values, close: subscription.close };
  };
  return { clock, source, snapshots };
}

it("public rotation controls publish provider snapshots and preserve independent provider/account fields per machine", async () => {
  const { source, snapshots, clock } = setup();
  const local = snapshots("claude");
  const remote = snapshots("claude", "mock-remote");
  expect(local.values[0].rotation).toEqual({ enabled: false, excludedAccountIds: [], state: "off" });
  await Promise.all([
    source.call("accounts.rotation.set", { kind: "provider", provider: "claude", enabled: true }),
    source.call("accounts.rotation.set", { kind: "provider", provider: "codex", enabled: true }),
    source.call("accounts.rotation.set", { kind: "account", provider: "claude", accountId: "parked", included: false }),
  ]);
  clock.advance(0);
  const { values } = await source.call("settings.get", { keys: ["accounts.autoRotate", "accounts.rotationExcluded"] });
  expect(values).toEqual([
    { key: "accounts.autoRotate", value: { antigravity: false, claude: true, codex: true, opencode: false } },
    { key: "accounts.rotationExcluded", value: ["parked"] },
  ]);
  expect(local.values.at(-1)?.rotation).toEqual({ enabled: true, excludedAccountIds: ["parked"], state: "observing" });
  expect(local.values.at(-1)?.accounts.some(account => account.id === "parked")).toBe(true);
  expect(remote.values.at(-1)?.rotation?.enabled).toBe(false);
  const updated = await source.call("accounts.rotation.set", { kind: "account", provider: "claude", accountId: "parked", included: true });
  expect(updated.rotation?.excludedAccountIds).toEqual([]);
  expect(updated.rotation?.enabled).toBe(true);
  local.close(); remote.close();
});

it("invalid account/provider and generic setting writes fail without changing rotation configuration", async () => {
  const { source } = setup();
  await expect(source.call("accounts.rotation.set", { kind: "account", provider: "codex", accountId: "parked", included: false }))
    .rejects.toMatchObject({ wire: { code: "not_found" } });
  await expect(source.call("accounts.rotation.set", { kind: "provider", provider: "unknown", enabled: true }))
    .rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(source.call("settings.set", { key: "accounts.autoRotate", value: { claude: true } }))
    .rejects.toMatchObject({ wire: { code: "bad_request", reason: "use_rotation_set" } });
  await expect(source.call("settings.set", { key: "accounts.rotationExcluded", value: ["parked"] }))
    .rejects.toMatchObject({ wire: { code: "bad_request", reason: "use_rotation_set" } });
  expect((await source.call("settings.get", { keys: ["accounts.autoRotate", "accounts.rotationExcluded"] })).values).toEqual([
    { key: "accounts.autoRotate", value: { antigravity: false, claude: false, codex: false, opencode: false } },
    { key: "accounts.rotationExcluded", value: [] },
  ]);
});
