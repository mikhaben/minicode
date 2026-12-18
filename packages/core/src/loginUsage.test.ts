import { describe, expect, it } from "vitest";
import type { AccountPlace, AccountsSnapshot, UsageReport, UsageReset } from "@minicode/protocol";
import { canUseReset, failedReadText, loginUsageSources, meterFill, piUsageSource, heldResetReason, isStaleRead, loginUsage, loginUsageSource, meterFooter, nextReset, resetConfirmationText, resetOutcomeMessage, resetPlaceId, staleReadText, usageSlot, usageSourceKey, windowKey } from "./loginUsage";
import { accountAction } from "./accountActions";

const NOW = new Date(2026, 9, 12, 6, 29).getTime();
const HOUR = 3_600_000;
const DAY = 24 * HOUR;

const codexFolder = { id: "default", harness: "codex", spawnable: true } as const;
const piSlot = { id: "@pi", harness: "pi", spawnable: false } as const;

describe("meter footer", () => {
  it("reads time left, then the reset's date and time on the user's clock", () => {
    expect(meterFooter({ resetsAt: NOW + 4 * DAY + 20 * HOUR }, NOW, "24h", "en-GB")).toBe("4d 20h · 17 Oct, 02:29");
    expect(meterFooter({ resetsAt: NOW + 12 * HOUR }, NOW, "12h", "en-US")).toBe("12h · Oct 12, 6:29 PM");
  });

  it("says Not started for a window no request has started", () => {
    expect(meterFooter({ resetsAt: null }, NOW, "24h", "en-GB")).toBe("Not started");
    expect(meterFooter({}, NOW, "24h", "en-GB")).toBe("Not started");
  });

  it("names a reset that already passed instead of counting down from zero", () => {
    expect(meterFooter({ resetsAt: NOW - HOUR }, NOW, "24h", "en-GB")).toBe("Reset · 12 Oct, 05:29");
  });
});

describe("Use reset", () => {
  const places = [codexFolder, piSlot];
  const resets: UsageReset[] = [{ id: "r1", title: "Full reset", expiresAt: NOW + 17 * DAY }];

  it("is offered for a login active in a Codex folder", () => {
    expect(canUseReset({ placeIds: ["default"], resets }, places)).toBe(true);
  });

  it("is not offered for a login only pi's slot holds, a parked one, or one without resets", () => {
    expect(canUseReset({ placeIds: ["@pi"], resets }, places)).toBe(false);
    expect(canUseReset({ placeIds: [], resets }, places)).toBe(false);
    expect(canUseReset({ placeIds: ["default"], resets: [] }, places)).toBe(false);
  });
});

describe("Use reset on a Claude login", () => {
  const claudeFolder = { id: "default", harness: "claude", spawnable: true } as const;
  const usable: UsageReset = { id: "grant-a", title: "New model launch: one Fable reset", expiresAt: NOW + 17 * DAY };
  const heldBack: UsageReset = { id: "grant-b", title: "Fable reset", expiresAt: NOW + DAY, unavailable: "Usable once you reach a limit it refills" };

  it("is offered for a login active in a Claude folder, spending the first usable reset through that folder", () => {
    expect(canUseReset({ placeIds: ["default"], resets: [heldBack, usable] }, [claudeFolder])).toBe(true);
    expect(nextReset([heldBack, usable])?.id).toBe("grant-a");
    expect(resetPlaceId(["@pi", "default"], [piSlot, claudeFolder])).toBe("default");
  });

  it("is not offered while every reset is held back, which keeps its reason instead", () => {
    expect(canUseReset({ placeIds: ["default"], resets: [heldBack] }, [claudeFolder])).toBe(false);
    expect(nextReset([heldBack])).toBeNull();
    expect(heldResetReason({ placeIds: ["default"], resets: [heldBack] }, [claudeFolder])).toBe("Usable once you reach a limit it refills");
    expect(heldResetReason({ placeIds: ["default"], resets: [heldBack, usable] }, [claudeFolder])).toBeNull();
    expect(heldResetReason({ placeIds: [], resets: [heldBack] }, [claudeFolder])).toBeNull();
  });

  it("words the confirmation for Claude and keeps Codex's", () => {
    expect(resetConfirmationText("claude", "Work", "Today 18:00")).toBe("Work’s Claude limits refill now. This uses the reset that expires Today 18:00; it can’t be undone.");
    expect(resetConfirmationText("codex", "Work", null)).toBe("Work’s Codex limits start over now. This spends the reset; it can’t be undone.");
  });

  it("names every refusal and says nothing was used", () => {
    expect(resetOutcomeMessage("reset")).toBeNull();
    for (const outcome of ["cooldown", "paused", "expired", "ineligible"] as const) expect(resetOutcomeMessage(outcome)).toMatch(/Nothing was used/);
    expect(resetOutcomeMessage("alreadyRedeemed")).toBe("That reset is already spent.");
  });
});

describe("where a login's usage is read", () => {
  // Defect: a login only pi's slot holds read through that slot, which runs no session and has no
  // usage of its own to read, instead of from the pool with the login pi holds.
  it("reads a login a CLI folder holds through it, and pi's or a parked one from the pool", () => {
    const places: Pick<AccountPlace, "id" | "spawnable" | "login">[] = [
      { ...codexFolder, login: { kind: "oauth", accountId: "a" } },
      { ...piSlot, login: { kind: "oauth", accountId: "b" } },
    ];
    expect(usageSlot({ id: "a", placeIds: ["default"] }, places)).toEqual({ source: "place", placeId: "default" });
    expect(usageSlot({ id: "b", placeIds: ["@pi"] }, places)).toEqual({ source: "pool" });
    expect(loginUsageSource("codex", "b", { source: "pool" })).toEqual({ kind: "pool", provider: "codex", accountId: "b" });
    expect(loginUsageSource("opencode", "k", { source: "place", placeId: "default" })).toEqual({ kind: "opencodeGo" });
  });

  // Defect: a Claude folder with a setup token assigned reads the token's usage, and the browser
  // login it keeps beside the token read through it too, so both cards showed the token's numbers.
  it("reads the token through a Claude folder it is assigned to, and the login kept beside it from the pool", () => {
    const places: Pick<AccountPlace, "id" | "spawnable" | "login">[] = [
      { id: "default", spawnable: true, login: { kind: "token", accountId: "token" } },
    ];
    expect(usageSlot({ id: "token", placeIds: ["default"] }, places)).toEqual({ source: "place", placeId: "default" });
    expect(usageSlot({ id: "browser", placeIds: ["default"] }, places)).toEqual({ source: "pool" });
  });

  // Defect: two sources filed under one key, so one login shows another's numbers.
  it("files every source under its own key", () => {
    const keys = [
      usageSourceKey({ kind: "place", provider: "claude", placeId: "default" }),
      usageSourceKey({ kind: "place", provider: "codex", placeId: "default" }),
      usageSourceKey({ kind: "pool", provider: "codex", accountId: "default" }),
      usageSourceKey({ kind: "pi", provider: "anthropic" }),
      usageSourceKey({ kind: "opencodeGo" }),
    ];
    expect(new Set(keys).size).toBe(keys.length);
  });
});

describe("a login's usage as Accounts shows it", () => {
  const weekly = { kind: "weekly", label: "Weekly", usedPercent: 85, windowMinutes: 10_080, resetsAt: NOW + DAY } as const;
  const fable = { kind: "modelWeekly", model: "Fable", label: "Fable weekly", usedPercent: 35, windowMinutes: 10_080 } as const;

  it("reads until the machine holds a read", () => {
    expect(loginUsage(undefined)).toEqual({ kind: "reading" });
  });

  // Defect: the machine's windows relabelled or reordered on the client, so the apps disagree.
  it("shows the machine's windows as it names and orders them", () => {
    const usage = loginUsage({ windows: [weekly, fable], resets: [] });
    expect(usage.kind === "windows" && usage.windows.map(window => [window.label, windowKey(window)])).toEqual([["Weekly", "weekly:"], ["Fable weekly", "modelWeekly:Fable"]]);
  });

  // Defects: a failed read replaces the numbers the login had, or loses its age and its next try.
  it("keeps the last windows beside a failed read, with when they were read and when it tries again", () => {
    const report: UsageReport = { windows: [weekly], resets: [], fetchedAt: NOW - 18 * 60_000, retryAt: NOW + 4 * 60_000, failure: { reason: "providerError", message: "chatgpt.com answered 503" } };
    const usage = loginUsage(report);
    expect(usage).toMatchObject({ kind: "windows", failedRead: { error: "chatgpt.com answered 503", readAt: NOW - 18 * 60_000, retryAt: NOW + 4 * 60_000 } });
    expect(usage.kind === "windows" && failedReadText(usage.failedRead!, NOW)).toBe("Usage from 18m ago: chatgpt.com answered 503. Retrying in 4m.");
  });

  it("words a failed read's age with the shared ago rule, so it never reads \"Usage from now ago\" or a date followed by \"ago\"", () => {
    const read = (readAt: number) => failedReadText({ error: "down", readAt, retryAt: null }, NOW);
    expect(read(NOW - 20_000)).toBe("Usage from just now: down.");
    expect(read(NOW - 5 * 60_000)).toBe("Usage from 5m ago: down.");
    expect(read(NOW - 9 * 24 * 60 * 60_000)).toMatch(/^Usage from [A-Z][a-z]{2} \d{1,2}: down\.$/);
  });

  // Defect: a login without usage shows zero percent instead of the machine's reason.
  it("says why a login has no usage", () => {
    expect(loginUsage({ windows: [], resets: [], failure: { reason: "notSignedIn", message: "Codex not signed in" } })).toEqual({ kind: "unavailable", message: "Codex not signed in" });
  });

  it("shows the provider's own reason for a refused access token beside the last numbers", () => {
    const failure = { reason: "signInExpired", message: "Codex refused the current access token (401 token_expired)" } as const;
    expect(loginUsage({ windows: [], resets: [], failure })).toEqual({ kind: "unavailable", message: failure.message });
    const usage = loginUsage({ windows: [weekly], resets: [], fetchedAt: NOW - (3 * 60 + 2) * 60_000, failure });
    expect(usage.kind === "windows" && usage.windows).toEqual([weekly]);
    expect(usage.kind === "windows" && failedReadText(usage.failedRead!, NOW)).toBe("Usage from 3h 2m ago: Codex refused the current access token (401 token_expired).");
  });
});

describe("blocked and stale usage", () => {
  const paused = { reason: "subscriptionPaused", message: "Subscription paused until its unpaid invoice is paid" } as const;
  const weekly = { kind: "weekly", label: "Weekly", usedPercent: 0, windowMinutes: 10_080, resetsAt: NOW + DAY } as const;

  it("keeps the last meters beside a bare 403 and blocks only a named account restriction", () => {
    const refused = (reason: "forbidden" | "accountRestricted") => loginUsage({ windows: [weekly], resets: [], fetchedAt: NOW - HOUR, failure: { reason, message: "Claude usage is unavailable for this account (403)" } });
    expect(refused("forbidden")).toMatchObject({ kind: "windows", windows: [weekly], failedRead: { readAt: NOW - HOUR } });
    expect(refused("accountRestricted")).toMatchObject({ kind: "blocked", reason: "accountRestricted" });
  });

  it("never shows a paused account's 0% bars, and offers Claude's billing page", () => {
    expect(loginUsage({ windows: [weekly], resets: [], fetchedAt: NOW, failure: paused })).toEqual({ kind: "blocked", message: paused.message, reason: "subscriptionPaused" });
    expect(accountAction("claude", "subscriptionPaused")).toEqual({ label: "Open billing", url: "https://claude.ai/settings/billing" });
    expect(accountAction("codex", "subscriptionPaused")).toBeNull();
  });

  it("shows exhausted credits and a plan without the product as blocked, each with its provider's page", () => {
    const credits = { reason: "creditsExhausted", message: "Your workspace is out of credits. Add credits to continue." } as const;
    expect(loginUsage({ windows: [{ ...weekly, usedPercent: 40 }], resets: [], fetchedAt: NOW, failure: credits })).toEqual({ kind: "blocked", message: credits.message, reason: "creditsExhausted" });
    expect(accountAction("codex", "creditsExhausted")).toEqual({ label: "Add credits", url: "https://chatgpt.com/settings/usage" });
    expect(accountAction("codex", "noSubscription")).toEqual({ label: "See plans", url: "https://chatgpt.com/explore/plus" });
    expect(accountAction("opencode", "noSubscription")).toEqual({ label: "See plans", url: "https://opencode.ai/go" });
    expect(accountAction("opencode", "creditsExhausted")).toEqual({ label: "Open billing", url: "https://opencode.ai/console" });
    expect(accountAction("codex", "signInExpired")).toBeNull();
  });

  it("calls numbers stale once they are older than the five-hour session window", () => {
    const read = (readAt: number | null) => ({ error: "Claude usage request failed (429)", readAt, retryAt: NOW + 47 * 60_000 });
    expect(isStaleRead(read(NOW - 5 * HOUR + 1), NOW)).toBe(false);
    expect(isStaleRead(read(NOW - 5 * HOUR), NOW)).toBe(true);
    expect(isStaleRead(read(null), NOW)).toBe(false);
    expect(staleReadText(read(NOW - 3 * HOUR), NOW, "24h", "en-GB")).toBe("Usage could not be read since 03:29: Claude usage request failed (429). Retrying in 47m.");
  });
});


it.each([[0, 0], [0.3, 1], [42.6, 43], [130, 100]])("a %s%% meter fills %s%%", (used, fill) => {
  expect(meterFill(used)).toBe(fill);
});

it.each([
  ["pi:anthropic/claude-sonnet-5", { kind: "pi", provider: "anthropic" }],
  ["pi: openai-codex/gpt-6", { kind: "pi", provider: "openai-codex" }],
  ["pi:openrouter/some-model", undefined],
  ["pi:anthropic/", undefined],
  ["claude:opus", undefined],
])("Pi model %s reads %j", (model, source) => {
  expect(piUsageSource(model)).toEqual(source);
});

it("names each readable usage source of a provider once", () => {
  const place = { id: "default", spawnable: true, login: { accountId: "active" } };
  const snapshot = { places: [place], accounts: [{ id: "active", placeIds: ["default"] }, { id: "parked", placeIds: [] }] } as unknown as AccountsSnapshot;
  expect(loginUsageSources("opencode", snapshot)).toEqual([{ kind: "opencodeGo" }]);
  expect(loginUsageSources("claude", snapshot)).toEqual([
    { kind: "place", provider: "claude", placeId: "default" }, { kind: "pool", provider: "claude", accountId: "parked" },
  ]);
});
