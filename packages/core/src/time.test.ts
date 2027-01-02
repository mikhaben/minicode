import { afterEach, describe, expect, it, vi } from "vitest";
import { formatAgo, formatClock, formatClockText, formatDate, formatDayLabel, formatDayTime, formatRelative, localDay, localeClock } from "./time";
import { formatElapsed } from "./index";

it.each([
  [null, null], [-1000, "1s"], [0, "1s"], [1499, "1s"], [1500, "2s"],
  [59499, "59s"], [59500, "1m"], [60500, "1m 1s"], [120000, "2m"], [3600000, "60m"],
] as const)("keeps Minicode's worked-for duration for %s ms", (value, expected) => {
  expect(formatElapsed(value)).toBe(expected);
});

// Dates are built with local-time constructors, so every case holds in any machine timezone.
const local = (year: number, month: number, day: number, hour = 12, minute = 0) => new Date(year, month - 1, day, hour, minute).getTime();
const SECOND = 1000, MINUTE = 60 * SECOND, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

describe("formatRelative", () => {
  const now = local(2026, 10, 12);
  const ago = (ms: number) => formatRelative(now - ms, now, "en-GB");

  // Defects: an off-by-one at a unit boundary, or the old "Oct 2" with no year for last year's rows.
  it("steps from now to minutes, hours, days, then a date", () => {
    expect(formatRelative(0, now)).toBe("");
    expect(ago(59 * SECOND)).toBe("now");
    expect(ago(60 * SECOND)).toBe("1m");
    expect(ago(59 * MINUTE)).toBe("59m");
    expect(ago(2 * HOUR + 5 * MINUTE)).toBe("2h 5m");
    expect(ago(DAY)).toBe("1d");
    expect(ago(6 * DAY + 23 * HOUR)).toBe("6d");
    expect(ago(7 * DAY)).toBe("5 Oct");
    expect(formatRelative(local(2025, 12, 20), local(2026, 1, 3), "en-GB")).toBe("20 Dec 2025");
  });
});

describe("formatAgo", () => {
  const now = local(2026, 10, 12);
  const ago = (ms: number, style: "compact" | "worded") => formatAgo(now - ms, now, style, "en-GB");

  it("keeps the compact style beside formatRelative's units, so a status line never reads \"now ago\" or \"5 Oct ago\"", () => {
    expect(ago(59 * SECOND, "compact")).toBe("just now");
    expect(ago(2 * HOUR + 5 * MINUTE, "compact")).toBe("2h 5m ago");
    expect(ago(6 * DAY, "compact")).toBe("6d ago");
    expect(ago(7 * DAY, "compact")).toBe("5 Oct");
  });

  it("keeps MiniBot's worded archive steps on whole minutes, so a row never reads \"0 min ago\" or jumps past Yesterday", () => {
    expect(ago(59 * SECOND, "worded")).toBe("Just now");
    expect(ago(-5 * MINUTE, "worded")).toBe("Just now");
    expect(ago(MINUTE, "worded")).toBe("1 min ago");
    expect(ago(HOUR - 1, "worded")).toBe("59 min ago");
    expect(ago(DAY - 1, "worded")).toBe("23 h ago");
    expect(ago(2 * DAY - 1, "worded")).toBe("Yesterday");
    expect(ago(2 * DAY, "worded")).toBe("10 Oct");
  });

  it("says nothing for a missing time in either style", () => {
    expect(formatAgo(0, now, "compact")).toBe("");
    expect(formatAgo(Number.NaN, now, "worded")).toBe("");
  });
});

describe("formatDate", () => {
  // Defects: the year dropped across New Year, shown in the current year, or a hard-coded day-month order.
  it("adds the year only for another calendar year, in the locale's order", () => {
    const newYear = local(2027, 1, 1, 0, 30);
    expect(formatDate(local(2026, 12, 31, 23, 0), newYear, "en-GB")).toBe("31 Dec 2026");
    expect(formatDate(local(2026, 12, 31, 23, 0), newYear, "en-US")).toBe("Dec 31, 2026");
    expect(formatDate(local(2027, 1, 1, 0, 5), newYear, "en-GB")).toBe("1 Jan");
    expect(formatDate(local(2026, 10, 7), local(2026, 10, 12), "en-US")).toBe("Oct 7");
  });
});

describe("formatClock", () => {
  // Defects: the locale's clock winning over the user's choice, "24:00" or "0:00" at midnight, "0:00 PM" at noon.
  it("uses the chosen clock whatever the locale prefers", () => {
    expect(formatClock(local(2026, 10, 12, 9, 5), "24h", "en-US")).toBe("09:05");
    expect(formatClock(local(2026, 10, 12, 0, 0), "24h", "en-US")).toBe("00:00");
    expect(formatClock(local(2026, 10, 12, 12, 0), "24h", "en-US")).toBe("12:00");
    expect(formatClock(local(2026, 10, 12, 9, 5), "12h", "en-US")).toMatch(/^9:05\sAM$/);
    expect(formatClock(local(2026, 10, 12, 0, 0), "12h", "en-US")).toMatch(/^12:00\sAM$/);
    expect(formatClock(local(2026, 10, 12, 12, 0), "12h", "en-US")).toMatch(/^12:00\sPM$/);
    expect(formatClock(local(2026, 10, 12, 21, 40), "12h", "en-GB")).toMatch(/^9:40\spm$/);
  });

  // Defect: a trigger's stored "HH:MM" shown raw instead of on the user's clock.
  it("shows a stored HH:MM on the chosen clock", () => {
    expect(formatClockText("00:00", "12h", "en-US")).toMatch(/^12:00\sAM$/);
    expect(formatClockText("12:00", "12h", "en-US")).toMatch(/^12:00\sPM$/);
    expect(formatClockText("21:40", "12h", "en-US")).toMatch(/^9:40\sPM$/);
    expect(formatClockText("9:05", "24h", "en-US")).toBe("09:05");
    expect(formatClockText("soon", "24h", "en-US")).toBe("soon");
  });
});

describe("formatDayTime", () => {
  const time = (at: number, now: number) => formatDayTime(at, now, "24h", "en-GB");

  // Defect: "Today" and "Yesterday" decided by 24-hour windows instead of the calendar day.
  it("names the calendar day across midnight", () => {
    const pastMidnight = local(2026, 10, 12, 0, 10);
    expect(time(local(2026, 10, 11, 23, 50), pastMidnight)).toBe("Yesterday 23:50");
    expect(time(local(2026, 10, 12, 23, 50), pastMidnight)).toBe("Today 23:50");
    expect(time(local(2026, 10, 13, 0, 10), local(2026, 10, 12, 23, 50))).toBe("Tomorrow 00:10");
  });

  // Defects: a weekday shown for a date a week or more away, which reads as this week, or no year for last year.
  it("uses a weekday within six days and a date beyond", () => {
    const monday = local(2026, 10, 12);
    expect(time(local(2026, 10, 16, 9, 0), monday)).toBe("Fri 09:00");
    expect(time(local(2026, 10, 6, 9, 0), monday)).toBe("Tue 09:00");
    expect(time(local(2026, 10, 5, 9, 0), monday)).toBe("5 Oct, 09:00");
    expect(time(local(2025, 10, 5, 9, 0), monday)).toBe("5 Oct 2025, 09:00");
    expect(formatDayTime(local(2026, 10, 5, 21, 0), monday, "12h", "en-US")).toMatch(/^Oct 5, 9:00\sPM$/);
  });
});

describe("localeClock", () => {
  it("reads a 12-hour locale as 12h and a 24-hour locale as 24h", () => {
    expect(localeClock("en-US")).toBe("12h");
    expect(localeClock("en-GB")).toBe("24h");
  });
});

describe("formatDayLabel", () => {
  const label = (at: number, now: number) => formatDayLabel(at, now, "en-GB");
  const now = local(2026, 10, 12, 0, 10);

  // Defects: "Today" or "Yesterday" decided by 24-hour windows, a weekday for a date a week or more
  // back (it reads as this week), or a date without its year from an earlier year.
  it("names today, yesterday, a weekday within six days, then the date with the year when it differs", () => {
    expect(label(local(2026, 10, 12, 0, 5), now)).toBe("Today");
    expect(label(local(2026, 10, 11, 23, 50), now)).toBe("Yesterday");
    expect(label(local(2026, 10, 6, 9, 0), now)).toBe("Tuesday");
    expect(label(local(2026, 10, 5, 23, 59), now)).toBe("5 Oct");
    expect(label(local(2025, 12, 20), local(2026, 1, 3))).toBe("20 Dec 2025");
  });

  // Defect: two times on one local day treated as different days, or midnight joining two days.
  it("shares a local day exactly within one calendar day", () => {
    expect(localDay(local(2026, 10, 12, 0, 0))).toBe(localDay(local(2026, 10, 12, 23, 59)));
    expect(localDay(local(2026, 10, 11, 23, 59))).not.toBe(localDay(local(2026, 10, 12, 0, 0)));
  });
});

describe("shared formatters", () => {
  const zone = process.env.TZ;
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    if (zone === undefined) delete process.env.TZ; else process.env.TZ = zone;
  });

  it("builds one formatter for a screen of old rows, whatever their number", () => {
    vi.useFakeTimers({ now: local(2031, 3, 1) });
    const build = vi.spyOn(Intl, "DateTimeFormat");
    for (let row = 0; row < 500; row++) formatRelative(Date.now() - (8 + row % 40) * DAY, Date.now(), "en-GB");
    expect(build.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it("follows a time zone changed while the app runs", () => {
    process.env.TZ = "UTC";
    const at = Date.UTC(2031, 2, 1, 9, 5);
    vi.useFakeTimers({ now: at });
    expect(formatClock(at, "24h", "en-GB")).toBe("09:05");
    process.env.TZ = "Asia/Tokyo";
    vi.advanceTimersByTime(5_000);
    expect(formatClock(at, "24h", "en-GB")).toBe("18:05");
  });
});
