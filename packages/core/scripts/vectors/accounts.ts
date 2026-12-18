import type { AccountRotationView, AccountsSnapshot, AccountView, AccountPlace, FolderInspection, LimitWindow, SignInProgress, UsageReport, UsageSource } from "@minicode/protocol";
import { accountStoreVectors } from "./accountStore";
import { cliPathProblem, folderProblem } from "../../src/providerProblems";
import { compareSemver, parseOpenCodeVersion } from "../../src/openCodeVersion";
import { keepsRunning, loginDisplayName, loginProblem, loginSubline } from "../../src/accounts";
import {
  accountChangePreview,
  accountParkText,
  accountPickerRows,
  accountPlaceAction,
  credentialsState,
  loginDetails,
  loginIdentityLine,
  loginStateBadges,
  meterTitle,
  orderLogins,
  planLabel,
  providerLoginsView,
  secretProblem,
  secretReady,
  sessionsStopped,
  signInFlow,
  signInNotActivated,
  type LoginProvider,
  type PlaceAction,
} from "../../src/accountsView";
import { canUseReset, failedReadText, isStaleRead, loginUsage, meterFill, meterFooter, nextReset, resetTime, staleReadText, usageSourceKey, windowKey } from "../../src/loginUsage";
import { accountAction } from "../../src/accountActions";
import { dayTimeText, tightestWindow } from "../../src/accountWindow";
import { rotationAccounts, rotationControlIssue, rotationLineText, rotationRow, rotationStatus, rotationSwap } from "../../src/accountRotation";
import {
  clampUsedPercent,
  formatResetCountdown,
  formatResetDuration,
  formatUsageLimitReset,
  formatUsagePercent,
  formatWindowLabel,
  rateLimitWindowTooltip,
  usageLimitNotice,
  usageTone,
} from "../../src/rateLimits";
import { adoptDeviceIdentity, deviceNameProblem, editDeviceIdentity, machineIdentityParams, machineNameProblem } from "../../src/machineIdentity";
import { HISTORY_PAGE, MACHINE_HISTORY, machineEventTitle, withMachineEvent, type MachineEvent } from "../../src/machineHistory";
import { defaultDeviceIcon, defaultMachineIcon, isMachineIcon, MACHINE_ICONS } from "../../src/machineIcons";
import { sameConnection } from "../../src/machineConnection";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;
const json = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

const ZONE = "America/New_York";
const LOCALE = Intl.DateTimeFormat().resolvedOptions().locale;
const NOW = Date.parse("2026-11-05T15:00:00-05:00");
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

function inZone<T extends object>(cases: T[], run: (input: T) => unknown): string {
  const previous = process.env.TZ;
  process.env.TZ = ZONE;
  try {
    return vectorFile(cases.map((input) => ({ input: { zone: ZONE, locale: LOCALE, now: NOW, ...input }, output: run(input) })));
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
}

const account = (id: string, placeIds: string[], extra: Partial<AccountView> = {}): AccountView => ({
  id, provider: "claude", kind: "oauth", identityKey: `k:${id}`, placeIds, createdAt: 1, pooled: true, status: "ok", ...extra,
});
const place = (id: string, harness: AccountPlace["harness"], liveSessions: number, login: AccountPlace["login"] | undefined, extra: Partial<AccountPlace> = {}): AccountPlace => ({
  id, provider: "claude", path: `/home/me/.${id}`, native: id === "default", liveSessions, harness, label: id, spawnable: harness !== "pi", ...(login ? { login } : {}), ...extra,
});
const window = (kind: LimitWindow["kind"], usedPercent: number, extra: Partial<LimitWindow> = {}): LimitWindow => ({
  kind, label: kind, usedPercent, windowMinutes: kind === "session" ? 300 : 10_080, ...extra,
});

const CLAUDE: AccountsSnapshot = {
  manager: { status: "managing" },
  places: [
    place("default", "claude", 2, { kind: "token", accountId: "tok" }),
    place("@pi", "pi", 1, { kind: "oauth", accountId: "own" }),
    place("work", "claude", 0, { kind: "oauth", accountId: "work" }),
    place("broken", "claude", 0, undefined, { unavailable: { reason: "not_installed", message: "Missing" } }),
    place("empty", "claude", 3, undefined),
  ],
  accounts: [
    account("own", ["default", "@pi"], { identity: { email: "ada@x.test", name: "Ada", organization: "ada@x.test's Organization", plan: "Default_claude_max_20x" } }),
    account("tok", ["default"], { kind: "token", identity: { email: "tok@x.test" }, expiresAt: NOW - DAY }),
    account("work", ["work"], { identity: { email: "w@x.test", organization: "Acme" }, status: "reconnect" }),
    account("parked", [], { identity: { name: "Parked Pat" }, parkedAt: 5 }),
    account("bare", []),
  ],
};
const OPENCODE: AccountsSnapshot = {
  manager: { status: "managedElsewhere", namespace: "dev", pid: 42 },
  places: [place("oc", "opencode", 1, { kind: "key", accountId: "key1" }, { provider: "opencode" })],
  accounts: [account("key1", ["oc"], { provider: "opencode", kind: "key", keyHint: "a1b2" }), account("key2", [], { provider: "opencode", kind: "key" })],
};
const CODEX: AccountsSnapshot = {
  manager: { status: "initializing" },
  places: [place("default", "codex", 0, { kind: "oauth", accountId: "cx" }, { provider: "codex" }), place("@pi", "pi", 0, undefined, { provider: "codex" })],
  accounts: [account("cx", ["default"], { provider: "codex", identity: { email: "c@x.test", plan: "Pro 5x" } }), account("cx2", [], { provider: "codex" })],
};
const GOOGLE: AccountsSnapshot = {
  manager: { status: "managing" },
  places: [place("default", "antigravity", 1, { kind: "oauth", accountId: "g1" }, { provider: "antigravity" })],
  accounts: [
    account("g1", ["default"], { provider: "antigravity", identityKey: "google:g-1", identity: { name: "Gabe", email: "g@x.test" } }),
    account("gk", [], { provider: "antigravity", kind: "key", identityKey: "key:gk", keyHint: "9z" }),
  ],
};
const report = (windows: LimitWindow[], extra: Partial<UsageReport> = {}): UsageReport => ({ windows, resets: [], ...extra });
const USAGE: Record<string, UsageReport> = {
  "claude:default": report([window("session", 12)], { fetchedAt: NOW - HOUR }),
  "claude:pool:own": report([window("weekly", 50)]),
  "claude:work": report([], { failure: { reason: "signInExpired", message: "401" } }),
  "claude:pool:parked": report([window("session", 99.6)], { failure: { reason: "unreachable", message: "chatgpt.com answered 503" }, fetchedAt: NOW - 18 * MINUTE, retryAt: NOW + 4 * MINUTE }),
  opencodeGo: report([], { failure: { reason: "noSubscription", message: "No Go subscription" } }),
  "codex:default": report([window("session", 5)], { resets: [{ id: "r2", title: "Later" }, { id: "r1", title: "Soon", expiresAt: NOW + DAY }] }),
  "antigravity:default": report([window("session", 40, { model: "Gemini" })], { identityKey: "google:g-1", resets: [{ id: "banked", title: "Banked reset", expiresAt: NOW + DAY }] }),
  "antigravity:pool:gk": report([], { identityKey: "key:gk", failure: { reason: "notReported", message: "A Gemini API key reports no quota" } }),
};
const LABELS = { "account:own": "  Personal  ", "account:bare": "   " };

const VIEW_CASES: { provider: LoginProvider; snapshot?: AccountsSnapshot }[] = [
  { provider: "claude", snapshot: CLAUDE },
  { provider: "opencode", snapshot: OPENCODE },
  { provider: "codex", snapshot: CODEX },
  { provider: "antigravity", snapshot: GOOGLE },
  { provider: "claude" },
];
const ACTIONS: PlaceAction[] = ["activate", "move", "park"];

function viewOutput(input: (typeof VIEW_CASES)[number]) {
  const view = providerLoginsView(input.provider, input.snapshot, USAGE, LABELS);
  return {
    view,
    order: orderLogins(view.logins).map((login) => login.id),
    logins: view.logins.map((login) => ({
      id: login.id,
      name: loginDisplayName(login, input.provider),
      subline: loginSubline(login, input.provider),
      identityLine: loginIdentityLine(login, input.provider),
      plan: planLabel(login.identity?.plan),
      problem: loginProblem(login, NOW),
      badges: loginStateBadges(login, view.places),
      placeAction: accountPlaceAction(view, login, input.snapshot) ?? null,
      pickers: ACTIONS.map((action) => accountPickerRows(view, login, action, input.snapshot)),
      places: view.places.map((target) => ({
        park: accountParkText(view, login, target.id),
        previews: ACTIONS.flatMap((action) => [false, true].map((keep) => accountChangePreview(view, login, target.id, action, keep))),
        stopped: ACTIONS.map((action) => sessionsStopped(action, login, target.id, view.places)),
        keeps: ACTIONS.map((action) => keepsRunning(input.provider, action, login, target)),
      })),
    })),
    credentials: input.snapshot ? credentialsState({ manager: input.snapshot.manager, enabled: true }) : null,
  };
}

const PLANS = ["Default_claude_max_20x", "default_claude_max_20x", "Default_claude_max_5x", "Max 20x", "Max 5x", "Claude_pro", "Claude_team", "Default_claude_max_10x", "Pro 5x", "Business Flex", "Some_new_plan", "plus", "max-20x", "  ", "___", "", "über_plan", "a__b"];
const SECRETS: { provider: LoginProvider; value: string }[] = [
  { provider: "claude", value: "sk-ant-oat01-abc" },
  { provider: "claude", value: " sk-ant-\noat01-abc " },
  { provider: "claude", value: "sk-ant" },
  { provider: "claude", value: "sk-ant-oat" },
  { provider: "claude", value: "at-1234567890" },
  { provider: "codex", value: "at-xyz" },
  { provider: "codex", value: "sk-ant-oat01" },
  { provider: "opencode", value: "  " },
  { provider: "opencode", value: "anything" },
  { provider: "antigravity", value: "AIza-anything" },
  { provider: "antigravity", value: " " },
];
const MANAGERS: AccountsSnapshot["manager"][] = [
  { status: "managing" },
  { status: "initializing" },
  { status: "managedElsewhere" },
  { status: "managedElsewhere", namespace: "dev", pid: 7 },
  { status: "unmanaged" },
  { status: "unknown" },
];

const LOGIN_REPORTS: (UsageReport | null)[] = [
  null,
  report([]),
  report([], { failure: { reason: "signInExpired", message: "401" } }),
  report([], { failure: { reason: "notSignedIn", message: "Sign in first" } }),
  report([window("session", 40), window("weekly", 80, { model: "Fable", kind: "modelWeekly" })], { fetchedAt: 10, retryAt: 20, failure: { reason: "unreachable", message: "down" } }),
  report([window("session", 40)], { fetchedAt: 10 }),
  report([], { fetchedAt: 10, failure: { reason: "subscriptionPaused", message: "Subscription paused until its unpaid invoice is paid" } }),
  report([window("session", 0)], { fetchedAt: 10, failure: { reason: "subscriptionPaused", message: "Subscription paused until its unpaid invoice is paid" } }),
  report([], { retryAt: 20, failure: { reason: "readFailed", message: "This account is active in Claude; read its usage through that folder" } }),
  report([window("weekly", 40)], { fetchedAt: 10, failure: { reason: "creditsExhausted", message: "Your workspace is out of credits. Add credits to continue." } }),
  report([], { failure: { reason: "noSubscription", message: "Your ChatGPT plan doesn't include Codex. Upgrade to Plus to use it." } }),
  report([window("session", 20)], { fetchedAt: 10, failure: { reason: "forbidden", message: "Codex usage is unavailable for this account (403 Workspace is deactivated)" } }),
  report([window("session", 20)], { fetchedAt: 10, failure: { reason: "accountRestricted", message: "Claude put this account on hold" } }),
  report([window("session", 70)], { fetchedAt: 10, failure: { reason: "usageLimited", message: "Codex says this account's usage limit is reached" } }),
  report([window("session", 20)], { fetchedAt: 10, failure: { reason: "signInExpired", message: "Codex refused the current access token (401 token_expired)" } }),
];
const RESET_CASES = [
  { resets: [], placeIds: ["default"] },
  { resets: [{ id: "a", title: "A" }, { id: "b", title: "B", expiresAt: 9 }, { id: "c", title: "C", expiresAt: 3 }], placeIds: ["default"] },
  { resets: [{ id: "a", title: "A" }, { id: "b", title: "B" }], placeIds: ["@pi"] },
  { resets: [{ id: "a", title: "A", expiresAt: 5 }, { id: "b", title: "B", expiresAt: 5 }], placeIds: ["missing"] },
  { resets: [{ id: "a", title: "A", expiresAt: 2, unavailable: "Usable once you reach a limit it refills" }, { id: "b", title: "B", expiresAt: 7 }], placeIds: ["default"] },
  { resets: [{ id: "a", title: "A", unavailable: "Can't be used right now" }], placeIds: ["default"] },
];
const CLAUDE_RESET_CASES = [
  { resets: [{ id: "g", title: "Fable reset", expiresAt: 4 }], placeIds: ["work"] },
  { resets: [{ id: "g", title: "Fable reset", expiresAt: 4 }], placeIds: ["@pi"] },
  { resets: [{ id: "g", title: "Fable reset", unavailable: "Can't be used right now" }], placeIds: ["work"] },
];
const SOURCES: UsageSource[] = [
  { kind: "place", provider: "claude", placeId: "default" },
  { kind: "pool", provider: "codex", accountId: "a1" },
  { kind: "pi", provider: "openai-codex" },
  { kind: "opencodeGo" },
];

const PERCENTS = [0, 69.4, 69.5, 89.5, 90, 100, 150, -5, Number.NaN];
const FILLS = [0, 0.2, 0.49999999999999994, 0.5, 2.4999999999999996, 41.5, 99.4, 99.5, 100, 140, -5, Number.NaN];
const WINDOW_MINUTES = [10_080, 43_200, 300, 60, 45, 20_160, 2_880, 120, 90, 1];
const DURATIONS = [0, -1, 59_999, 47 * MINUTE, 3 * HOUR + 54 * MINUTE, 2 * HOUR, 6 * DAY + 7 * HOUR, 3 * DAY];
const TOOLTIPS: { window: LimitWindow; showRemaining: boolean }[] = [
  { window: window("session", 42.4), showRemaining: false },
  { window: window("weekly", 42.6, { resetsAt: NOW + 3 * HOUR }), showRemaining: true },
  { window: window("session", 10, { resetsAt: NOW - 1 }), showRemaining: false },
];

const ROTATION = (state: AccountRotationView["state"], extra: Partial<AccountRotationView> = {}): AccountRotationView => ({ enabled: true, excludedAccountIds: [], state, ...extra });
const ROTATIONS: (AccountRotationView | null)[] = [
  null,
  ROTATION("off", { enabled: false }),
  ROTATION("observing", { excludedAccountIds: ["parked"] }),
  ROTATION("waiting"),
  ROTATION("waiting", { error: "tools busy", nextResumeAt: NOW + 2 * HOUR }),
  ROTATION("switching", { fromAccountId: "own", toAccountId: "work", blockedSessions: [{ sessionId: "s", reason: "bash" }], nextResumeAt: NOW + 2 * DAY }),
  ROTATION("resuming", { fromAccountId: "own", toAccountId: "work", blockedSessions: [{ sessionId: "s", reason: "bash" }, { sessionId: "t", reason: "bash" }] }),
  ROTATION("blocked", { nextResumeAt: NOW + 30 * MINUTE }),
  ROTATION("blocked", { error: "Every login is out" }),
  ROTATION("unknown"),
];
const DUPLICATED: AccountsSnapshot = { ...CLAUDE, accounts: [...CLAUDE.accounts, account("own", [], { identity: { email: "again@x.test" } })] };
const ISSUE_CASES: { error?: string; snapshot?: AccountsSnapshot }[] = [
  { error: "Account updates unavailable (closed).", snapshot: CLAUDE },
  {},
  ...MANAGERS.map((manager) => ({ snapshot: { ...CLAUDE, manager } })),
];

const BINARIES: { provider: string; error?: string; version?: string }[] = [
  { provider: "claude", error: "spawn failed" },
  { provider: "claude", version: "garbage" },
  { provider: "codex", version: "codex-cli 0.98.1" },
  { provider: "codex", version: "codex-cli0.98.1" },
  { provider: "codex", version: "Codex 1.0.0" },
  { provider: "codex" },
  { provider: "opencode", version: "opencode 2.1.4" },
  { provider: "opencode", version: "1.18.31" },
  { provider: "opencode", version: "dev build" },
  { provider: "opencode", version: "v12.3.45-beta" },
];
const FOLDERS: { harness: string; inspection: FolderInspection }[] = [
  { harness: "claude", inspection: { path: "/x", found: ["settings.json"] } },
  { harness: "claude", inspection: { path: "/x", found: [], error: "not_found" } },
  { harness: "codex", inspection: { path: "/x/f", found: [], error: "not_a_directory" } },
  { harness: "pi", inspection: { path: "/y", found: [], error: "no_markers" } },
  { harness: "opencode", inspection: { path: "/z", found: [], error: "unknown" as never } },
];
const SEMVERS: [string, string][] = [["2.1.0", "2.0.9"], ["1.18.31", "2.0.0"], ["2.0", "2.0.0"], ["x.1", "0.1"], ["3", "2.9.9"]];

const HISTORY: MachineEvent[] = Array.from({ length: 50 }, (_, index) => ({ event: index % 2 ? "paired" : "disconnected", actor: "machine", at: 1000 - index }));
const EVENTS: MachineEvent[] = [
  { event: "paired", at: 1 },
  { event: "disconnected", at: 2 },
  { event: "disconnected", actor: "this", at: 3 },
  { event: "disconnected", actor: "machine", at: 4 },
  { event: "accessEnded", actor: "this", at: 5 },
];
const NAMES = ["Studio", "  Studio  ", "", "a\u0007b", "x".repeat(100), "x".repeat(101), "😀".repeat(64), "😀".repeat(65), "tab\there", "  spaced  "];
const CHANGES = [{ name: "  New  " }, { name: "   " }, { icon: "rocket" }, { name: "Box", icon: "" }, {}];
const DEVICE = { name: "Mac", icon: "laptop", updatedAt: 100 };
const DEVICE_EDITS = [{ name: " Mini " }, { icon: "phone" }, { name: "" }, { icon: "" }, { name: "x".repeat(65) }];
const REMOTES = [
  { name: " Studio ", icon: "cpu", updatedAt: 200 },
  { name: "Old", updatedAt: 100 },
  { name: "", updatedAt: 300 },
  { name: "Plain", icon: "", updatedAt: 300 },
  { name: "NoStamp" },
];

const signedIn = (state: SignInProgress["state"], extra: Partial<SignInProgress> = {}): SignInProgress => ({
  signinId: "s1", provider: "codex", flow: "device", state, ...extra,
});
const SIGNED_IN: SignInProgress[] = [
  signedIn("succeeded", { accountId: "a1", reason: "account_in_use", error: "1 running session uses this account; stop it first" }),
  signedIn("succeeded", { accountId: "a1" }),
  signedIn("succeeded", { accountId: "a1", reason: "place_changed" }),
  signedIn("failed", { reason: "code_rejected", error: "The code was rejected." }),
];

export const ACCOUNT_VECTORS: Record<string, () => string> = {
  "accounts/store": accountStoreVectors,
  "accounts/view": () =>
    vectorFile([
      ...VIEW_CASES.map((input) => ({ input: { ...input, usage: USAGE, labels: LABELS, now: NOW }, output: json(viewOutput(input)) })),
      ...PLANS.map((plan) => ({ input: { plan }, output: planLabel(plan) })),
      ...SECRETS.map((secret) => ({ input: { secret }, output: { problem: secretProblem(secret.provider, secret.value), ready: secretReady(secret.provider, secret.value) } })),
      ...MANAGERS.map((manager) => ({ input: { manager }, output: credentialsState({ manager, enabled: true }) })),
      ...[true, false].flatMap((local) => (["claude", "codex", "antigravity"] as const).map((provider) => ({ input: { signIn: { local, provider } }, output: signInFlow(local, provider) }))),
      ...SIGNED_IN.map((signedIn) => ({ input: { signedIn }, output: signInNotActivated(signedIn) })),
    ]),
  "accounts/login-usage": () =>
    vectorFile([
      ...LOGIN_REPORTS.map((value) => ({ input: { report: value }, output: json(loginUsage(value ?? undefined)) })),
      ...RESET_CASES.map((input) => ({
        input: { resets: input, places: CODEX.places },
        output: { next: nextReset(input.resets)?.id ?? null, canUse: canUseReset(input, CODEX.places) },
      })),
      ...CLAUDE_RESET_CASES.map((input) => ({
        input: { resets: input, places: CLAUDE.places },
        output: { next: nextReset(input.resets)?.id ?? null, canUse: canUseReset(input, CLAUDE.places) },
      })),
      ...[{ resets: [{ id: "banked", title: "Banked reset", expiresAt: 4 }], placeIds: ["default"] }].map((input) => ({
        input: { resets: input, places: GOOGLE.places },
        output: { next: nextReset(input.resets)?.id ?? null, canUse: canUseReset(input, GOOGLE.places) },
      })),
      ...SOURCES.map((source) => ({ input: { source }, output: usageSourceKey(source) })),
      ...["claude", "codex", "opencode"].flatMap((provider) => (["subscriptionPaused", "creditsExhausted", "noSubscription", "signInExpired"] as const).map((reason) => ({ input: { accountAction: { provider, reason } }, output: accountAction(provider, reason) }))),
      ...[window("session", 1), window("modelWeekly", 2, { model: "Fable" })].map((value) => ({ input: { window: value }, output: windowKey(value) })),
      ...FILLS.map((value) => ({ input: { fill: Number.isNaN(value) ? "NaN" : value }, output: meterFill(value) })),
    ]),
  "accounts/rate-limits": () =>
    vectorFile([
      ...PERCENTS.map((value) => ({ input: { percent: Number.isNaN(value) ? "NaN" : value }, output: { clamped: clampUsedPercent(value), shown: formatUsagePercent(value), tone: usageTone(value) } })),
      ...WINDOW_MINUTES.map((minutes) => ({ input: { windowMinutes: minutes }, output: formatWindowLabel(minutes) })),
      ...DURATIONS.map((ms) => ({ input: { ms }, output: { duration: formatResetDuration(ms), countdown: formatResetCountdown(ms) } })),
      ...TOOLTIPS.map((input) => ({ input: { tooltip: { ...input, now: NOW } }, output: rateLimitWindowTooltip(input.window, NOW, input.showRemaining) })),
      ...[{ resumeAtReset: false }, { resetsAt: NOW - 1, resumeAtReset: true }, { accountBlock: "creditsExhausted" as const, provider: "codex" }, { accountBlock: "noSubscription" as const, provider: "claude" }].map((limit) => ({ input: { notice: { ...limit, now: NOW } }, output: usageLimitNotice(limit, "provider" in limit ? limit.provider : "", NOW, "24h") })),
    ]),
  "accounts/window": () =>
    inZone([
      ...[NOW + HOUR, NOW + DAY, NOW + 3 * DAY, NOW + 20 * DAY].flatMap((at) => (["12h", "24h"] as const).map((clock) => ({ dayTime: { at, clock } }))),
      { tightest: [window("session", 20), window("weekly", 70), window("monthly", 70)] },
      { tightest: [] },
      ...[null, NOW - HOUR, NOW + 4 * DAY + 20 * HOUR].map((resetsAt) => ({ meter: { resetsAt, clock: "24h" as const } })),
      { failed: { error: "chatgpt.com answered 503", readAt: NOW - 18 * MINUTE, retryAt: NOW + 4 * MINUTE } },
      { failed: { error: "down", readAt: null, retryAt: NOW - 1 } },
      { failed: { error: "down", readAt: NOW - 20_000, retryAt: null } },
      { failed: { error: "down", readAt: NOW - 9 * DAY, retryAt: null } },
      { staleRead: { error: "Claude usage request failed (429)", readAt: NOW - 8 * HOUR - 32 * MINUTE, retryAt: NOW + 47 * MINUTE, clock: "12h" as const } },
      { staleRead: { error: "Claude usage request failed (429)", readAt: NOW - 5 * HOUR, retryAt: null, clock: "24h" as const } },
      { staleRead: { error: "down", readAt: NOW - 5 * HOUR + 1, retryAt: null, clock: "24h" as const } },
      { staleRead: { error: "down", readAt: NOW - 2 * DAY, retryAt: NOW - 1, clock: "12h" as const } },
      ...[{ kind: "token" as const, expiresAt: NOW - DAY }, { kind: "token" as const, expiresAt: NOW + 400 * DAY, identity: { email: "a@b", organization: "Acme" } }, { kind: "oauth" as const, expiresAt: NOW, keyHint: "x9", identity: { organization: "undefined's Organization" } }, { kind: "apiKey" as const, keyHint: "a1b2", identity: { email: "e@x", organization: "e@x's Organization" } }].map((login) => ({ details: login })),
      ...[NOW + 2 * HOUR, NOW + 2 * DAY].map((resetsAt) => ({ limitReset: { resetsAt, clock: "12h" as const } })),
      { notice: { resetsAt: NOW + 3 * HOUR, resumeAtReset: false } },
      ...ROTATIONS.map((rotation) => ({ rotationLine: { rotation, clock: "24h" as const } })),
    ], (input) => {
      if ("dayTime" in input) return dayTimeText(input.dayTime.at, NOW, input.dayTime.clock, LOCALE);
      if ("tightest" in input) return tightestWindow(input.tightest) ?? null;
      if ("meter" in input) {
        const meter = { resetsAt: input.meter.resetsAt ?? undefined };
        return { footer: meterFooter(meter, NOW, input.meter.clock, LOCALE), title: meterTitle(meter, NOW, input.meter.clock), reset: input.meter.resetsAt == null ? null : resetTime(input.meter.resetsAt, NOW, input.meter.clock, LOCALE) };
      }
      if ("failed" in input) return failedReadText(input.failed, NOW);
      if ("staleRead" in input) return { stale: isStaleRead(input.staleRead, NOW), text: staleReadText(input.staleRead, NOW, input.staleRead.clock, LOCALE) };
      if ("details" in input) return loginDetails(input.details, NOW);
      if ("limitReset" in input) return formatUsageLimitReset(input.limitReset.resetsAt, NOW, input.limitReset.clock, LOCALE);
      if ("notice" in input) return usageLimitNotice(input.notice, "", NOW, "24h");
      const row = rotationRow({ ...CLAUDE, ...(input.rotationLine.rotation ? { rotation: input.rotationLine.rotation } : {}) });
      return row ? rotationLineText(row.line, NOW, input.rotationLine.clock, LOCALE) : null;
    }),
  "accounts/rotation": () =>
    vectorFile([
      ...[CLAUDE, DUPLICATED, OPENCODE, { ...CODEX, accounts: [CODEX.accounts[0]] }].map((snapshot) => ({ input: { accounts: snapshot }, output: rotationAccounts(snapshot).map((item) => item.id) })),
      ...ISSUE_CASES.map((input) => ({ input: { issue: input }, output: rotationControlIssue(input.snapshot ? { snapshot: input.snapshot, error: input.error ?? null } : undefined) })),
      ...ROTATIONS.map((rotation) => ({
        input: { rotation },
        output: {
          status: rotationStatus(rotation),
          row: json(rotationRow({ ...CLAUDE, ...(rotation ? { rotation } : {}) })),
          swaps: ["own", "work", "other"].map((id) => rotationSwap(rotation, id)),
        },
      })),
      { input: { row: { ...CODEX, accounts: [CODEX.accounts[0]] } }, output: rotationRow({ ...CODEX, accounts: [CODEX.accounts[0]] }) },
    ]),
  "accounts/cli-path-problem": () =>
    vectorFile([
      ...BINARIES.map(({ provider, ...inspection }) => ({ input: { provider, inspection }, output: cliPathProblem(provider as never, inspection) })),
      ...["opencode 2.1.4", "v1.2", "a1.2.3.4b", ""].map((output) => ({ input: { parse: output }, output: parseOpenCodeVersion(output) })),
      ...SEMVERS.map(([left, right]) => ({ input: { compare: [left, right] }, output: Math.sign(compareSemver(left, right)) })),
    ]),
  "accounts/folder-problem": () =>
    vectorFile(FOLDERS.map((input) => ({ input, output: folderProblem(input.harness as never, input.inspection) }))),
  "machines/history": () =>
    vectorFile([
      { input: { history: HISTORY, event: EVENTS[2] }, output: { history: withMachineEvent(HISTORY, EVENTS[2]), limit: MACHINE_HISTORY, page: HISTORY_PAGE } },
      { input: { history: [], event: EVENTS[0] }, output: { history: withMachineEvent([], EVENTS[0]), limit: MACHINE_HISTORY, page: HISTORY_PAGE } },
      ...EVENTS.map((event) => ({ input: { title: event }, output: machineEventTitle(event, "Studio", "this iPhone") })),
    ]),
  "machines/identity": () =>
    vectorFile([
      ...NAMES.map((name) => ({ input: { name }, output: { machine: machineNameProblem(name) ?? null, device: deviceNameProblem(name) ?? null } })),
      ...CHANGES.map((change) => ({ input: { change }, output: machineIdentityParams(change) })),
      ...DEVICE_EDITS.map((change) => {
        try {
          return { input: { edit: change, current: DEVICE, now: 500 }, output: { ok: editDeviceIdentity(DEVICE, change, 500) } };
        } catch (error) {
          return { input: { edit: change, current: DEVICE, now: 500 }, output: { error: (error as Error).message } };
        }
      }),
      ...REMOTES.map((remote) => ({ input: { adopt: remote, current: DEVICE }, output: adoptDeviceIdentity(DEVICE, remote as never) ?? null })),
    ]),
  "machines/icons": () =>
    vectorFile([
      { input: { list: true }, output: [...MACHINE_ICONS] },
      ...(["ssh", "paired", "this"] as const).map((via) => ({ input: { via }, output: defaultMachineIcon(via) })),
      ...(["desktop", "mobile", "web", "unknown"] as const).map((kind) => ({ input: { kind }, output: defaultDeviceIcon(kind) ?? null })),
      ...["rocket", "Rocket", "", null, "unicorn"].map((id) => ({ input: { icon: id }, output: isMachineIcon(id) })),
    ]),
  "machines/same-connection": () => {
    const pool: unknown[] = [{ kind: "open" }, { kind: "open" }, "peer-open", 1000, null];
    const pairs: [number[], number[]][] = [[[0], [0]], [[0], [1]], [[0, 2, 3], [0, 2, 3]], [[0, 2], [0, 2, 3]], [[4], [4]], [[2, 3], [3, 2]]];
    return vectorFile(pairs.map(([a, b]) => ({ input: { pool, a, b }, output: sameConnection(a.map((index) => pool[index]), b.map((index) => pool[index])) })));
  },
};
