import type { HostSessionSummary, SettingChange2, WatchedTombstone } from "@minicode/protocol";
import { backgroundWaitStatus, backgroundWorkOf } from "./workStatus";
import { isSessionWorking } from "./sessionList";
import { HARNESS_TITLE, type HarnessId } from "./labels";
import { isEffortSettingId } from "./modelSettings";

export const AGENT_DONE = "Done";

export type AgentRowOutcome = "done" | "failed" | "stopped" | "answered" | "archived" | "deleted" | "changed";

/**
 * A row's words after its name: how it waits, how it ended, that it works, what its background
 * work is while its turn is over (`label` from the row's counts alone; `working` while its own
 * subagents run, else it is background, backend D278), or, in an agents list, that an agent below
 * it waits on the user, works or is background while its own turn is settled (`sub`).
 */
export type AgentRowStatus =
  | { kind: "running"; tag?: string }
  | { kind: "sending"; label: string }
  | { kind: "background"; label: string; working: boolean; tag?: string }
  | { kind: "waiting"; label: string }
  | { kind: "ended"; outcome: AgentRowOutcome; label: string; failed: boolean }
  | { kind: "sub"; label: string; waiting: boolean }
  | { kind: "none" };

export type AgentStatusFields = Partial<Pick<HostSessionSummary, "status" | "needsInput" | "attention" | "latestTurn" | "sending" | "backgroundTasks" | "backgroundAgents" | "archived" | "archivedAt" | "archivedBy" | "lastUserChange">> & {
  tombstone?: WatchedTombstone | null;
};

/** Words for the semantic setting groups, not the number of low-level configure fields. */
export function agentSettingChangeLabel(changes: readonly SettingChange2[]): string | undefined {
  const switched = changes.find(change => change.kind === "harness");
  if (switched) {
    const harness = switched.to;
    return harness && Object.prototype.hasOwnProperty.call(HARNESS_TITLE, harness) ? `Switched to ${HARNESS_TITLE[harness as HarnessId]} by you` : "Harness changed by you";
  }
  const kinds = new Set(changes.map(change => change.kind === "modelSetting" && isEffortSettingId(change.key ?? "") ? "effort" : change.kind));
  if (!kinds.size) return undefined;
  if (kinds.size > 1) return "Settings changed by you";
  switch ([...kinds][0]) {
    case "model": return "Model changed by you";
    case "effort": return "Effort changed by you";
    case "runtimeMode": return "Access changed by you";
    default: return "Settings changed by you";
  }
}

function intervention(row: AgentStatusFields): { label: string; at?: number } | undefined {
  const turn = row.latestTurn;
  const messageAt = turn?.lastUserInputAt;
  const change = row.lastUserChange;
  const label = change && agentSettingChangeLabel(change.changes);
  if (label && (messageAt == null || change!.at >= messageAt)) return { label, at: change!.at };
  return messageAt != null || turn?.provenance?.initiatedBy.kind === "user" ? { label: "Messaged by you", at: messageAt ?? undefined } : undefined;
}

/** Absent means the user: the daemon records only an archive someone else made. */
export function archivedLabel(by: AgentStatusFields["archivedBy"]): string {
  switch (by?.kind ?? "user") {
    case "user": return "Archived by you";
    case "daemon": return "Archived automatically";
    case "agent": return "Archived by an agent";
    default: return "Archived";
  }
}

/**
 * A request or failure takes precedence over lifecycle and user interventions. Live work can
 * carry the latest intervention as a tag; ended work uses its initiator and stop actor instead.
 */
export function agentRowStatus(row: AgentStatusFields): AgentRowStatus {
  if (row.needsInput) return { kind: "waiting", label: row.attention?.kind === "question" ? "Asking a question…" : "Waiting for approval…" };
  if (row.latestTurn?.state === "failed") return { kind: "ended", outcome: "failed", label: "Failed", failed: true };
  if (row.tombstone) return { kind: "ended", outcome: "deleted", label: row.tombstone.deletedBy.kind === "user" ? "Deleted by you" : "Deleted", failed: false };
  if (row.archived) return { kind: "ended", outcome: "archived", label: archivedLabel(row.archivedBy), failed: false };
  const action = intervention(row);
  const tag = action ? { tag: action.label } : {};
  if (row.status === "running") return { kind: "running", ...tag };
  const background = backgroundWorkOf(row);
  const working = !!background && isSessionWorking({ ...row, status: "idle" });
  if (row.sending && !working) return { kind: "sending", label: "Sending…" };
  if (background) return { kind: "background", label: backgroundWaitStatus(background).label, working, ...tag };
  if (row.lastUserChange && (row.latestTurn?.endedAt == null || row.lastUserChange.at >= row.latestTurn.endedAt)) return { kind: "ended", outcome: "changed", label: agentSettingChangeLabel(row.lastUserChange.changes) ?? "Settings changed by you", failed: false };
  switch (row.latestTurn?.state) {
    case "settled": return row.latestTurn.provenance?.initiatedBy.kind === "user"
      ? { kind: "ended", outcome: "answered", label: "Answered you", failed: false }
      : { kind: "ended", outcome: "done", label: AGENT_DONE, failed: false };
    case "stopped":
    case "interrupted": return { kind: "ended", outcome: "stopped", label: row.latestTurn.stoppedBy?.kind === "user" ? "Stopped by you" : "Stopped", failed: false };
    default: return row.status === "interrupted" ? { kind: "ended", outcome: "stopped", label: "Stopped", failed: false } : { kind: "none" };
  }
}

/** Turn durations come from the daemon's turn boundaries, never report delivery or session age. */
export function agentRowTime(row: AgentStatusFields & { createdAt?: number }): { at?: number; workedMs?: number } {
  const status = agentRowStatus(row);
  if (status.kind === "none") return {};
  if (status.kind === "sending") return {};
  if (status.kind === "ended" && status.outcome === "deleted") return { at: row.tombstone!.deletedAt };
  if (status.kind === "ended" && status.outcome === "archived") return row.archivedAt == null ? {} : { at: row.archivedAt };
  if (status.kind === "ended" && status.outcome === "changed") return { at: row.lastUserChange!.at };
  if (status.kind === "ended") {
    const turn = row.latestTurn;
    if (turn?.endedAt == null) return {};
    return { at: turn.endedAt, ...(turn.startedAt != null && turn.endedAt >= turn.startedAt ? { workedMs: turn.endedAt - turn.startedAt } : {}) };
  }
  const action = status.kind === "running" ? intervention(row) : undefined;
  const at = action ? action.at : row.latestTurn?.startedAt ?? (!row.latestTurn ? row.createdAt : undefined);
  return at == null ? {} : { at };
}

export function agentFailureReason(fields: AgentStatusFields): string | undefined {
  return fields.latestTurn?.error ?? undefined;
}
