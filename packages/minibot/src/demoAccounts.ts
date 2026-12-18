import type { AccountProvider, AccountsSnapshot, AccountView, UsageResult, UsageSource } from "@minicode/protocol";

export const ACCOUNT_PREVIEW_STATES = ["accounts-several", "accounts-one", "accounts-full", "accounts-signing", "accounts-failed", "accounts-unavailable", "accounts-assigned-token"] as const;
export function accountPreviewFixtures(state: string) {
  const login = (id: string, provider: AccountProvider, placeIds: string[], kind: AccountView["kind"] = "oauth"): AccountView => ({
    id, provider, placeIds, kind, identityKey: id + "/synthetic", pooled: !placeIds.length || kind === "token", status: "ok", createdAt: 0, parkedAt: placeIds.length ? null : 1791374400000,
    identity: kind === "oauth" ? { email: id + "@example.test", plan: provider === "claude" ? "Max" : "Pro" } : null,
  });
  const place = (provider: AccountProvider, id: string, account: AccountView | null, liveSessions: number) => ({
    id, provider, path: "/synthetic/" + provider + "/" + id, native: id === "default", harness: id === "@pi" ? "pi" : provider,
    label: id, spawnable: id === "default", liveSessions, login: account ? { accountId: account.id, kind: account.kind } : null,
  });
  const one = state === "accounts-one", assigned = state === "accounts-assigned-token";
  const personal = login("demo", "claude", ["default"]), work = login("parked", "claude", []), token = login("studio-token", "claude", assigned ? ["default"] : [], "token");
  const claude: AccountsSnapshot = { manager: { status: "managing" }, accounts: one ? [personal] : [personal, work, token], places: [place("claude", "default", assigned ? token : personal, one ? 0 : assigned ? 1 : 2), place("claude", "@pi", null, 0)] };
  if (assigned) claude.accounts = [personal, token, login("travel-token", "claude", [], "token")];
  if (state === "accounts-unavailable") personal.status = "reconnect";
  const codexLogin = login("codex-demo", "codex", ["default"]), codexPi = login("codex-pi", "codex", ["@pi"]);
  const codex: AccountsSnapshot = { manager: { status: "managing" }, accounts: one ? [codexLogin] : [codexLogin, codexPi], places: [place("codex", "default", codexLogin, one ? 0 : 1), place("codex", "@pi", one ? null : codexPi, 0)] };
  const key = login("opencode-demo", "opencode", ["default"], "key");
  const opencode: AccountsSnapshot = { manager: { status: "managing" }, accounts: one ? [key] : [], places: [place("opencode", "default", one ? key : null, 0)] };
  return {
    accounts: { claude, codex, opencode },
    labels: { "account:demo": "Personal", "account:parked": "Work", "account:studio-token": assigned ? "Studio" : "Claude Code token", "account:travel-token": "Travel", "account:codex-demo": "alex@example.test", "account:codex-pi": "Personal" },
  };
}

export function accountPreviewUsage(state: string, claude: AccountsSnapshot, source: UsageSource, value: UsageResult | null, now: number): UsageResult | null {
  if (value?.kind !== "fetch") return value;
  const provider = "provider" in source ? source.provider : source.kind === "opencodeGo" ? "opencode" : undefined;
  const personal = provider === "claude" && (source.kind === "place" || source.kind === "pool" && source.accountId === "demo");
  const token = source.kind === "pool" && (source.accountId === "studio-token" || source.accountId === "travel-token")
    || source.kind === "place" && source.provider === "claude" && claude.places.find(place => place.id === source.placeId)?.login?.kind === "token";
  if (token || state === "accounts-unavailable" && personal) return { kind: "fetch", usage: { windows: [], resets: [], failure: { reason: "notReported", message: token ? "Claude usage is unavailable for this account" : "Usage could not be read with the current access token" } } };
  return { kind: "fetch", usage: { ...value.usage, windows: value.usage.windows.map(window => ({ ...window,
    usedPercent: personal && (state === "accounts-full" || state === "accounts-assigned-token") ? window.kind === "weekly" ? state === "accounts-full" ? 92 : 100 : state === "accounts-full" ? 100 : 0 : provider === "codex" && window.kind === "weekly" ? 71 : window.usedPercent,
    resetsAt: now + (window.kind === "weekly" ? 165 * 3_600_000 : 3 * 3_600_000),
  })), ...(state === "accounts-unavailable" && provider === "codex" ? { fetchedAt: now - 18 * 60_000, retryAt: now + 4 * 60_000, failure: { reason: "providerError" as const, message: "chatgpt.com answered 503" } } : {}) } };
}
