import { describe, expect, it } from "vitest";
import { accountDestinations, accountPickerRows, accountPlaceAction, loginIdentityLine, loginStateBadges, planLabel, providerLoginsView, sessionsStopped, signInFlow, signInNotActivated, type ProviderLogins } from "./accountsView";
import { usageSourceKey } from "./loginUsage";
import type { AccountsSnapshot, AccountView, UsageReport } from "@minicode/protocol";

// Defects: a raw daemon id reaches a badge, an app keeps the old Max names, a Codex plan is renamed like Claude's, or a bad value draws an empty badge.
describe("plan badge", () => {
  it.each([
    ["Default_claude_max_20x", "Ultra"],
    ["default_claude_max_20x", "Ultra"],
    ["Default_claude_max_5x", "Max"],
    ["Max 20x", "Ultra"],
    ["Max 5x", "Max"],
    ["Max", "Max"],
    ["Claude_max", "Max"],
    ["Claude_pro", "Pro"],
    ["Claude_free", "Free"],
    ["Claude_team", "Team"],
    ["Claude_enterprise", "Enterprise"],
    ["Default_claude_max_10x", "Max 10x"],
    ["Pro", "Pro"],
    ["Pro 20x", "Pro 20x"],
    ["Pro 5x", "Pro 5x"],
    ["Plus", "Plus"],
    ["Go", "Go"],
    ["Team", "Team"],
    ["Business 5x", "Business 5x"],
    ["Business Flex", "Business Flex"],
    ["Enterprise Auto", "Enterprise Auto"],
    ["Edu Plus", "Edu Plus"],
    ["Some_new_plan", "Some new plan"],
    ["plus", "Plus"],
  ])("%s reads %s", (plan, badge) => expect(planLabel(plan)).toBe(badge));

  it.each([[null], [undefined], [""], ["  "], ["___"]])("%j draws no badge", plan => expect(planLabel(plan)).toBeNull());
});

// Defects: a card's two lines repeat the same text, a browser login loses its email, or a token shows no way it signs in.
describe("a card's second line", () => {
  const line = (login: Parameters<typeof loginIdentityLine>[0]) => loginIdentityLine(login, "claude");
  it("is the email under a given name, whatever the kind", () => {
    expect(line({ kind: "oauth", label: "Personal", identity: { email: "a@b.test" } })).toBe("a@b.test");
    expect(line({ kind: "token", label: "Prod", identity: { email: "a@b.test" } })).toBe("a@b.test");
  });
  it("is the email under the account's user name", () => {
    expect(line({ kind: "oauth", identity: { email: "a@b.test", name: "Ada" } })).toBe("a@b.test");
  });
  it("says how it signs in when no one is known", () => {
    expect(line({ kind: "token", label: "Prod", identity: null })).toBe("Setup token");
    expect(line({ kind: "apiKey", label: "Prod", identity: null })).toBe("API key");
    expect(line({ kind: "key", label: "Prod", identity: null })).toBe("API key");
    expect(line({ kind: "oauth", identity: { email: "a@b.test" } })).toBe("Browser login");
  });
});

// Defects: a running count or date comes back in the badge, a place is named by its title in one app and its CLI in another.
describe("a login's state badges", () => {
  const places = [{ id: "default", harness: "claude" as const, login: { accountId: "token", kind: "token" as const } }, { id: "@pi", harness: "pi" as const, login: { accountId: "own", kind: "oauth" as const } }];
  it("names each harness holding it, marks a place behind a token, or says Parked", () => {
    expect(loginStateBadges({ id: "own", placeIds: ["@pi"] }, places).map(badge => badge.label)).toEqual(["pi"]);
    expect(loginStateBadges({ id: "own", placeIds: ["default"] }, places)).toEqual([{ key: "default", label: "claude · behind token", harness: "claude", behindToken: true }]);
    expect(loginStateBadges({ id: "own", placeIds: [] }, places)).toEqual([{ key: "parked", label: "Parked", harness: null, behindToken: false }]);
  });
});

describe("sessions an account change stops", () => {
  const places = [
    { id: "default", liveSessions: 2 },
    { id: "@pi", liveSessions: 1 },
  ];

  it("counts the place a login is activated in or parked from", () => {
    expect(sessionsStopped("activate", { placeIds: [] }, "default", places)).toBe(2);
    expect(sessionsStopped("park", { placeIds: ["@pi"] }, "@pi", places)).toBe(1);
  });

  it("counts both places of a move: the one it leaves and the one it enters", () => {
    expect(sessionsStopped("move", { placeIds: ["default"] }, "@pi", places)).toBe(3);
  });
});

// Defect: another machine is asked for a loopback sign-in its browser can't reach.
it("signs in by loopback only on this device", () => {
  expect(signInFlow(true, "claude")).toBe("loopback");
  expect(signInFlow(false, "claude")).toBe("code");
  expect(signInFlow(true, "codex")).toBe("loopback");
  expect(signInFlow(false, "codex")).toBe("device");
  expect(signInFlow(true, "antigravity")).toBe("loopback");
  expect(signInFlow(false, "antigravity")).toBe("code");
});

it("words a landed sign-in that was not activated, and only that one", () => {
  const refusal = "1 running session uses this account; stop it first";
  expect(signInNotActivated({ state: "succeeded", error: refusal })).toBe(`Signed in, but not activated: ${refusal}`);
  expect(signInNotActivated({ state: "succeeded" })).toBeNull();
  expect(signInNotActivated({ state: "failed", error: "The code was rejected." })).toBeNull();
  expect(signInNotActivated({ state: "expired", error: "The sign-in expired." })).toBeNull();
});

it("preserves unreadable places in the model but never offers them as destinations or a no-target action", () => {
  const snapshot: AccountsSnapshot = { manager: { status: "managing" }, accounts: [
    { id: "moving", provider: "codex", identityKey: "moving", createdAt: 0, pooled: false, kind: "oauth", status: "ok", placeIds: ["@pi"] },
    { id: "parked", provider: "codex", identityKey: "parked", createdAt: 0, pooled: true, kind: "oauth", status: "ok", placeIds: [] },
  ], places: [
    { id: "default", provider: "codex", label: "Codex", native: true, harness: "codex", path: "/synthetic/codex", spawnable: true, liveSessions: 0, unavailable: { reason: "unreadable", message: "Synthetic unreadable folder" } },
    { id: "@pi", provider: "codex", label: "Pi", native: false, harness: "pi", path: "/synthetic/pi", spawnable: false, liveSessions: 1, login: { accountId: "moving", kind: "oauth" } },
  ] };
  const view = providerLoginsView("codex", snapshot, {}, {});
  expect(view.places[0].unavailable).toEqual(snapshot.places[0].unavailable);
  expect(accountDestinations(view, view.logins[0])).toEqual([]);
  expect(accountPlaceAction(view, view.logins[0])).toBeUndefined();
  expect(accountDestinations(view, view.logins[1]).map(row => row.place.id)).toEqual(["@pi"]);
  expect(accountPickerRows(view, view.logins[0], "park").map(row => row.place.id)).toEqual(["@pi"]);
  const unavailable: ProviderLogins = { ...view, places: view.places.map(place => ({ ...place, unavailable: snapshot.places[0].unavailable })) };
  expect(accountPlaceAction(unavailable, view.logins[1])).toBeUndefined();
});

describe("a login card's usage", () => {
  const MAIN = "acct-main/org-main", BLADE = "acct-blade/org-blade", MAX = "Default_claude_max_20x", TEAM = "Team";
  const account = (id: string, identityKey: string, plan: string, placeIds: string[]): AccountView => ({
    id, provider: "claude", kind: "oauth", identityKey, identity: { email: `${id}@synthetic.test`, plan }, placeIds, createdAt: 1, pooled: true, status: "ok",
  });
  const snapshot = (holder: string, accounts: AccountView[]): AccountsSnapshot => ({
    manager: { status: "managing" },
    places: [{ id: "default", provider: "claude", path: "/home/synthetic/.claude", native: true, liveSessions: 0, harness: "claude", label: "default", spawnable: true, login: { kind: "oauth", accountId: holder } }],
    accounts,
  });
  const report = (identityKey: string | null, weekly: number, resets: string[]): UsageReport => ({
    identityKey, windows: [{ kind: "weekly", label: "Weekly", usedPercent: weekly, windowMinutes: 10_080 }], resets: resets.map(id => ({ id, title: id })),
  });
  const place = usageSourceKey({ kind: "place", provider: "claude", placeId: "default" });
  const pool = (accountId: string) => usageSourceKey({ kind: "pool", provider: "claude", accountId });
  const card = (shown: AccountsSnapshot, usage: Record<string, UsageReport>, id: string) => {
    const login = providerLoginsView("claude", shown, usage, {}).logins.find(item => item.id === id)!;
    return { weekly: login.usage.kind === "windows" ? login.usage.windows[0].usedPercent : null, resets: login.resets.map(reset => reset.id), plan: login.identity?.plan ?? null };
  };

  it("shows each login only its own reads while a Team login joins a Max login", () => {
    const maxRead = report(MAIN, 40, ["max-fable-reset"]), teamRead = report(BLADE, 3, []);
    const maxCard = { weekly: 40, resets: ["max-fable-reset"], plan: MAX }, teamCard = { weekly: 3, resets: [], plan: TEAM };
    const usage: Record<string, UsageReport> = { [place]: maxRead };
    expect(card(snapshot("main", [account("main", MAIN, MAX, ["default"])]), usage, "main")).toEqual(maxCard);
    const added = snapshot("main", [account("main", MAIN, MAX, ["default"]), account("blade", BLADE, TEAM, [])]);
    expect(card(added, usage, "main")).toEqual(maxCard);
    expect(card(added, usage, "blade")).toEqual({ weekly: null, resets: [], plan: TEAM });
    const active = snapshot("blade", [account("main", MAIN, MAX, []), account("blade", BLADE, TEAM, ["default"])]);
    expect(card(active, usage, "blade")).toEqual({ weekly: null, resets: [], plan: TEAM });
    expect(card(active, usage, "main")).toEqual({ weekly: null, resets: [], plan: MAX });
    const read = { [place]: teamRead, [pool("main")]: maxRead };
    expect(card(active, read, "blade")).toEqual(teamCard);
    expect(card(active, read, "main")).toEqual(maxCard);
  });

  it.each([[null], ["token:synthetic-digest"], ["acct-main/org-old"]])("still shows a read for %j, which names no login of the machine", identityKey => {
    const shown = snapshot("main", [account("main", MAIN, MAX, ["default"])]);
    expect(card(shown, { [place]: report(identityKey, 12, []) }, "main").weekly).toBe(12);
  });
});
