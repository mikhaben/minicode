import type { HostSessionSummary } from "@minicode/protocol";
import type { SessionRowStatus } from "./sessionList";

export const WORK_SETTLE_MS = 3000;

export type WorkEntry = { key: string; status: SessionRowStatus; over: boolean };
export type WorkHolds = ReadonlyMap<string, "working" | { until: number }>;

export function isWorkOver(session: Pick<HostSessionSummary, "archived" | "scheduledResumeAt" | "latestTurn">): boolean {
  return !!session.archived || session.scheduledResumeAt != null
    || session.latestTurn?.state === "stopped" || session.latestTurn?.quota != null;
}

export function holdWork(entries: readonly WorkEntry[], previous: WorkHolds, now: number): WorkHolds {
  const holds = new Map<string, "working" | { until: number }>();
  for (const { key, status, over } of entries) {
    switch (status) {
      case "working": case "background":
        holds.set(key, "working");
        break;
      case "needs": case "sending":
        break;
      case "idle": case "unseen": case "failed": {
        const held = over ? undefined : previous.get(key);
        const hold = held === "working" ? { until: now + WORK_SETTLE_MS } : held;
        if (hold && now < hold.until) holds.set(key, hold);
      }
    }
  }
  return holds;
}

export function keepsWorkingPlace(holds: WorkHolds, key: string): boolean {
  const hold = holds.get(key);
  return hold !== undefined && hold !== "working";
}

export function workHoldDeadline(holds: WorkHolds): number | undefined {
  let due: number | undefined;
  for (const hold of holds.values()) if (hold !== "working" && (due === undefined || hold.until < due)) due = hold.until;
  return due;
}
