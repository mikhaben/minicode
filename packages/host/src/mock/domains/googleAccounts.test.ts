import { expect, it } from "vitest";
import type { AccountsSnapshot, UsageResult } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { WORLD } from "../world";

function setup() {
  const clock = createManualScheduler();
  const source = createMockHost({ scenario: "demo", scheduler: clock, validate: createWireValidator() });
  const values: AccountsSnapshot[] = [];
  const subscription = source.subscribe("accounts", { provider: "antigravity" }, { snapshot: value => values.push(value), event: value => values.push(value) });
  clock.advance(0);
  const placeRead = async () => {
    const result: UsageResult = await source.call("usage.get", { source: { kind: "place", provider: "antigravity", placeId: "default" } });
    return result.kind === "fetch" ? result.usage : undefined;
  };
  return { source, values, clock, placeRead, close: subscription.close };
}

it("the Google pool starts with a standard OAuth account and Gemini-only usage windows", async () => {
  const { values, placeRead, close } = setup();
  const snapshot = values[0];
  const place = snapshot.places[0];
  expect(place).toMatchObject({ id: "default", harness: "antigravity", spawnable: true, login: { accountId: "google-demo", kind: "oauth" } });
  expect(snapshot.accounts[0]).toMatchObject({
    id: "google-demo",
    provider: "antigravity",
    kind: "oauth",
    identityKey: "google/demo",
    identity: { name: "Alex Chen", email: "alex@example.com", plan: "Pro" },
  });
  const read = await placeRead();
  expect(read?.identityKey).toBe("google/demo");
  expect(read?.windows.map(window => ({ kind: window.kind, label: window.label }))).toEqual([
    { kind: "session", label: "5-hour" },
    { kind: "weekly", label: "Weekly" },
  ]);
  close();
});

it("a Gemini key running agy reports no quota and parking leaves default signed out", async () => {
  const { source, values, clock, placeRead, close } = setup();
  const key = await source.call("accounts.addToken", { provider: "antigravity", token: "AIza-synthetic" });
  await source.call("accounts.activate", { provider: "antigravity", accountId: key.id, placeId: "default" });
  clock.advance(0);
  const read = await placeRead();
  expect(read?.identityKey).toBe(key.identityKey);
  expect(read?.windows).toEqual([]);
  expect(read?.failure?.reason).toBe("notReported");
  await source.call("accounts.park", { provider: "antigravity", placeId: "default" });
  clock.advance(0);
  expect(values.at(-1)?.places[0].login ?? null).toBeNull();
  const signedOut = await placeRead();
  expect(signedOut?.failure?.reason).toBe("notSignedIn");
  close();
});

it("watched Google place usage refreshes automatically when the active login changes", async () => {
  const { source, clock, close } = setup();
  const reads: (UsageResult | null)[] = [];
  const watch = source.subscribe("usage", { source: { kind: "place", provider: "antigravity", placeId: "default" } }, { snapshot: value => reads.push(value), event: value => reads.push(value) });
  clock.advance(0);
  expect(reads[0]).toBeNull();
  const first = reads.at(-1);
  expect(first?.kind === "fetch" && first.usage.identityKey).toBe("google/demo");
  const seen = reads.length;
  await source.call("accounts.park", { provider: "antigravity", placeId: "default" });
  clock.advance(0);
  const [dropped, ...again] = reads.slice(seen);
  expect(dropped).toBeNull();
  const after = again.at(-1);
  expect(after?.kind === "fetch" && after.usage.failure?.reason).toBe("notSignedIn");
  watch.close();
  close();
});

it("text.run accepts Antigravity", async () => {
  const { source, clock, close } = setup();
  const started = await source.call("text.run", {
    harness: "antigravity",
    model: "antigravity:gemini-4-hydrogen",
    cwd: WORLD.demo[0].cwd,
    purpose: "commit",
    prompt: "Summarize this diff",
  }, { commandId: "agy-text-run" });
  expect(started).toEqual({ runId: "agy-text-run" });
  clock.advance(240);
  close();
});
