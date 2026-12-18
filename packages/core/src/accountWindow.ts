import type { LimitWindow } from "@minicode/protocol";
import { formatClock, formatDayTime, type ClockFormat } from "./time";

/** A time today, else with its day: "15:24", "Tomorrow 09:00", "Thu 12:00", "7 Nov, 09:00". */
export function dayTimeText(at: number, now: number, clock: ClockFormat, locale?: string): string {
  return new Date(at).toDateString() === new Date(now).toDateString() ? formatClock(at, clock, locale) : formatDayTime(at, now, clock, locale);
}

/** The window closest to running out: the most used one. */
export function tightestWindow<W extends Pick<LimitWindow, "usedPercent">>(windows: readonly W[]): W | undefined {
  return windows.reduce<W | undefined>((tightest, window) => (!tightest || window.usedPercent > tightest.usedPercent ? window : tightest), undefined);
}
