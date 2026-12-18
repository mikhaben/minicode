import type { Automation as WireAutomation, AutomationPauseCause, AutomationRun as WireRun, AutomationStatus } from "@minicode/protocol";

import { archivedLabel } from "./agentRows";

import { formatNextRun, type ClockFormat } from "./time";

export type AutomationTone = "neutral" | "error" | "warning" | "live" | "success";
export type AutomationStatusRow = "A1" | "A2" | "A3" | "A4" | "A5" | "A6" | "A7" | "A8" | "A9";

export type AutomationStatusFacts = {
  status: AutomationStatus;
  pauseCause?: AutomationPauseCause;
  targetTitle?: string;
  undelivered: boolean;
  nextRunAt?: number;
  event?: string;
};

export type AutomationStatusLook = {
  row: AutomationStatusRow;
  pause: AutomationTone | null;
  line: string;
  tone: AutomationTone;
  broken: boolean;
};

const EVENT_WORDS: Record<string, string> = {
  review_requested: "On review request",
  pull_request_opened: "On new pull request",
  draft_opened: "On new draft",
  issue_opened: "On new issue",
  assigned_to_me: "On assignment",
  merge_request_opened: "On new merge request",
};
const UNNAMED_SESSION = "Its session";

type StatusRow = Pick<WireAutomation, "status" | "pauseCause" | "targetSession" | "failure"> & {
  nextRunAt?: number | null;
  triggers: readonly { kind: string; event?: string | null }[];
};

export function automationStatusFacts(row: StatusRow): AutomationStatusFacts {
  const event = row.triggers.find((trigger) => trigger.kind === "github" || trigger.kind === "gitlab")?.event;
  return {
    status: row.status ?? "ok",
    ...(row.pauseCause ? { pauseCause: row.pauseCause } : {}),
    ...(row.targetSession?.title ? { targetTitle: row.targetSession.title } : {}),
    undelivered: row.failure?.undelivered === true,
    ...(row.nextRunAt != null ? { nextRunAt: row.nextRunAt } : {}),
    ...(event != null ? { event } : {}),
  };
}

const eventWords = (event: string) => EVENT_WORDS[event] ?? `On ${event.replace(/_/g, " ")}`;

export function automationStatusLook(facts: AutomationStatusFacts, now: number, clock: ClockFormat, locale?: string): AutomationStatusLook {
  const title = facts.targetTitle ?? UNNAMED_SESSION;
  const look = (row: AutomationStatusRow, pause: AutomationTone | null, line: string, tone: AutomationTone): AutomationStatusLook =>
    ({ row, pause, line, tone, broken: row === "A1" || row === "A2" });
  switch (facts.status) {
    case "brokenDeleted": return look("A1", "warning", `${title} was deleted`, "warning");
    case "brokenArchived": return look("A2", "warning", `${title} is archived`, "warning");
    case "paused":
      if (facts.pauseCause === "repeatedFailures") return look("A3", "error", "Paused after 3 failed runs", "error");
      if (facts.pauseCause === "targetLost") return look("A4", "neutral", "Paused when its session was archived", "neutral");
      return look("A5", "neutral", "Paused", "neutral");
    case "running": return look("A6", null, "Running now", "live");
    case "failed": return look("A7", null, facts.undelivered ? "Result not delivered" : "Last run failed", "error");
    default:
      if (facts.nextRunAt != null) return look("A8", null, formatNextRun(facts.nextRunAt, now, clock, locale), "neutral");
      return look("A9", null, facts.event != null ? eventWords(facts.event) : "", "neutral");
  }
}

export type AutomationRunPlace = {
  title: string;
  reason: boolean;
  hint: string | null;
  opens: { sessionId: string; messageId: string | null } | null;
};

const RUN_RESULT_LABELS: Record<string, string> = {
  pending: "Running", running: "Running", waiting: "Waiting", succeeded: "Succeeded", failed: "Failed",
  interrupted: "Interrupted", cancelled: "Stopped", skipped: "Skipped",
};

type RunFacts = Pick<WireRun, "status" | "missed" | "error" | "path" | "session" | "messageId">;

export function automationRunPlace(run: RunFacts): AutomationRunPlace {
  const session = run.path && run.path !== "unknown" ? run.session : undefined;
  if (!session) {
    const label = run.status === "skipped" && run.missed ? "Missed" : RUN_RESULT_LABELS[run.status] ?? "Unknown";
    return { title: run.error?.trim() ? run.error : label, reason: true, hint: null, opens: null };
  }
  const running = run.status === "pending" || run.status === "running";
  const hint = session.state === "deleted" ? "Session deleted"
    : session.state === "archived" ? archivedLabel(session.archivedBy)
    : running ? "Running" : null;
  return {
    title: session.title?.trim() ? session.title : UNNAMED_SESSION,
    reason: false,
    hint,
    opens: session.state === "deleted" ? null
      : { sessionId: session.sessionId, messageId: run.path === "direct" ? run.messageId ?? null : null },
  };
}

const andList = (names: readonly string[]) =>
  names.length <= 1 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;

export function automationsPauseLine(names: readonly string[], archive: boolean): string {
  if (!names.length) return "";
  const one = names.length === 1;
  return `${andList(names)} ${one ? "delivers" : "deliver"} runs into this session. ${archive ? "Archiving" : "Deleting"} pauses ${one ? "it" : "them"} until ${one ? "it has" : "they have"} a new place for runs.`;
}
