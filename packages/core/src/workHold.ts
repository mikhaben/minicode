import type { HostSessionSummary } from "@minicode/protocol";
import type { SessionRowStatus } from "./sessionList";

export const WORK_SETTLE_MS = 3000;

export type RowWork = { status: SessionRowStatus; agents: number };
export type WorkEntry = { key: string; work: RowWork; over: boolean };
export type WorkHolds = ReadonlyMap<string, { shown: RowWork; until?: number }>;

export function isWorkOver(session: Pick<HostSessionSummary, "archived" | "scheduledResumeAt" | "latestTurn">): boolean {
  return !!session.archived || session.scheduledResumeAt != null
    || session.latestTurn?.state === "stopped" || session.latestTurn?.quota != null;
}

export function holdWork(entries: readonly WorkEntry[], previous: WorkHolds, now: number): { shown: RowWork[]; holds: WorkHolds } {
  const holds = new Map<string, { shown: RowWork; until?: number }>();
  const shown = entries.map(({ key, work, over }) => {
    switch (work.status) {
      case "working": case "background":
        holds.set(key, { shown: work });
        return work;
      case "needs": case "sending":
        return work;
      case "idle": case "unseen": case "failed": {
        const held = over ? undefined : previous.get(key);
        const until = held && (held.until ?? now + WORK_SETTLE_MS);
        if (!held || until === undefined || now >= until) return work;
        holds.set(key, { shown: held.shown, until });
        return held.shown;
      }
    }
  });
  return { shown, holds };
}

export function workHoldDeadline(holds: WorkHolds): number | undefined {
  let due: number | undefined;
  for (const { until } of holds.values()) if (until !== undefined && (due === undefined || until < due)) due = until;
  return due;
}
