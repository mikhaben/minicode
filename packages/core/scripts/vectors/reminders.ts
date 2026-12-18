import { reminderTime } from "../../src/reminders";

const moments = [
  ["UTC", "2026-10-19T12:00:00Z"],
  ["UTC", "2026-10-25T22:00:00Z"],
  ["Europe/Prague", "2026-03-28T21:30:00Z"],
  ["America/New_York", "2026-10-31T23:30:00Z"],
  ["UTC", "2026-10-19T18:00:00Z"],
];
const presets = ["reminder:1h", "reminder:3h", "reminder:evening", "reminder:tomorrow", "reminder:next-week", "other"];

export const REMINDER_VECTORS: Record<string, () => string> = {
  "reminders/time": () => {
    const before = process.env.TZ;
    try {
      const cases = moments.flatMap(([timezone, iso]) => {
        process.env.TZ = timezone;
        const now = Date.parse(iso);
        return presets.map(preset => ({ input: { timezone, now, preset }, output: reminderTime(preset, new Date(now)) }));
      });
      return `${JSON.stringify(cases, null, 2)}\n`;
    } finally {
      if (before === undefined) delete process.env.TZ;
      else process.env.TZ = before;
    }
  },
};
