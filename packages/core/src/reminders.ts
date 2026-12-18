import { formatClock, formatClockText, type ClockFormat } from "./time";

/** Ordered reminder choices, described and timed from the caller's captured date. */
export function reminderPresets(now: Date, clock: ClockFormat): { id: string; label: string; dueAt: number | null }[] {
  const inHours = (hours: 1 | 3) => formatClock(reminderTime(`reminder:${hours}h`, now)!, clock);
  return [
    { id: "reminder:1h", label: `In 1 hour (${inHours(1)})`, dueAt: reminderTime("reminder:1h", now) },
    { id: "reminder:3h", label: `In 3 hours (${inHours(3)})`, dueAt: reminderTime("reminder:3h", now) },
    { id: "reminder:evening", label: `This evening (${formatClockText("18:00", clock)})`, dueAt: reminderTime("reminder:evening", now) },
    { id: "reminder:tomorrow", label: `Tomorrow (${formatClockText("9:00", clock)})`, dueAt: reminderTime("reminder:tomorrow", now) },
    { id: "reminder:next-week", label: `Next week (Mon ${formatClockText("9:00", clock)})`, dueAt: reminderTime("reminder:next-week", now) },
  ];
}

/**
 * When a reminder preset fires: `reminder:1h`, `reminder:3h`, `reminder:evening` (18:00 today),
 * `reminder:tomorrow` (9:00) or `reminder:next-week` (Monday 9:00); null for any other preset or
 * a time already past.
 */
export function reminderTime(preset: string, now = new Date()): number | null {
  if (preset === "reminder:1h") return now.getTime() + 60 * 60 * 1000;
  if (preset === "reminder:3h") return now.getTime() + 3 * 60 * 60 * 1000;
  const date = new Date(now);
  if (preset === "reminder:evening") {
    date.setHours(18, 0, 0, 0);
  } else if (preset === "reminder:tomorrow") {
    date.setDate(date.getDate() + 1);
    date.setHours(9, 0, 0, 0);
  } else if (preset === "reminder:next-week") {
    date.setDate(date.getDate() + ((8 - date.getDay()) % 7 || 7));
    date.setHours(9, 0, 0, 0);
  } else {
    return null;
  }
  return date.getTime() > now.getTime() ? date.getTime() : null;
}
