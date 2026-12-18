import { expect, it } from "vitest";
import type { AccountsSnapshot, SignInProgress } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function setup(scenario: "demo" | "empty" | "stress" = "demo") {
  const clock = createManualScheduler();
  const source = createMockHost({ scenario, scheduler: clock, validate: createWireValidator() });
  clock.advance(0);
  return { clock, source };
}

function follow(source: ReturnType<typeof setup>["source"], provider: "claude" | "codex") {
  const states: (SignInProgress | null)[] = [];
  const subscription = source.subscribe("accounts.signin", { provider }, {
    snapshot: (value) => states.push(value),
    event: (value) => states.push(value),
  });
  return { states, close: () => subscription.close() };
}

// Defect: two sign-ins of one provider race to write the same login.
it("signin.start refuses signin_running while one runs, and a device sign-in goes waiting → exchanging → succeeded", async () => {
  const { clock, source } = setup();
  const progress = follow(source, "codex");
  clock.advance(0);
  const started = await source.call("accounts.signin.start", { provider: "codex", flow: "device" });
  expect(started).toMatchObject({ state: "waiting", flow: "device", url: "https://auth.openai.com/codex/device" });
  expect(started.userCode).toBeTruthy();
  await expect(source.call("accounts.signin.start", { provider: "codex", flow: "device" }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "signin_running" } });
  clock.advance(5000);
  clock.advance(100);
  clock.advance(100);
  const states = progress.states.map((value) => value?.state ?? null);
  expect(states).toEqual([null, "waiting", "exchanging", "adopting", "succeeded"]);
  const accountId = progress.states.at(-1)!.accountId!;
  let pool: { accounts: { id: string; placeIds: string[] }[] } | undefined;
  source.subscribe("accounts", { provider: "codex" }, { snapshot: (value) => { pool = value; }, event: () => {} });
  clock.advance(0);
  expect(pool!.accounts.find((account) => account.id === accountId)?.placeIds).toEqual([]);
  progress.close();
});

// Defect: a code is sent to a sign-in that shows its own code on the provider's page.
it("signin.code refuses not_a_code_flow, and a rejected code ends the sign-in", async () => {
  const { source } = setup();
  const device = await source.call("accounts.signin.start", { provider: "codex", flow: "device" });
  await expect(source.call("accounts.signin.code", { signinId: device.signinId, code: "abc#def" }))
    .rejects.toMatchObject({ wire: { code: "bad_request", reason: "not_a_code_flow" } });
  const claude = await source.call("accounts.signin.start", { provider: "claude", flow: "code" });
  expect(await source.call("accounts.signin.code", { signinId: claude.signinId, code: "rejected#state" }))
    .toMatchObject({ state: "failed", reason: "code_rejected" });
});

// Defect: a cancel after the exchange started drops a login the provider already granted.
it("signin.cancel refuses signin_committing once the code is traded, and the login lands", async () => {
  const { clock, source } = setup();
  const started = await source.call("accounts.signin.start", { provider: "claude", flow: "code" });
  await source.call("accounts.signin.code", { signinId: started.signinId, code: "abc#def" });
  await expect(source.call("accounts.signin.cancel", { signinId: started.signinId }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "signin_committing" } });
  const progress = follow(source, "claude");
  clock.advance(100);
  clock.advance(100);
  expect(progress.states.at(-1)).toMatchObject({ state: "succeeded" });
  progress.close();
});

it("a waiting sign-in cancels, and an unapproved device code expires after 900 s", async () => {
  const { clock, source } = setup("stress");
  const loopback = source.call("accounts.signin.start", { provider: "codex", flow: "loopback" });
  await expect(loopback).rejects.toMatchObject({ wire: { code: "unavailable", reason: "port_in_use" } });
  const claude = await source.call("accounts.signin.start", { provider: "claude", flow: "loopback" });
  expect(await source.call("accounts.signin.cancel", { signinId: claude.signinId })).toMatchObject({ state: "cancelled" });
  const device = follow(source, "codex");
  await source.call("accounts.signin.start", { provider: "codex", flow: "device" });
  clock.advance(899_999);
  expect(device.states.at(-1)).toMatchObject({ state: "waiting" });
  clock.advance(1);
  expect(device.states.at(-1)).toMatchObject({ state: "expired", reason: "timeout" });
  device.close();
});

it("another machine can't use the loopback flow", async () => {
  const { source } = setup();
  await expect(source.call("accounts.signin.start", { provider: "claude", flow: "loopback" }, { env: "mock-remote" }))
    .rejects.toMatchObject({ wire: { code: "bad_request", reason: "loopback_not_local" } });
  expect(await source.call("accounts.signin.start", { provider: "claude", flow: "code" }, { env: "mock-remote" }))
    .toMatchObject({ state: "waiting", flow: "code" });
});

// Defect: one OpenCode key enters the pool twice.
it("an OpenCode key joins the pool once, shown by its last four characters", async () => {
  const { source } = setup();
  const added = await source.call("accounts.addToken", { provider: "opencode", token: "sk-go-abcd1234" });
  expect(added).toMatchObject({ provider: "opencode", kind: "key", keyHint: "1234", placeIds: [] });
  await expect(source.call("accounts.addToken", { provider: "opencode", token: "sk-go-abcd1234" }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "token_exists" } });
  await expect(source.call("accounts.addToken", { provider: "opencode", token: "rejected-key" }))
    .rejects.toMatchObject({ wire: { code: "bad_request" } });
  const activated = await source.call("accounts.activate", { provider: "opencode", accountId: added.id, placeId: "default", force: false });
  expect(activated.displaced).toMatchObject({ id: "opencode-demo", placeIds: [] });
});

// Defect: the mock refuses keepRunning on a token change, stops its sessions anyway, or lets it
// through on a change that rewrites the folder's login, unlike the daemon (backend D271).
it("a setup token change can keep the folder's sessions running; a login rewrite can't", async () => {
  const { clock, source } = setup();
  let latest: AccountsSnapshot | undefined;
  source.subscribe("accounts", { provider: "claude" }, {
    snapshot: (value) => (latest = value),
    event: (value) => (latest = value),
  });
  const live = async () => {
    clock.advance(0);
    return latest!.places.find((place) => place.id === "default")!;
  };
  const token = await source.call("accounts.addToken", { provider: "claude", token: "sk-ant-oat01-keep-running" });
  await expect(source.call("accounts.activate", { provider: "claude", accountId: token.id, placeId: "default", force: false }))
    .rejects.toMatchObject({ wire: { code: "busy", reason: "account_in_use" } });
  await source.call("accounts.activate", { provider: "claude", accountId: token.id, placeId: "default", force: false, keepRunning: true });
  expect(await live()).toMatchObject({ liveSessions: 2, login: { accountId: token.id, kind: "token" } });
  await source.call("accounts.park", { provider: "claude", placeId: "default", force: false, keepRunning: true });
  expect(await live()).toMatchObject({ liveSessions: 2, login: { accountId: "demo", kind: "oauth" } });
  await expect(source.call("accounts.park", { provider: "claude", placeId: "default", force: false, keepRunning: true }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "keep_running_unsupported" } });
  await expect(source.call("accounts.activate", { provider: "claude", accountId: "parked", placeId: "default", force: false, keepRunning: true }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "keep_running_unsupported" } });
  expect(await live()).toMatchObject({ liveSessions: 2, login: { accountId: "demo" } });
});
