import { automationMentionParts } from "../../src/automationMentions";
import { automationRunPlace, automationStatusLook, type AutomationStatusFacts } from "../../src/automationStatus";
import { clockTimesIn, formatNextRun, type ClockFormat } from "../../src/time";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const ZONE = "America/New_York";
const ms = (iso: string) => Date.parse(iso);
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;
const NOW = ms("2026-11-05T15:00:00-05:00");
const YEAR_END = ms("2026-12-30T10:00:00-05:00");

function inZone<T extends object>(cases: T[], run: (input: T) => unknown): string {
  const previous = process.env.TZ;
  process.env.TZ = ZONE;
  try {
    return vectorFile(cases.map((input) => ({ input: { zone: ZONE, ...input }, output: run(input) })));
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
}

const AHEAD = [
  20 * MINUTE, 30_000, 59 * MINUTE, 60 * MINUTE, 5 * HOUR, DAY - MINUTE, DAY, 7 * DAY - MINUTE, 7 * DAY,
];
const NEXT_RUN_INPUTS: { at: number; now: number; clock: ClockFormat; locale: string }[] = [
  ...AHEAD.map((ahead) => ({ at: NOW + ahead, now: NOW })),
  { at: ms("2026-12-12T08:30:00-05:00"), now: NOW },
  { at: ms("2027-01-12T08:30:00-05:00"), now: NOW },
  { at: ms("2027-01-02T08:30:00-05:00"), now: YEAR_END },
  { at: ms("2027-01-12T08:30:00-05:00"), now: YEAR_END },
].flatMap((input) => (["en-US", "en-GB"] as const).flatMap((locale) =>
  (["12h", "24h"] as const).map((clock) => ({ ...input, clock, locale }))));

const STATUS_FACTS: AutomationStatusFacts[] = [
  { status: "brokenDeleted", targetTitle: "Weekly status", undelivered: false },
  { status: "brokenDeleted", undelivered: false },
  { status: "brokenArchived", targetTitle: "Dependency upkeep", pauseCause: "targetLost", undelivered: false },
  { status: "paused", pauseCause: "repeatedFailures", undelivered: false },
  { status: "paused", pauseCause: "targetLost", targetTitle: "Release 0.9 prep", undelivered: false },
  { status: "paused", undelivered: false },
  { status: "paused", pauseCause: "unknown", undelivered: false },
  { status: "running", nextRunAt: NOW + HOUR, undelivered: false },
  { status: "failed", undelivered: false },
  { status: "failed", undelivered: true },
  { status: "ok", nextRunAt: NOW + 20 * MINUTE, event: "review_requested", undelivered: false },
  { status: "ok", event: "review_requested", undelivered: false },
  { status: "ok", event: "merge_request_opened", undelivered: false },
  { status: "ok", event: "push_received", undelivered: false },
  { status: "ok", undelivered: false },
  { status: "unknown", nextRunAt: NOW + 5 * HOUR, undelivered: false },
];

const MENTION_TEXTS = [
  "Why did [@@Merged PRs changelog](automation:5f0c2d) fail three times in a row?",
  "[@@Release](automation:a1) vs [@@Release](automation:a2)",
  "[@@Deploy [prod\\] \\\\ nightly](automation:b-2_x)",
  "😀 [@@Daily run](automation:d1)!",
  "[@@Name](https://example.com) [@@Name](automation:) [@@](automation:a1) [@@Line\nbreak](automation:a1) @@Name",
  "",
];

const REASON_TEXTS = [
  "Missed 2 runs beyond the grace period (first Oct 8, 2026, 9:05 AM, last Oct 9, 2026, 12:40 PM).",
  "Skipped 1 earlier run that was missed; the latest one runs instead.",
  "At 12:00 AM and 11:59PM, not 13:00 PM or 9:05 AMS or 19:05 AM.",
];
const REASON_INPUTS = REASON_TEXTS.flatMap((text) => (["en-US", "en-GB"] as const).flatMap((locale) =>
  (["12h", "24h"] as const).map((clock) => ({ text, clock, locale }))));

const RUN = { id: "r1", automationId: "a1", trigger: "scheduled", scheduledFor: 1, createdAt: 1 } as const;
const RUN_PLACES = [
  { ...RUN, status: "succeeded", path: "runSession", session: { sessionId: "s1", title: "Nightly triage", state: "live" } },
  { ...RUN, status: "running", path: "runSession", session: { sessionId: "s1", title: "Nightly triage", state: "live" } },
  { ...RUN, status: "succeeded", path: "runSession", session: { sessionId: "s1", title: "Nightly triage", state: "deleted" } },
  { ...RUN, status: "succeeded", path: "newSession", session: { sessionId: "s2", title: "", state: "archived", archivedBy: { kind: "daemon" } } },
  { ...RUN, status: "succeeded", path: "direct", messageId: "m1", session: { sessionId: "s3", title: "Release prep", state: "live" } },
  { ...RUN, status: "skipped", missed: { count: 2, capped: false, first: 1, last: 2 } },
  { ...RUN, status: "failed", error: "The harness exited before the turn ended." },
  { ...RUN, status: "cancelled", error: "   " },
  { ...RUN, status: "succeeded", path: "unknown", session: { sessionId: "s1", title: "Ignored", state: "live" } },
] as const;

export const AUTOMATION_STATUS_VECTORS: Record<string, () => string> = {
  "automations/run-place": () => vectorFile(RUN_PLACES.map((run) => ({ input: { run }, output: automationRunPlace(run) }))),
  "time/clock-times-in": () => inZone(REASON_INPUTS, (input) => clockTimesIn(input.text, input.clock, input.locale)),
  "automations/mention-parts": () => vectorFile(MENTION_TEXTS.map((text) => ({ input: { text }, output: automationMentionParts(text) }))),
  "time/next-run": () => inZone(NEXT_RUN_INPUTS, (input) => formatNextRun(input.at, input.now, input.clock, input.locale)),
  "automations/status-look": () => inZone(
    STATUS_FACTS.map((facts) => ({ facts, now: NOW, clock: "12h" as const, locale: "en-US" })),
    (input) => automationStatusLook(input.facts, input.now, input.clock, input.locale),
  ),
};
