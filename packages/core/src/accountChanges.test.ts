import { expect, it, vi } from "vitest";
import type { AccountsSnapshot, AccountView, UsageReport } from "@minicode/protocol";
import { changePlace, refreshAccounts, resetRequest } from "./accountChanges";
import { accountStoreWriter, forgetAccounts, readAccounts, readUsage } from "./accounts";
import { providerLoginsView } from "./accountsView";

const ACCOUNT = (id: string, placeIds: string[], extra: Partial<AccountView> = {}) =>
  ({ id, provider: "claude", kind: "oauth", identityKey: `claude/${id}`, placeIds, pooled: !placeIds.length, status: "ok", createdAt: 0, ...extra }) as AccountView;
const SNAPSHOT = {
  manager: { status: "managing" },
  places: [{ id: "default", provider: "claude", harness: "claude", path: "/synthetic/.claude", native: true, label: ".claude", spawnable: true, liveSessions: 0, login: { accountId: "active", kind: "oauth" } }],
  accounts: [ACCOUNT("active", ["default"]), ACCOUNT("parked", [])],
} as AccountsSnapshot;
const IN_USE = Object.assign(new Error("A chat runs on this login"), { wire: { reason: "account_in_use" } });

it("keeps newer account and usage events when a manual refresh finishes late", async () => {
  const env = "refresh-race", writer = accountStoreWriter(env);
  const newer = { ...SNAPSHOT, accounts: SNAPSHOT.accounts.slice(0, 1) };
  const source = { kind: "place", provider: "claude", placeId: "default" } as const;
  const call = vi.fn(async (method: string, params: { provider?: string }) => {
    if (method === "accounts.keepAlive") {
      if (params.provider !== "claude") return { ...SNAPSHOT, accounts: [] };
      writer.setAccounts("claude", { snapshot: newer, error: null });
      return SNAPSHOT;
    }
    writer.setUsage(source, { windows: [], resets: [], identityKey: "new" });
    return { kind: "fetch", usage: { windows: [], resets: [], identityKey: "old" } };
  });
  try {
    await refreshAccounts(call as never, env);
    expect(readAccounts(env).claude?.snapshot).toBe(newer);
    expect(readUsage(env)["claude:default"]?.identityKey).toBe("new");
    expect(call.mock.calls.filter(([method]) => method === "usage.get")).toEqual([["usage.get", { source }, { env }]]);
  } finally { forgetAccounts(env); }
});

function change(call: ReturnType<typeof vi.fn>, liveSessions = 0) {
  const snapshot = { ...SNAPSHOT, places: SNAPSHOT.places.map(place => ({ ...place, liveSessions })) } as AccountsSnapshot;
  const view = providerLoginsView("claude", snapshot, {}, {});
  return { call: call as never, env: "synthetic-machine", view, login: view.logins[1]!, action: "activate" as const, placeId: "default" };
}

it("asks before stopping running sessions, and asks again when a chat started after the read", async () => {
  const call = vi.fn().mockRejectedValueOnce(IN_USE).mockResolvedValue({});
  const ask = vi.fn().mockResolvedValue("stop");
  expect(await changePlace(change(call), ask)).toBe(true);
  expect(ask).toHaveBeenCalledWith({ count: 1, keepable: false, refusal: IN_USE });
  expect(call.mock.calls.map(([, params]) => params)).toEqual([
    { provider: "claude", accountId: "parked", placeId: "default", force: false, keepRunning: false },
    { provider: "claude", accountId: "parked", placeId: "default", force: true, keepRunning: false },
  ]);

  const asked = vi.fn().mockResolvedValue(undefined), untouched = vi.fn();
  expect(await changePlace(change(untouched, 2), asked)).toBe(false);
  expect(asked).toHaveBeenCalledWith({ count: 2, keepable: false });
  expect(untouched).not.toHaveBeenCalled();
});

it("sends a picked choice as it was picked and does not retry a forced refusal", async () => {
  const call = vi.fn().mockRejectedValue(IN_USE), ask = vi.fn();
  await expect(changePlace(change(call, 2), ask, "stop")).rejects.toBe(IN_USE);
  expect(ask).not.toHaveBeenCalled();
  expect(call.mock.calls.map(([, params]) => (params as { force: boolean }).force)).toEqual([true]);
});

it("keys a reset by the read it was offered from and ignores a read for another login", () => {
  const read = (fetchedAt: number, identityKey = "claude/active"): Record<string, UsageReport> =>
    ({ "claude:default": { windows: [], resets: [{ id: "grant", title: "Reset", expiresAt: 9 }], fetchedAt, identityKey } as UsageReport });
  const first = resetRequest("m", "claude", SNAPSHOT, read(100), "active");
  expect(first?.params).toEqual({ provider: "claude", accountId: "default", creditId: "grant", expectedIdentityKey: "claude/active", idempotencyKey: "m:active:grant:100" });
  expect(resetRequest("m", "claude", SNAPSHOT, read(100), "active")?.params.idempotencyKey).toBe(first?.params.idempotencyKey);
  expect(resetRequest("m", "claude", SNAPSHOT, read(200), "active")?.params.idempotencyKey).not.toBe(first?.params.idempotencyKey);
  expect(resetRequest("m", "claude", SNAPSHOT, read(100, "claude/parked"), "active")).toBeNull();
});
