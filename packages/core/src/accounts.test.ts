import { beforeEach, expect, it, test, vi } from "vitest";
import type { Subscription, SubscriptionHandlers } from "@minicode/host";
import type { AccountView, AccountsSnapshot, UsageReport } from "@minicode/protocol";
import type { MachineSubscribe } from "./environments";
import { accountLabelKey, keepsRunning, loginDisplayName, loginProblem, loginSubline, placesBehindToken } from "./accounts";

beforeEach(() => vi.resetModules());

/** A fake `MachineSubscribe` that records each subscription's handlers and close. */
function fakeSubscribe() {
  const opened: Array<{ topic: string; params: unknown; env?: string; handlers: SubscriptionHandlers<"accounts">; close: ReturnType<typeof vi.fn> }> = [];
  const subscribe = ((topic, params, handlers, env) => {
    const close = vi.fn();
    opened.push({ topic, params, env, handlers: handlers as unknown as SubscriptionHandlers<"accounts">, close });
    return { close, restart() {}, input() {} } satisfies Subscription;
  }) as MachineSubscribe;
  return { subscribe, opened };
}
const account = (id: string, status: AccountView["status"] = "ok"): AccountView =>
  ({ id, provider: "claude", identityKey: `key-${id}`, kind: "oauth", placeIds: [], pooled: true, status, createdAt: 1 }) as AccountView;
const snapshot = (...accounts: AccountView[]): AccountsSnapshot =>
  ({ provider: "claude", places: [], accounts, manager: { status: "managing" } }) as AccountsSnapshot;

// Defect: every owner opens its own `accounts` subscription, so each mounted view multiplies the machine's topic traffic.
it("two owners of one machine share one accounts subscription per provider", async () => {
  const core = await import("./accounts");
  const { subscribe, opened } = fakeSubscribe();
  const first = core.watchAccounts("peer", "claude", subscribe);
  const second = core.watchAccounts("peer", "claude", subscribe);
  const codex = core.watchAccounts("peer", "codex", subscribe);
  const other = core.watchAccounts("other", "claude", subscribe);
  expect(opened.map(item => [item.env, item.params])).toEqual([["peer", { provider: "claude" }], ["peer", { provider: "codex" }], ["other", { provider: "claude" }]]);
  first(); first();
  expect(opened[0].close).not.toHaveBeenCalled();
  second();
  expect(opened[0].close).toHaveBeenCalledOnce();
  core.watchAccounts("peer", "claude", subscribe);
  expect(opened).toHaveLength(4);
  codex(); other();
});

// Defect: a topic item or read that lands after the pairing ended brings the forgotten machine's logins back.
it("a snapshot arriving after the machine disconnected is dropped", async () => {
  const core = await import("./accounts");
  const { subscribe, opened } = fakeSubscribe();
  const release = core.watchAccounts("peer", "claude", subscribe);
  opened[0].handlers.snapshot(snapshot(account("a")), "1");
  expect(core.readAccounts("peer").claude?.snapshot?.accounts.map(item => item.id)).toEqual(["a"]);
  const writer = core.accountStoreWriter("peer");
  core.forgetAccounts("peer");
  expect(opened[0].close).toHaveBeenCalledOnce();
  expect(core.readAccounts("peer")).toEqual({});
  opened[0].handlers.event(snapshot(account("b")), "2");
  writer.setAccounts("claude", { snapshot: snapshot(account("c")), error: null });
  writer.setUsage(claudeFolder, report(42));
  expect(core.readAccounts("peer")).toEqual({});
  expect(core.readUsage("peer")).toEqual({});
  release();
  core.accountStoreWriter("peer").setUsage(claudeFolder, report(42));
  expect(Object.keys(core.readUsage("peer"))).toEqual(["claude:default"]);
});

// Defect: an unreachable machine keeps the red dot from its last snapshot (E30).
it("trouble is false for an offline machine", async () => {
  const core = await import("./accounts");
  const { subscribe, opened } = fakeSubscribe();
  core.watchAccounts("peer", "claude", subscribe);
  opened[0].handlers.snapshot(snapshot(account("a"), account("b", "reconnect")), "1");
  expect(core.trouble("peer")).toBe(true);
  expect(core.trouble()).toBe(false);
  opened[0].handlers.end?.("environment_offline");
  expect(core.trouble("peer")).toBe(false);
  expect(core.readAccounts("peer").claude).toMatchObject({ error: "Account updates unavailable (environment_offline).", reason: "environment_offline", snapshot: { accounts: [{ id: "a" }, { id: "b" }] } });
  opened[0].handlers.snapshot(snapshot(account("a"), account("b", "reconnect")), "2");
  expect(core.trouble("peer")).toBe(true);
  opened[0].handlers.event(snapshot(account("a"), { ...account("b"), expiresAt: 50 }), "3");
  expect(core.trouble("peer", 49)).toBe(false);
  expect(core.trouble("peer", 50)).toBe(true);
});

it("keeps each machine's usage apart, by source", async () => {
  const core = await import("./accounts");
  core.accountStoreWriter().setUsage(claudeFolder, report(10));
  core.accountStoreWriter("peer").setUsage(claudeFolder, report(20));
  core.accountStoreWriter("peer").setUsage({ kind: "pool", provider: "claude", accountId: "default" }, report(30));
  expect(core.readUsage()["claude:default"]?.windows[0]?.usedPercent).toBe(10);
  expect(Object.entries(core.readUsage("peer")).map(([key, value]) => [key, value.windows[0]?.usedPercent])).toEqual([["claude:default", 20], ["claude:pool:default", 30]]);
  core.accountStoreWriter("peer").setUsage(claudeFolder, null);
  expect(Object.keys(core.readUsage("peer"))).toEqual(["claude:pool:default"]);
});

// Defects: a source's usage waits for a client read although the machine serves its stored read on
// the `usage` topic and keeps it current; another login's numbers stay on a place once the machine
// says it holds none for it; a pi answer's served usage ignored; or the topic outlives the pairing.
it("a usage topic fills the machine's usage with what it serves, and null drops it", async () => {
  const core = await import("./accounts");
  const { subscribe, opened } = fakeSubscribe();
  const pool = { kind: "pool", provider: "codex", accountId: "b" } as const;
  const release = core.watchUsage("peer", pool, subscribe);
  core.watchUsage("peer", pool, subscribe)();
  expect(opened.map(item => [item.topic, item.env, item.params])).toEqual([["usage", "peer", { source: pool }]]);
  const handlers = opened[0].handlers as unknown as SubscriptionHandlers<"usage">;
  handlers.snapshot({ kind: "fetch", usage: report(55) }, "1");
  expect(core.readUsage("peer")["codex:pool:b"]?.windows[0]?.usedPercent).toBe(55);
  handlers.event({ kind: "fetch", usage: report(60) }, "2");
  expect(core.readUsage("peer")["codex:pool:b"]?.windows[0]?.usedPercent).toBe(60);
  handlers.event(null, "3");
  expect(core.readUsage("peer")).toEqual({});
  core.forgetAccounts("peer");
  expect(opened[0].close).toHaveBeenCalledOnce();
  handlers.event({ kind: "fetch", usage: report(70) }, "4");
  expect(core.readUsage("peer")).toEqual({});
  release();
});

const claudeFolder = { kind: "place", provider: "claude", placeId: "default" } as const;
it("merges late responses by each window's observation time", async () => {
  const core = await import("./accounts");
  const writer = core.accountStoreWriter();
  const reading = (session: number, sessionAt: number, weekly: number, weeklyAt: number): UsageReport => ({
    identityKey: "account-a", fetchedAt: Math.max(sessionAt, weeklyAt), resets: [],
    windows: [
      { ...report(session).windows[0], kind: "session", observedAt: sessionAt },
      { ...report(weekly).windows[0], observedAt: weeklyAt },
    ],
  });
  writer.setUsage(claudeFolder, reading(84, 200, 42, 100));
  writer.setUsage(claudeFolder, reading(79, 150, 43, 150));
  expect(core.readUsage()["claude:default"]?.windows.map(w => w.usedPercent)).toEqual([84, 43]);
  writer.setUsage(claudeFolder, reading(85, 250, 40, 125));
  expect(core.readUsage()["claude:default"]?.windows.map(w => w.usedPercent)).toEqual([85, 43]);
  writer.setUsage(claudeFolder, { ...reading(1, 50, 2, 50), identityKey: "account-b" });
  expect(core.readUsage()["claude:default"]?.windows.map(w => w.usedPercent)).toEqual([1, 2]);
});

const report = (usedPercent: number): UsageReport => ({
  windows: [{ kind: "weekly", label: "Weekly", usedPercent, windowMinutes: 10_080 }], resets: [],
});

it("clears a legacy signed-out report instead of keeping another Pi login's windows", async () => {
  const core = await import("./accounts");
  const source = { kind: "pi", provider: "anthropic" } as const;
  const writer = core.accountStoreWriter();
  writer.setUsage(source, { ...report(84), fetchedAt: 100 });
  writer.setUsage(source, { windows: [], resets: [], failure: { reason: "notSignedIn", message: "Sign in" } });
  expect(Object.values(core.readUsage())[0]?.windows).toEqual([]);
  expect(Object.values(core.readUsage())[0]?.failure?.reason).toBe("notSignedIn");
});

// Defect: desktop and phone name the same login differently, or the email shows twice.
test("a login is named by its label, else its identity name, else its email, else its kind", () => {
  expect(loginDisplayName({ label: "Main", identity: { name: "Ada", email: "a@example.com" }, kind: "oauth" }, "claude")).toBe("Main");
  expect(loginDisplayName({ label: null, identity: { name: "Ada", email: "a@example.com" }, kind: "oauth" }, "antigravity")).toBe("Ada");
  expect(loginDisplayName({ label: null, identity: { email: "a@example.com" }, kind: "oauth" }, "claude")).toBe("a@example.com");
  expect(loginDisplayName({ kind: "token" }, "codex")).toBe("Codex token");
  expect(loginDisplayName({ kind: "apiKey" }, "opencode")).toBe("OpenCode Go");
  expect(loginSubline({ label: null, identity: { email: "a@example.com" }, kind: "oauth" }, "claude")).toBeNull();
  expect(loginSubline({ label: null, identity: { name: "Ada", email: "a@example.com" }, kind: "antigravity" }, "antigravity")).toBe("a@example.com");
  expect(loginSubline({ label: "Main", identity: { email: "a@example.com" }, kind: "oauth" }, "claude")).toBe("a@example.com");
  expect(accountLabelKey("demo")).toBe("account:demo");
});

// Defect: the picker's trouble dot and the tile badge disagree about which logins need the user.
test("a login needs the user when it must sign in again or has expired", () => {
  expect(loginProblem({ status: "reconnect" }, 10)).toBe("Sign in again");
  expect(loginProblem({ status: "uncertain", expiresAt: 9 }, 10)).toBe("Refresh unconfirmed");
  expect(loginProblem({ status: "ok", expiresAt: 10 }, 10)).toBe("Token expired");
  expect(loginProblem({ status: "ok", expiresAt: 11 }, 10)).toBeNull();
});

// D270. Defect: a folder's own login under an assigned token reads as the login its sessions use,
// or the token itself, an empty place, or another folder is marked as behind a token.
test("a folder's own login is behind the token assigned there, and only there", () => {
  const places = [
    { id: "default", login: { accountId: "token" } },
    { id: "@pi", login: { accountId: "login" } },
    { id: "work", login: null },
  ];
  expect(placesBehindToken({ id: "login", placeIds: ["default", "@pi"] }, places)).toEqual(["default"]);
  expect(placesBehindToken({ id: "token", placeIds: ["default"] }, places)).toEqual([]);
  expect(placesBehindToken({ id: "login", placeIds: ["work"] }, places)).toEqual([]);
});

// Defect: the Keep running choice is offered for a change that rewrites the folder's login, which
// the daemon refuses, or is missing from one that only moves a setup token.
it("offers keeping sessions running only for a Claude token's assignment", () => {
  const folder = { id: "default", login: { accountId: "token", kind: "token" } };
  const own = { id: "default", login: { accountId: "login", kind: "oauth" } };
  const token = { id: "token", kind: "token", placeIds: ["default"] };
  const login = { id: "login", kind: "oauth", placeIds: ["default"] };
  const other = { id: "other", kind: "oauth", placeIds: [] };
  expect(keepsRunning("claude", "activate", token, own)).toBe(true);
  expect(keepsRunning("claude", "activate", login, folder)).toBe(true);
  expect(keepsRunning("claude", "park", token, folder)).toBe(true);
  expect(keepsRunning("claude", "park", login, own)).toBe(false);
  expect(keepsRunning("claude", "activate", other, own)).toBe(false);
  expect(keepsRunning("claude", "move", login, own)).toBe(false);
  expect(keepsRunning("codex", "activate", token, own)).toBe(false);
});

// Defect: one machine's sign-in progress shows in another machine's dialog.
it("keeps each machine's sign-in progress apart and drops it when the machine is forgotten", async () => {
  const core = await import("./accounts");
  const { subscribe, opened } = fakeSubscribe();
  const signIn: import("./accounts").SignInSubscribe = (params, handlers, env) => subscribe("accounts.signin", params, handlers, env);
  const release = core.watchSignIn("peer", "claude", signIn);
  core.watchSignIn(undefined, "claude", signIn);
  expect(opened.map(item => [item.topic, item.env, item.params])).toEqual([
    ["accounts.signin", "peer", { provider: "claude" }],
    ["accounts.signin", undefined, { provider: "claude" }],
  ]);
  const progress = { signinId: "s1", provider: "claude", flow: "code", state: "waiting" } as const;
  (opened[0].handlers as unknown as SubscriptionHandlers<"accounts.signin">).snapshot(progress, "1");
  expect(core.readSignIns("peer").claude).toEqual(progress);
  expect(core.readSignIns().claude).toBeUndefined();
  release();
  expect(opened[0].close).toHaveBeenCalledOnce();
  core.forgetAccounts("peer");
  expect(core.readSignIns("peer")).toEqual({});
});

// Anthropic removed Ultra's 5-hour limit, in stages. Defect: the 5-hour window of an earlier read stays on screen for good, so a login with no such limit keeps a frozen bar.
it("a later read without a window drops it, and one read earlier than the window keeps it", async () => {
  const core = await import("./accounts");
  const source = { kind: "place" as const, provider: "claude" as const, placeId: "default" };
  const session = { kind: "session" as const, label: "5-hour", usedPercent: 40, windowMinutes: 300, resetsAt: null };
  const weekly = { kind: "weekly" as const, label: "Weekly", usedPercent: 10, windowMinutes: 10_080, resetsAt: null };
  const writer = core.accountStoreWriter("ultra");
  const labels = () => Object.values(core.readUsage("ultra"))[0]!.windows.map(window => window.label);
  writer.setUsage(source, { windows: [{ ...session, observedAt: 100 }, { ...weekly, observedAt: 100 }], resets: [], fetchedAt: 100 });
  writer.setUsage(source, { windows: [{ ...weekly, observedAt: 50 }], resets: [], fetchedAt: 50 });
  expect(labels()).toEqual(["Weekly", "5-hour"]);
  writer.setUsage(source, { windows: [{ ...weekly, observedAt: 200 }], resets: [], fetchedAt: 200 });
  expect(labels()).toEqual(["Weekly"]);
});

it("saved accounts and usage show with their age before the machine answers, and the live answer replaces them", async () => {
  const core = await import("./accounts");
  const saved = snapshot(account("saved"));
  const usage: UsageReport = { windows: [{ kind: "fiveHour", label: "5h", usedPercent: 40 }], resets: [], fetchedAt: 2 } as unknown as UsageReport;
  const pool = { kind: "pool", provider: "claude", accountId: "saved" } as const;
  const { opened } = fakeSubscribe();
  const subscribe = ((topic, params, handlers, env) => {
    if (topic === "accounts") handlers.saved?.(saved as never, 7);
    if (topic === "usage") handlers.saved?.({ kind: "fetch", usage } as never, 8);
    const close = vi.fn();
    opened.push({ topic, params, env, handlers: handlers as unknown as SubscriptionHandlers<"accounts">, close });
    return { close, restart() {}, input() {} } satisfies Subscription;
  }) as MachineSubscribe;
  core.watchAccounts("peer", "claude", subscribe);
  core.watchUsage("peer", pool, subscribe);
  expect(core.readAccounts("peer").claude).toEqual({ snapshot: saved, error: null, savedAt: 7 });
  expect(Object.values(core.readUsage("peer"))[0]).toMatchObject({ savedAt: 8, windows: [{ usedPercent: 40 }] });
  expect(core.readAccounts("other")).toEqual({});
  const live = snapshot(account("live"));
  opened.find(entry => entry.topic === "accounts")!.handlers.snapshot(live, "1");
  expect(core.readAccounts("peer").claude).toEqual({ snapshot: live, error: null });
  (opened.find(entry => entry.topic === "usage")!.handlers as unknown as SubscriptionHandlers<"usage">).snapshot({ kind: "fetch", usage: { ...usage, fetchedAt: 9 } }, "1");
  expect(Object.values(core.readUsage("peer"))[0]!.savedAt).toBeUndefined();
});

it("a saved accounts value arriving after the machine's answer changes nothing", async () => {
  const core = await import("./accounts");
  const { subscribe, opened } = fakeSubscribe();
  const release = core.watchAccounts("peer", "claude", subscribe);
  const live = snapshot(account("live"));
  opened[0]!.handlers.snapshot(live, "1");
  release();
  const late = ((topic, _params, handlers) => { handlers.saved?.(snapshot(account("old")) as never, 1); return { close() {}, restart() {}, input() {} }; }) as MachineSubscribe;
  core.watchAccounts("peer", "claude", late);
  expect(core.readAccounts("peer").claude?.snapshot).toBe(live);
});
