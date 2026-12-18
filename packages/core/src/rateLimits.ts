import type { LimitWindow, UsageLimit } from "@minicode/protocol";
import { accountAction, type AccountAction } from "./accountActions";
import { formatClock, formatDate, type ClockFormat } from "./time";

export type RateLimitProvider = "claude" | "codex" | "opencode";

/** Owner policy (2026-10-22): warn at 70% shown, danger at 90%, independently per window. */
export function usageTone(usedPercent: number): "normal" | "warning" | "danger" {
  const shown = Math.round(clampUsedPercent(usedPercent));
  return shown >= 90 ? "danger" : shown >= 70 ? "warning" : "normal";
}

/** What the window helpers read of a usage window the daemon served. */
type WindowTiming = Pick<LimitWindow, "usedPercent" | "windowMinutes" | "resetsAt">;

const SESSION_WINDOW_MINUTES = 300;
const WEEKLY_WINDOW_MINUTES = 10_080;
const MONTHLY_WINDOW_MINUTES = 43_200;

export function clampUsedPercent(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(100, Math.max(0, value));
}

export function formatUsagePercent(usedPercent: number): string {
  return `${Math.round(clampUsedPercent(usedPercent))}%`;
}

/**
 * Compact window-size label. 10080 minutes stays "wk" to match the
 * original status-bar copy.
 */
export function formatWindowLabel(windowMinutes: number): string {
  if (windowMinutes === WEEKLY_WINDOW_MINUTES) return "wk";
  if (windowMinutes === MONTHLY_WINDOW_MINUTES) return "mo";
  if (windowMinutes === SESSION_WINDOW_MINUTES) return "5h";
  if (windowMinutes === 60) return "1h";
  if (windowMinutes < 60) return `${windowMinutes}m`;
  if (windowMinutes % (60 * 24 * 7) === 0) {
    return `${windowMinutes / (60 * 24 * 7)}wk`;
  }
  if (windowMinutes % (60 * 24) === 0) {
    return `${windowMinutes / (60 * 24)}d`;
  }
  if (windowMinutes % 60 === 0) return `${windowMinutes / 60}h`;
  return `${windowMinutes}m`;
}

/**
 * Compact remaining duration, flooring to whole units: "47m", "3h 54m",
 * "6d 7h". Returns "now" once the window has already reset.
 */
export function formatResetDuration(ms: number): string {
  if (ms <= 0) return "now";
  const totalMins = Math.floor(ms / 60_000);
  if (totalMins < 60) return `${totalMins}m`;
  const hours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (hours >= 24) {
    const days = Math.floor(hours / 24);
    const remHours = hours % 24;
    return remHours > 0 ? `${days}d ${remHours}h` : `${days}d`;
  }
  return mins > 0 ? `${hours}h ${mins}m` : `${hours}h`;
}

export function formatResetCountdown(ms: number): string {
  const duration = formatResetDuration(ms);
  return duration === "now" ? "Resets now" : `Resets in ${duration}`;
}

export function rateLimitWindowTooltip(
  window: WindowTiming,
  now = Date.now(),
  showRemaining = false,
): string {
  const pct = clampUsedPercent(window.usedPercent);
  const usage = `${formatUsagePercent(showRemaining ? 100 - pct : pct)} ${showRemaining ? "remaining" : "used"}`;
  if (window.resetsAt == null) {
    return `${usage} · ${formatWindowLabel(window.windowMinutes)} window`;
  }
  return `${usage} · ${formatResetCountdown(window.resetsAt - now)}`;
}

/** What Resume on a usage limit that has reset sends, on both apps. */
export const CONTINUE_PROMPT = "Continue from where you left off.";

/** "03:16 · in 4h 42m" today, "26 Sep, 03:16 · in 1d 4h" on another day, on the user's clock. */
export function formatUsageLimitReset(resetsAt: number, now: number, clock: ClockFormat, locale?: string): string {
  const time = formatClock(resetsAt, clock, locale);
  const sameDay = new Date(resetsAt).toDateString() === new Date(now).toDateString();
  const when = sameDay ? time : `${formatDate(resetsAt, now, locale)}, ${time}`;
  return `${when} · in ${formatResetDuration(resetsAt - now)}`;
}

export const ACCOUNT_BLOCKED_NOTICE = "The account refused this turn. It won't continue by itself.";

/** A usage-limit card's words (Minicode iOS, both MiniBot apps): whether the reset is still ahead, the sentence under the title, and the Resume-at-reset switch's label. */
export function usageLimitNotice(limit: Pick<UsageLimit, "resetsAt" | "resumeAtReset" | "accountBlock">, provider: string, now: number, clock: ClockFormat): { waiting: boolean; text: string; switchLabel: string; blocked: boolean; action: AccountAction | null } {
  if (limit.accountBlock) return { waiting: false, text: ACCOUNT_BLOCKED_NOTICE, switchLabel: "", blocked: true, action: accountAction(provider, limit.accountBlock) };
  const resetsAt = limit.resetsAt ?? undefined;
  const waiting = resetsAt !== undefined && resetsAt > now;
  const text = resetsAt === undefined ? "The turn stopped here until the usage window resets."
    : waiting ? `The turn stopped here. The window resets at ${formatUsageLimitReset(resetsAt, now, clock)}.` : "The turn stopped here. The window has reset.";
  return { waiting, text, switchLabel: limit.resumeAtReset ? "Resuming at reset" : "Resume at reset", blocked: false, action: null };
}
