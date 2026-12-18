import { describe, expect, it } from "vitest";
import {
  clampUsedPercent,
  usageTone,
  formatResetCountdown,
  formatResetDuration,
  formatUsageLimitReset,
  usageLimitNotice,
  formatUsagePercent,
  formatWindowLabel,
  rateLimitWindowTooltip,
} from "./rateLimits";

it.each([[69, "normal"], [69.6, "warning"], [70, "warning"], [89, "warning"], [89.6, "danger"], [90, "danger"], [100, "danger"]] as const)("colors %s%% used as %s", (percent, tone) => {
  expect(usageTone(percent)).toBe(tone);
});

describe("formatWindowLabel", () => {
  it("uses the compact 5h / wk labels", () => {
    expect(formatWindowLabel(300)).toBe("5h");
    expect(formatWindowLabel(10_080)).toBe("wk");
    expect(formatWindowLabel(60)).toBe("1h");
    expect(formatWindowLabel(45)).toBe("45m");
    expect(formatWindowLabel(1_440)).toBe("1d");
  });
});

describe("formatResetDuration", () => {
  it("floors to whole units", () => {
    expect(formatResetDuration(47 * 60_000)).toBe("47m");
    expect(formatResetDuration(3 * 3_600_000 + 54 * 60_000)).toBe("3h 54m");
    expect(formatResetDuration(3 * 3_600_000)).toBe("3h");
    expect(formatResetDuration(6 * 86_400_000 + 7 * 3_600_000)).toBe("6d 7h");
    expect(formatResetDuration(2 * 86_400_000)).toBe("2d");
  });

  it("reports an expired window as now", () => {
    expect(formatResetDuration(0)).toBe("now");
    expect(formatResetDuration(-1_000)).toBe("now");
  });
});

describe("formatResetCountdown", () => {
  it("prefixes remaining time", () => {
    expect(formatResetCountdown(2 * 3_600_000 + 33 * 60_000)).toBe(
      "Resets in 2h 33m",
    );
    expect(formatResetCountdown(0)).toBe("Resets now");
  });
});

describe("formatUsagePercent", () => {
  it("rounds to a whole percent", () => {
    expect(formatUsagePercent(58.4)).toBe("58%");
    expect(formatUsagePercent(58.6)).toBe("59%");
    expect(clampUsedPercent(140)).toBe(100);
  });
});

describe("rateLimitWindowTooltip", () => {
  it("includes used percent and remaining time", () => {
    const now = Date.parse("2026-08-27T08:00:00Z");
    expect(
      rateLimitWindowTooltip(
        {
          usedPercent: 42.4,
          windowMinutes: 300,
          resetsAt: now + 2 * 3_600_000 + 33 * 60_000,
        },
        now,
      ),
    ).toBe("42% used · Resets in 2h 33m");
  });

  it("shows remaining percent with a reset countdown", () => {
    const now = Date.parse("2026-08-27T08:00:00Z");
    expect(
      rateLimitWindowTooltip(
        {
          usedPercent: 42.4,
          windowMinutes: 300,
          resetsAt: now + 2 * 3_600_000,
        },
        now,
        true,
      ),
    ).toBe("58% remaining · Resets in 2h");
  });

  it.each([
    [0, "100%"],
    [100, "0%"],
    [-10, "100%"],
    [110, "0%"],
  ])(
    "clamps %s used before showing remaining usage",
    (usedPercent, remaining) => {
      expect(
        rateLimitWindowTooltip(
          { usedPercent, windowMinutes: 10_080, resetsAt: null },
          0,
          true,
        ),
      ).toBe(`${remaining} remaining · wk window`);
    },
  );
});

describe("formatUsageLimitReset", () => {
  // Defects: the date shown for a reset later today, missing for one on another day, or the user's clock ignored.
  it("shows the reset time, its date when not today, and what is left", () => {
    const now = new Date(2026, 8, 25, 22, 34).getTime();
    const today = new Date(2026, 8, 25, 23, 50).getTime();
    expect(formatUsageLimitReset(today, now, "24h", "en-GB")).toBe("23:50 · in 1h 16m");
    const tomorrow = new Date(2026, 8, 26, 3, 16).getTime();
    expect(formatUsageLimitReset(tomorrow, now, "24h", "en-US")).toBe("Sep 26, 03:16 · in 4h 42m");
    expect(formatUsageLimitReset(tomorrow, now, "12h", "en-US")).toMatch(/^Sep 26, 3:16\sAM · in 4h 42m$/);
  });
});

describe("usageLimitNotice", () => {
  // Defects: a passed or unknown reset still offers the switch, the sentence loses the reset time, or the
  // switch keeps "Resume at reset" once it is on.
  it("says when the window resets and labels the switch by its state", () => {
    const now = new Date(2026, 8, 25, 22, 34).getTime();
    const later = new Date(2026, 8, 25, 23, 50).getTime();
    expect(usageLimitNotice({ resetsAt: later, resumeAtReset: true }, "claude", now, "24h")).toEqual({ waiting: true, switchLabel: "Resuming at reset",
      text: `The turn stopped here. The window resets at ${formatUsageLimitReset(later, now, "24h")}.`, blocked: false, action: null });
    expect(usageLimitNotice({ resetsAt: now - 1 }, "claude", now, "24h")).toEqual({ waiting: false, switchLabel: "Resume at reset", text: "The turn stopped here. The window has reset.", blocked: false, action: null });
    expect(usageLimitNotice({ resetsAt: null }, "claude", now, "24h")).toEqual({ waiting: false, switchLabel: "Resume at reset", text: "The turn stopped here until the usage window resets.", blocked: false, action: null });
  });

  it("offers a blocked account's own action instead of any resume, even with a reset time", () => {
    const now = new Date(2026, 8, 25, 22, 34).getTime();
    const notice = usageLimitNotice({ resetsAt: now + 60 * 60_000, resumeAtReset: true, accountBlock: "creditsExhausted" }, "codex", now, "24h");
    expect(notice).toEqual({ waiting: false, switchLabel: "", text: "The account refused this turn. It won't continue by itself.", blocked: true,
      action: { label: "Add credits", url: "https://chatgpt.com/settings/usage" } });
    expect(usageLimitNotice({ accountBlock: "accountRestricted" }, "codex", now, "24h")).toMatchObject({ waiting: false, blocked: true, action: null });
  });
});
