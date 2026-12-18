import { afterEach, expect, it } from "vitest";
import { configureHost, type HostDataSource } from "@minicode/host";
import { createManualScheduler, createMockHost } from "@minicode/host/mock";
import type { AccountsSnapshot } from "@minicode/protocol";
import {
  accountStoreWriter, forgetAccounts, readAccounts, rotationAccounts, rotationControlIssue,
  rotationLineText, rotationRow, rotationStatus, rotationSwap, setAccountRotation,
} from "./index";

const snapshot = (ids: string[]): AccountsSnapshot => ({
  places: [], manager: { status: "managing" },
  accounts: ids.map(id => ({ id, provider: "claude", kind: "oauth", identityKey: id, placeIds: [], pooled: true, status: "ok", createdAt: 0 })),
});
afterEach(() => { forgetAccounts("a"); forgetAccounts("b"); forgetAccounts(undefined); });

it("counts all distinct records, even excluded ones, never their duplicate places", () => {
  const state = snapshot(["one", "one"]);
  state.accounts[0].placeIds = ["default", "@pi"];
  expect(rotationAccounts(undefined)).toEqual([]);
  expect(rotationAccounts(state)).toHaveLength(1);
  state.accounts.push(snapshot(["two"]).accounts[0]);
  state.rotation = { enabled: false, excludedAccountIds: ["one", "two"], state: "off" };
  expect(rotationAccounts(state).map(account => account.id)).toEqual(["one", "two"]);
});

it("shows a failed resume as waiting with the error and a retry time, not a tool wait", () => {
  const state = snapshot(["one", "two"]);
  state.rotation = { enabled: true, excludedAccountIds: [], state: "waiting", error: "Resume refused", nextResumeAt: 1800000000000 };
  expect(rotationStatus(state.rotation)).toBe("Waiting");
  const words = rotationLineText(rotationRow(state)!.line, 1800000000000, "24h");
  expect(words).toContain("Waiting · Resume refused · next attempt");
  expect(words).not.toContain("tool");
});

it("missing rotation is not a capability gate, but stale accounts and credential ownership prevent editing", () => {
  const state = snapshot(["one", "two"]);
  expect(rotationControlIssue({ snapshot: state, error: null })).toBeNull();
  expect(rotationControlIssue(undefined)).toBe("Loading accounts");
  expect(rotationControlIssue({ snapshot: state, error: "Offline" })).toBe("Offline");
  state.manager = { status: "managedElsewhere", namespace: "dev" };
  expect(rotationControlIssue({ snapshot: state, error: null })).toBe("Credentials managed by dev");
  state.manager = { status: "unmanaged" };
  expect(rotationControlIssue({ snapshot: state, error: null })).toBe("Turn on Manage credentials to edit auto-rotate");
  expect(rotationControlIssue({ snapshot: state, error: null }, "Auto-rotate requires managed credentials")).toBe("Auto-rotate requires managed credentials");
  expect(rotationStatus({ enabled: true, excludedAccountIds: [], state: "waiting" })).toBe("Waiting for tools");
  expect(rotationStatus({ enabled: true, excludedAccountIds: [], state: "resuming" })).toBe("Resuming conversations");
});

it("provider and account edits call the public atomic API on the captured machine; a late reply never changes another machine", async () => {
  const source = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const calls: { method: string; params: unknown; env?: string }[] = [];
  let finish!: (value: AccountsSnapshot) => void;
  const delayed = new Promise<AccountsSnapshot>(resolve => { finish = resolve; });
  const host: HostDataSource = Object.create(source);
  host.call = ((method, params, options) => {
    calls.push({ method, params, env: options?.env });
    return delayed;
  }) as HostDataSource["call"];
  configureHost(host);
  accountStoreWriter("a").setAccounts("claude", { snapshot: snapshot(["one", "two"]), error: null });
  accountStoreWriter("b").setAccounts("claude", { snapshot: snapshot(["other"]), error: null });
  const pending = setAccountRotation("a", { kind: "provider", provider: "claude", enabled: true });
  const updated = snapshot(["one", "two"]);
  updated.rotation = { enabled: true, excludedAccountIds: [], state: "observing" };
  finish(updated);
  await pending;
  expect(readAccounts("a").claude?.snapshot?.rotation?.enabled).toBe(true);
  expect(readAccounts("b").claude?.snapshot?.accounts[0].id).toBe("other");
  await setAccountRotation("b", { kind: "account", provider: "claude", accountId: "other", included: false });
  expect(calls).toEqual([
    { method: "accounts.rotation.set", params: { kind: "provider", provider: "claude", enabled: true }, env: "a" },
    { method: "accounts.rotation.set", params: { kind: "account", provider: "claude", accountId: "other", included: false }, env: "b" },
  ]);
});

it("a newer topic snapshot or forgetting the machine wins over an older action response", async () => {
  const source = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const answers: ((value: AccountsSnapshot) => void)[] = [];
  const host: HostDataSource = Object.create(source);
  host.call = (() => new Promise<AccountsSnapshot>(resolve => { answers.push(resolve); })) as HostDataSource["call"];
  configureHost(host);
  const first = setAccountRotation("a", { kind: "provider", provider: "claude", enabled: true });
  const newer = snapshot(["newer"]);
  accountStoreWriter("a").setAccounts("claude", { snapshot: newer, error: null });
  answers[0](snapshot(["older"])); await first;
  expect(readAccounts("a").claude?.snapshot).toBe(newer);
  const second = setAccountRotation("a", { kind: "provider", provider: "claude", enabled: false });
  forgetAccounts("a"); answers[1](snapshot(["resurrected"])); await second;
  expect(readAccounts("a")).toEqual({});
});

it("failed atomic edits reject without overwriting confirmed controls", async () => {
  const source = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const host: HostDataSource = Object.create(source);
  host.call = (async () => { throw new Error("Rotation unavailable"); }) as HostDataSource["call"];
  configureHost(host);
  const original = snapshot(["one", "two"]);
  accountStoreWriter("a").setAccounts("claude", { snapshot: original, error: null });
  await expect(setAccountRotation("a", { kind: "provider", provider: "claude", enabled: true })).rejects.toThrow("Rotation unavailable");
  expect(readAccounts("a").claude?.snapshot).toBe(original);
});

// Defects: a provider with one login offers a rotation that has nowhere to go, excluded logins
// show as included, or a running switch reads as plain "On".
it("the auto-rotate row: only for two or more logins, a pill per login, and the daemon's state", () => {
  expect(rotationRow(undefined)).toBeNull();
  expect(rotationRow(snapshot(["one"]))).toBeNull();
  const state = snapshot(["one", "two", "three"]);
  state.accounts[1].placeIds = ["default"];
  expect(rotationRow(state)).toEqual({ enabled: false, line: { kind: "off" }, logins: [
    { accountId: "two", included: true }, { accountId: "one", included: true }, { accountId: "three", included: true }] });
  state.rotation = { enabled: true, excludedAccountIds: ["three"], state: "observing" };
  expect(rotationRow(state)?.logins.find(login => login.accountId === "three")?.included).toBe(false);
  expect(rotationRow(state)?.line).toEqual({ kind: "on" });
  const now = new Date(2026, 9, 26, 15, 20).getTime(), resumeAt = new Date(2026, 9, 26, 15, 24).getTime();
  state.rotation = { enabled: true, excludedAccountIds: [], state: "waiting", fromAccountId: "two", toAccountId: "one", nextResumeAt: resumeAt,
    blockedSessions: [{ sessionId: "s1", reason: "tool" }, { sessionId: "s2", reason: "tool" }] };
  const line = rotationRow(state)!.line;
  expect(line).toEqual({ kind: "switching", fromAccountId: "two", toAccountId: "one", waiting: 2, resumeAt });
  expect(rotationLineText(line, now, "24h")).toBe("2 chats wait for a tool · next attempt 15:24");
  expect(rotationSwap(state.rotation, "two")).toBe("out");
  expect(rotationSwap(state.rotation, "one")).toBe("in");
  expect(rotationSwap(state.rotation, "three")).toBeNull();
  state.rotation = { enabled: true, excludedAccountIds: [], state: "blocked", nextResumeAt: resumeAt };
  expect(rotationLineText(rotationRow(state)!.line, now, "24h")).toBe("Every included login is out until 15:24");
  expect(rotationSwap(state.rotation, "two")).toBeNull();
  expect(rotationLineText({ kind: "on" }, now, "24h")).toBe("On · moves to the next login when one runs out");
});

// Defect: an app without the global host can't edit rotation, or its edit reaches the facade.
it("an edit goes through the call it is given", async () => {
  const calls: unknown[] = [];
  const updated = snapshot(["one", "two"]);
  const call = (async (method: string, params: unknown, options?: { env?: string }) => { calls.push([method, params, options]); return updated; }) as HostDataSource["call"];
  await setAccountRotation("a", { kind: "provider", provider: "claude", enabled: true }, call);
  expect(calls).toEqual([["accounts.rotation.set", { kind: "provider", provider: "claude", enabled: true }, { env: "a" }]]);
  expect(readAccounts("a").claude?.snapshot).toBe(updated);
});
