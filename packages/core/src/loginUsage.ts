import type { AccountPlace, AccountsSnapshot, AccountView, LimitWindow, ResetOutcome, UsageFailureReason, UsageReport, UsageReset, UsageSource } from "@minicode/protocol";
import { clampUsedPercent, formatResetDuration, type RateLimitProvider } from "./rateLimits";
import { dayTimeText } from "./accountWindow";
import { formatAgo, formatClock, formatDate, type ClockFormat } from "./time";

/**
 * Where a login's usage is read: through the first folder that runs sessions
 * on it, else from the pool. A Claude folder with a token assigned runs the
 * token, so the login it keeps beside the token reads from the pool.
 */
export type UsageSlot = { source: "place"; placeId: string } | { source: "pool" };

export function usageSlot(
  account: Pick<AccountView, "id" | "placeIds">,
  places: readonly Pick<AccountPlace, "id" | "spawnable" | "login">[],
): UsageSlot {
  const placeId = account.placeIds.find((id) =>
    places.some((place) => place.id === id && place.spawnable && place.login?.accountId === account.id),
  );
  return placeId ? { source: "place", placeId } : { source: "pool" };
}

/** Whose usage a login shows; an OpenCode key shows its OpenCode Go subscription's. */
export function loginUsageSource(provider: RateLimitProvider | "antigravity", accountId: string, slot: UsageSlot): UsageSource {
  if (provider === "opencode") return { kind: "opencodeGo" };
  return slot.source === "place"
    ? { kind: "place", provider, placeId: slot.placeId }
    : { kind: "pool", provider, accountId };
}

export function readsUsage(
  provider: RateLimitProvider | "antigravity",
  account: Pick<AccountView, "id" | "placeIds">,
  places: readonly Pick<AccountPlace, "id" | "spawnable" | "login">[],
): boolean {
  return provider !== "opencode" || usageSlot(account, places).source === "place";
}

export function loginUsageSources(
  provider: RateLimitProvider | "antigravity",
  snapshot: Pick<AccountsSnapshot, "accounts" | "places"> | undefined,
): UsageSource[] {
  const sources = new Map<string, UsageSource>();
  for (const account of snapshot?.accounts ?? []) {
    if (!readsUsage(provider, account, snapshot!.places)) continue;
    const source = loginUsageSource(provider, account.id, usageSlot(account, snapshot!.places));
    sources.set(usageSourceKey(source), source);
  }
  return [...sources.values()];
}

export function meterFill(usedPercent: number): number {
  const used = clampUsedPercent(usedPercent);
  return used > 0 ? Math.max(1, Math.round(used)) : 0;
}

export function piUsageSource(model: string): { kind: "pi"; provider: "anthropic" | "openai-codex" } | undefined {
  if (!model.startsWith("pi:")) return undefined;
  const route = model.slice(3).trim(), slash = route.indexOf("/");
  if (slash < 0 || slash === route.length - 1) return undefined;
  const provider = route.slice(0, slash);
  return provider === "anthropic" || provider === "openai-codex" ? { kind: "pi", provider } : undefined;
}

/** The key a machine's usage of `source` is kept under. */
export function usageSourceKey(source: UsageSource): string {
  switch (source.kind) {
    case "place": return `${source.provider}:${source.placeId}`;
    case "pool": return `${source.provider}:pool:${source.accountId}`;
    case "pi": return `pi:${source.provider}`;
    default: return source.kind;
  }
}

/** A window's name across reads: its kind, and the model a model's own weekly limit is for. */
export const windowKey = (window: Pick<LimitWindow, "kind" | "model">) => `${window.kind}:${window.model ?? ""}`;

/** The last usage read failed; the windows shown are an older read's. */
export type FailedRead = {
  error: string;
  /** When the shown numbers were read. */
  readAt: number | null;
  retryAt: number | null;
};

export type LoginUsage =
  | { kind: "reading" }
  | { kind: "unavailable"; message: string }
  | { kind: "blocked"; message: string; reason: UsageFailureReason }
  | { kind: "windows"; windows: LimitWindow[]; failedRead: FailedRead | null };

/**
 * A login's usage as it shows: reading until its machine holds a read (it reads a followed source
 * at once), the reason there is none, or its windows with a failed later read beside them.
 */
export function loginUsage(report: UsageReport | undefined): LoginUsage {
  if (!report) return { kind: "reading" };
  const failure = report.failure ?? null;
  if (failure && blocksAccount(failure.reason)) return { kind: "blocked", message: failure.message, reason: failure.reason };
  const message = failure?.message ?? "Usage unavailable";
  if (report.windows.length > 0)
    return {
      kind: "windows",
      windows: report.windows,
      failedRead: failure ? { error: message, readAt: report.fetchedAt ?? null, retryAt: report.retryAt ?? null } : null,
    };
  return { kind: "unavailable", message };
}

export function nextReset(resets: readonly UsageReset[]): UsageReset | null {
  return (
    resets
      .filter((reset) => reset.unavailable == null)
      .sort(
        (a, b) => (a.expiresAt ?? Number.POSITIVE_INFINITY) - (b.expiresAt ?? Number.POSITIVE_INFINITY),
      )[0] ?? null
  );
}

export function resetPlaceId(
  placeIds: readonly string[],
  places: readonly Pick<AccountPlace, "id" | "harness" | "spawnable">[],
): string | null {
  return (
    placeIds.find((id) =>
      places.some((place) => place.id === id && place.spawnable && (place.harness === "codex" || place.harness === "claude" || place.harness === "antigravity")),
    ) ?? null
  );
}

export function canUseReset(
  login: { placeIds: readonly string[]; resets: readonly UsageReset[] },
  places: readonly Pick<AccountPlace, "id" | "harness" | "spawnable">[],
): boolean {
  return nextReset(login.resets) !== null && resetPlaceId(login.placeIds, places) !== null;
}

export function heldResetReason(
  login: { placeIds: readonly string[]; resets: readonly UsageReset[] },
  places: readonly Pick<AccountPlace, "id" | "harness" | "spawnable">[],
): string | null {
  if (nextReset(login.resets) !== null || resetPlaceId(login.placeIds, places) === null) return null;
  const held = login.resets
    .filter((reset) => reset.unavailable != null)
    .sort((a, b) => (a.expiresAt ?? Number.POSITIVE_INFINITY) - (b.expiresAt ?? Number.POSITIVE_INFINITY))[0];
  return held?.unavailable ?? null;
}

export function resetConfirmationText(provider: "claude" | "codex" | "antigravity", name: string, expires: string | null): string {
  const until = expires ? ` that expires ${expires}` : "";
  if (provider === "antigravity") return `${name}’s Google quota refills now. This uses the reset${until}; it can’t be undone.`;
  return provider === "claude"
    ? `${name}’s Claude limits refill now. This uses the reset${until}; it can’t be undone.`
    : `${name}’s Codex limits start over now. This spends the reset${until}; it can’t be undone.`;
}

export function resetOutcomeMessage(outcome: ResetOutcome): string | null {
  switch (outcome) {
    case "reset": return null;
    case "noCredit": return "No banked resets are available.";
    case "alreadyRedeemed": return "That reset is already spent.";
    case "nothingToReset": return "There’s no active usage to reset.";
    case "cooldown": return "Another reset on this account is still going through. Nothing was used; try again in a minute.";
    case "paused": return "This reset is paused. Nothing was used.";
    case "expired": return "This reset has expired. Nothing was used.";
    case "ineligible": return "This reset isn’t available any more. Nothing was used.";
    default: return "Unknown reset outcome. Refresh usage before another reset.";
  }
}

/** "4d 20h · 17 Oct, 02:29": time left, then the reset's date and time; "Not started" before the first request. */
export function meterFooter(window: Pick<LimitWindow, "resetsAt">, now: number, clock: ClockFormat, locale?: string): string {
  if (window.resetsAt == null) return "Not started";
  const at = resetTime(window.resetsAt, now, clock, locale);
  if (window.resetsAt <= now) return `Reset · ${at}`;
  return `${formatResetDuration(window.resetsAt - now)} · ${at}`;
}

/** "17 Oct, 02:29": a window's reset as a date and a time on the user's clock. */
export function resetTime(at: number, now: number, clock: ClockFormat, locale?: string): string {
  return `${formatDate(at, now, locale)}, ${formatClock(at, clock, locale)}`;
}

/** "Usage from 18m ago: chatgpt.com answered 503. Retrying in 4m." */
export function failedReadText(read: FailedRead, now: number): string {
  const head =
    read.readAt != null
      ? `Usage from ${formatAgo(read.readAt, now, "compact")}: ${read.error}.`
      : `Usage could not be read: ${read.error}.`;
  return read.retryAt != null && read.retryAt > now
    ? `${head} Retrying in ${formatResetDuration(read.retryAt - now)}.`
    : head;
}

export const STALE_READ_AFTER_MS = 5 * 60 * 60_000;

export function isStaleRead(read: FailedRead, now: number): boolean {
  return read.readAt != null && now - read.readAt >= STALE_READ_AFTER_MS;
}

export function staleReadText(read: FailedRead, now: number, clock: ClockFormat, locale?: string): string {
  const since = read.readAt != null ? ` since ${dayTimeText(read.readAt, now, clock, locale)}` : "";
  const head = `Usage could not be read${since}: ${read.error}.`;
  return read.retryAt != null && read.retryAt > now
    ? `${head} Retrying in ${formatResetDuration(read.retryAt - now)}.`
    : head;
}

const BLOCKING_REASONS: readonly UsageFailureReason[] = ["subscriptionPaused", "creditsExhausted", "noSubscription", "accountRestricted"];

export function blocksAccount(reason: UsageFailureReason): boolean {
  return BLOCKING_REASONS.includes(reason);
}
