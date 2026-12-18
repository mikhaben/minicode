import { type AgoStyle, formatAgo } from "../../src/time";

const ZONE = "America/New_York";
const LOCALE = "en-US";
const ms = (iso: string) => Date.parse(iso);
const NOW = ms("2026-11-05T15:00:00-05:00");
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

const AGO_VALUES = [
  0, -5, NOW, NOW + HOUR, NOW - 59_400, NOW - 59_500, NOW - 59_999, NOW - MINUTE, NOW - 5 * MINUTE, NOW - 59 * MINUTE,
  NOW - HOUR, NOW - 2 * HOUR, NOW - 2 * HOUR - 5 * MINUTE, NOW - DAY + 1, NOW - DAY, NOW - 2 * DAY + 1, NOW - 2 * DAY,
  NOW - 3 * DAY, NOW - 7 * DAY + HOUR, NOW - 7 * DAY, ms("2025-10-07T12:00:00-04:00"), ms("2026-01-01T02:00:00Z"),
];

const AGO_INPUTS: { value: number; now: number; style: AgoStyle }[] = AGO_VALUES.flatMap((value) =>
  (["compact", "worded"] as const).map((style) => ({ value, now: NOW, style })));

function inZone<T extends object>(cases: T[], run: (input: T) => unknown): string {
  const previous = process.env.TZ;
  process.env.TZ = ZONE;
  try {
    return `${JSON.stringify(cases.map((input) => ({ input: { zone: ZONE, locale: LOCALE, ...input }, output: run(input) })), null, 2)}\n`;
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
}

export const TIME_VECTORS: Record<string, () => string> = {
  "time/ago": () => inZone(AGO_INPUTS, (input) => formatAgo(input.value, input.now, input.style, LOCALE)),
};
