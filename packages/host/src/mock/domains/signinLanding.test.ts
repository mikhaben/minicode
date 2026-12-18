import { expect, it } from "vitest";
import type { AccountProvider, AccountsSnapshot, SignInProgress } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function setup() {
  const clock = createManualScheduler();
  const source = createMockHost({ scenario: "demo", scheduler: clock, validate: createWireValidator() });
  clock.advance(0);
  const pools: Partial<Record<AccountProvider, AccountsSnapshot>> = {};
  for (const provider of ["claude", "codex", "opencode", "antigravity"] as const)
    source.subscribe("accounts", { provider }, { snapshot: value => { pools[provider] = value; }, event: value => { pools[provider] = value; } });
  const states: SignInProgress[] = [];
  for (const provider of ["claude", "codex", "antigravity"] as const)
    source.subscribe("accounts.signin", { provider }, { snapshot: value => { if (value) states.push(value); }, event: value => { if (value) states.push(value); } });
  clock.advance(0);
  return { clock, source, pools, states };
}

async function signInGoogle({ clock, source }: ReturnType<typeof setup>) {
  const started = await source.call("accounts.signin.start", { provider: "antigravity", flow: "code" });
  clock.advance(100);
  await source.call("accounts.signin.code", { signinId: started.signinId, code: "4/0synthetic-code" });
  clock.advance(100); clock.advance(100); clock.advance(100);
  return started;
}

it("a sign-in lands active in an empty default place, as the daemon lands it", async () => {
  const world = setup();
  await world.source.call("accounts.park", { provider: "codex", placeId: "default", force: true });
  const started = await world.source.call("accounts.signin.start", { provider: "codex", flow: "device" });
  world.clock.advance(5000); world.clock.advance(100); world.clock.advance(100);
  const landed = world.states.filter(state => state.signinId === started.signinId).at(-1)!;
  expect(landed).toMatchObject({ state: "succeeded" });
  expect(landed.error ?? null).toBeNull();
  expect(world.pools.codex!.accounts.find(account => account.id === landed.accountId)?.placeIds).toEqual(["default"]);
  expect(world.pools.codex!.places.find(place => place.id === "default")?.login?.accountId).toBe(landed.accountId);
});

it("a Google sign-in leaves the active login in place and lands parked", async () => {
  const world = setup();
  const key = await world.source.call("accounts.addToken", { provider: "antigravity", token: "synthetic-gemini-key" });
  await world.source.call("accounts.activate", { provider: "antigravity", accountId: key.id, placeId: "default", force: true });
  const started = await signInGoogle(world);
  const landed = world.states.filter(state => state.signinId === started.signinId).at(-1)!;
  expect(landed).toMatchObject({ state: "succeeded" });
  expect(world.pools.antigravity!.places.find(place => place.id === "default")?.login?.accountId).toBe(key.id);
  expect(world.pools.antigravity!.accounts.find(account => account.id === landed.accountId)?.placeIds).toEqual([]);
});

it("a Google code sign-in goes waiting → exchanging → adopting → succeeded once each", async () => {
  const world = setup();
  const started = await signInGoogle(world);
  const steps = world.states.filter(state => state.signinId === started.signinId).map(state => state.state);
  expect(steps.filter(state => state !== "waiting")).toEqual(["exchanging", "adopting", "succeeded"]);
});

it("a Google loopback sign-in returns its link immediately locally and refuses remote loopback", async () => {
  const world = setup();
  const started = await world.source.call("accounts.signin.start", { provider: "antigravity", flow: "loopback" });
  expect(started.flow).toBe("loopback");
  expect(started.url).toContain("redirect_uri=http%3A%2F%2F127.0.0.1%3A51121%2Foauth-callback");
  world.clock.advance(5000); world.clock.advance(100); world.clock.advance(100);
  const landed = world.states.filter(state => state.signinId === started.signinId).at(-1)!;
  expect(landed).toMatchObject({ state: "succeeded" });
  await expect(world.source.call("accounts.signin.start", { provider: "antigravity", flow: "loopback" }, { env: "mock-remote" }))
    .rejects.toMatchObject({ wire: { reason: "loopback_not_local" } });
});

it("signing a login in again by code renews that login", async () => {
  const world = setup();
  const before = world.pools.claude!.accounts.map(account => account.id);
  const started = await world.source.call("accounts.signin.start", { provider: "claude", flow: "code", accountId: "parked" });
  expect(started.accountId).toBe("parked");
  await world.source.call("accounts.signin.code", { signinId: started.signinId, code: "abc#def" });
  world.clock.advance(100); world.clock.advance(100);
  expect(world.states.filter(state => state.signinId === started.signinId).at(-1)).toMatchObject({ state: "succeeded", accountId: "parked" });
  expect(world.pools.claude!.accounts.map(account => account.id)).toEqual(before);
});

it("an OpenCode key added to an OpenCode without an active key is activated", async () => {
  const world = setup();
  await world.source.call("accounts.park", { provider: "opencode", placeId: "default", force: true });
  const added = await world.source.call("accounts.addToken", { provider: "opencode", token: "synthetic-go-key" });
  expect(added.placeIds).toEqual(["default"]);
  const parked = await world.source.call("accounts.addToken", { provider: "opencode", token: "synthetic-second-key" });
  expect(parked.placeIds).toEqual([]);
});

it("a Google reset checks the Google login, not Codex's", async () => {
  const world = setup();
  await world.source.call("accounts.park", { provider: "antigravity", placeId: "default", force: true });
  const started = await signInGoogle(world);
  const identityKey = world.pools.antigravity!.accounts.find(account => account.id === world.states.filter(state => state.signinId === started.signinId).at(-1)!.accountId)!.identityKey;
  const params = { provider: "antigravity" as const, accountId: "default", creditId: "google-grant", idempotencyKey: "google-one" };
  await expect(world.source.call("usage.codex.consumeResetCredit", { ...params, expectedIdentityKey: "wrong" }))
    .rejects.toMatchObject({ wire: { reason: "google_login_changed" } });
  expect(await world.source.call("usage.codex.consumeResetCredit", { ...params, idempotencyKey: "google-two", expectedIdentityKey: identityKey })).toBe("reset");
});

it("an Antigravity path override names agy", async () => {
  const { source } = setup();
  expect(await source.call("providers.inspect", { provider: "antigravity", binaryPath: "/opt/bin/agy" })).toMatchObject({ path: "/opt/bin/agy" });
  await expect(source.call("providers.inspect", { provider: "antigravity", binaryPath: "/opt/bin/antigravity" }))
    .rejects.toMatchObject({ wire: { reason: "harness_binary_invalid" } });
});
