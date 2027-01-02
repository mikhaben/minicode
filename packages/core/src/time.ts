/**
 * Date and time-of-day text for both apps. `locale` defaults to the device's; tests pin one.
 * Days are local calendar days, never 24-hour windows.
 */
export type ClockFormat = "12h" | "24h";

const DAY_MS = 86_400_000;

const SHAPES = {
  date: { day: "numeric", month: "short" },
  dateWithYear: { day: "numeric", month: "short", year: "numeric" },
  clock24h: { hour: "2-digit", minute: "2-digit", hourCycle: "h23" },
  clock12h: { hour: "numeric", minute: "2-digit", hourCycle: "h12" },
  weekday: { weekday: "short" },
  weekdayLong: { weekday: "long" },
} as const satisfies Record<string, Intl.DateTimeFormatOptions>;

const FORMATTER_LIFE_MS = 5_000;
const formatters = new Map<string, Intl.DateTimeFormat>();
let formattersSince = 0;

function formatAs(shape: keyof typeof SHAPES, at: number, locale: string | undefined): string {
  const now = Date.now();
  if (Math.abs(now - formattersSince) >= FORMATTER_LIFE_MS) { formatters.clear(); formattersSince = now; }
  const key = `${shape} ${locale ?? ""}`;
  let formatter = formatters.get(key);
  if (!formatter) formatters.set(key, formatter = new Intl.DateTimeFormat(locale, SHAPES[shape]));
  return formatter.format(at);
}

/** Compact age for list rows: "now", "5m", "2h 5m", "3d", then `formatDate`. */
export function formatRelative(value: number, now: number, locale?: string): string {
  if (!Number.isFinite(value) || value <= 0) return "";
  const age = compactAge(value, now);
  if (age === "under-minute") return "now";
  if (age === "week-or-more") return formatDate(value, now, locale);
  return age.span;
}

export type AgoStyle = "compact" | "worded";

type CompactAge = "under-minute" | { span: string } | "week-or-more";

function compactAge(value: number, now: number): CompactAge {
  const seconds = Math.max(0, Math.round((now - value) / 1000));
  if (seconds < 60) return "under-minute";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return { span: `${minutes}m` };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) {
    const rest = minutes % 60;
    return { span: rest ? `${hours}h ${rest}m` : `${hours}h` };
  }
  const days = Math.floor(hours / 24);
  if (days < 7) return { span: `${days}d` };
  return "week-or-more";
}

const MS_PER_MINUTE = 60_000;
const HOUR_MINUTES = 60;
const DAY_MINUTES = 24 * HOUR_MINUTES;

export function formatAgo(value: number, now: number, style: AgoStyle, locale?: string): string {
  if (!Number.isFinite(value) || value <= 0) return "";
  if (style === "worded") {
    const minutes = Math.floor((now - value) / MS_PER_MINUTE);
    if (minutes < 1) return "Just now";
    if (minutes < HOUR_MINUTES) return `${minutes} min ago`;
    if (minutes < DAY_MINUTES) return `${Math.floor(minutes / HOUR_MINUTES)} h ago`;
    if (minutes < 2 * DAY_MINUTES) return "Yesterday";
    return formatDate(value, now, locale);
  }
  const age = compactAge(value, now);
  if (age === "under-minute") return "just now";
  if (age === "week-or-more") return formatDate(value, now, locale);
  return `${age.span} ago`;
}

/** "7 Oct" in the current year, "7 Oct 2025" in another, in the locale's order ("Oct 7" in en-US). */
export function formatDate(at: number, now: number, locale?: string): string {
  const sameYear = new Date(at).getFullYear() === new Date(now).getFullYear();
  return formatAs(sameYear ? "date" : "dateWithYear", at, locale);
}

/** "09:05" on a 24-hour clock, "9:05 AM" on a 12-hour one. */
export function formatClock(at: number, clock: ClockFormat, locale?: string): string {
  return formatAs(`clock${clock}`, at, locale);
}

/** A stored "HH:MM" time, such as an automation's trigger, on the user's clock; other text unchanged. */
export function formatClockText(hhmm: string, clock: ClockFormat, locale?: string): string {
  const match = /^(\d{1,2}):(\d{2})$/.exec(hhmm);
  if (!match) return hhmm;
  return formatClock(new Date(2000, 0, 1, Number(match[1]), Number(match[2])).getTime(), clock, locale);
}

/**
 * "Today 09:05", "Yesterday 21:40", "Tomorrow 09:00", "Mon 09:00" within six days either way,
 * else `formatDate` and the time: "7 Oct, 09:00", "7 Oct 2025, 09:00".
 */
export function formatDayTime(at: number, now: number, clock: ClockFormat, locale?: string): string {
  const time = formatClock(at, clock, locale);
  const days = calendarDays(now, at);
  if (days === 0) return `Today ${time}`;
  if (days === -1) return `Yesterday ${time}`;
  if (days === 1) return `Tomorrow ${time}`;
  if (Math.abs(days) <= 6) return `${formatAs("weekday", at, locale)} ${time}`;
  return `${formatDate(at, now, locale)}, ${time}`;
}

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const NEXT_WEEKDAY_SPAN_MS = 7 * DAY_MS;

export function formatNextRun(at: number, now: number, clock: ClockFormat, locale?: string): string {
  const time = formatClock(at, clock, locale);
  const ahead = at - now;
  if (ahead < HOUR_MS) return `in ${Math.max(1, Math.round(ahead / MINUTE_MS))}m at ${time}`;
  if (ahead < DAY_MS) return `in ${Math.floor(ahead / HOUR_MS)}h at ${time}`;
  if (ahead < NEXT_WEEKDAY_SPAN_MS) return `next ${formatAs("weekday", at, locale)} ${time}`;
  const sameYear = new Date(at).getFullYear() === new Date(now).getFullYear();
  return sameYear ? `${formatDate(at, now, locale)} ${time}` : `${formatDate(at, now, locale)}, ${time}`;
}

export function clockTimesIn(text: string, clock: ClockFormat, locale?: string): string {
  return text.replace(/(?<!\d)(\d{1,2}):(\d{2}) ?(AM|PM)(?![A-Za-z0-9])/g, (whole, hours: string, minutes: string, meridiem: string) => {
    const hour = Number(hours);
    if (hour < 1 || hour > 12) return whole;
    return formatClockText(`${String((hour % 12) + (meridiem === "PM" ? 12 : 0)).padStart(2, "0")}:${minutes}`, clock, locale);
  });
}

/**
 * A day heading among messages: "Today", "Yesterday", "Tomorrow", the weekday within six days
 * either way ("Monday"), else `formatDate`: "7 Oct", "7 Oct 2025".
 */
export function formatDayLabel(at: number, now: number, locale?: string): string {
  const days = calendarDays(now, at);
  if (days === 0) return "Today";
  if (days === -1) return "Yesterday";
  if (days === 1) return "Tomorrow";
  if (Math.abs(days) <= 6) return formatAs("weekdayLong", at, locale);
  return formatDate(at, now, locale);
}

/** When `at`'s local calendar day began; two times share a day exactly when these match. */
export function localDay(at: number): number {
  const date = new Date(at);
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

/** The locale's own clock (Intl `hourCycle` h11 or h12 means 12-hour). */
export function localeClock(locale?: string): ClockFormat {
  const { hourCycle, hour12 }: { hourCycle?: string; hour12?: boolean } = new Intl.DateTimeFormat(locale, { hour: "numeric" }).resolvedOptions();
  const twelve = hourCycle ? hourCycle === "h11" || hourCycle === "h12" : hour12 === true;
  return twelve ? "12h" : "24h";
}

/** Minicode's worked-for duration: rounded seconds, at least one, then minutes and seconds. */
export function formatElapsed(elapsedMs: number | null): string | null {
  if (elapsedMs == null) return null;
  const totalSec = Math.max(1, Math.round(elapsedMs / 1000));
  if (totalSec < 60) return `${totalSec}s`;
  const minutes = Math.floor(totalSec / 60);
  const seconds = totalSec % 60;
  return seconds ? `${minutes}m ${seconds}s` : `${minutes}m`;
}

/** Whole local calendar days from `from` to `to`; rounding absorbs 23- and 25-hour DST days. */
function calendarDays(from: number, to: number): number {
  return Math.round((localDay(to) - localDay(from)) / DAY_MS);
}
