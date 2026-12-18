import { wire } from "../../wire";
import { WORLD } from "../../world";

export const rows = [wire("Automation", {
  app: "minicode", id: "daily-review", name: "Review recent changes", prompt: "Review the recent changes and suggest a focused follow-up.",
  harness: "claude", model: "claude:opus-5-5", cwd: WORLD.demo[0]!.cwd, workspaceMode: "current",
  scheduleKind: "weekdays", time: "09:00", minute: 0, dayOfWeek: 1, triggerKind: "time", enabled: true,
  triggers: [{ id: "review-weekdays", kind: "time", event: "", scheduleKind: "weekdays", time: "09:00", minute: 0, dayOfWeek: 1 }],
  missedRunGraceMinutes: 720, createdAt: 1791374400000, updatedAt: 1791374400000,
  lastRunAt: 1791374400000, lastRunStatus: "succeeded", reuseSession: false,
})];
export const runs = [wire("AutomationRun", { id: "review-complete", automationId: "daily-review", trigger: "scheduled", status: "succeeded", scheduledFor: 1791374400000, createdAt: 1791374400000, startedAt: 1791374400000, completedAt: 1791374490000 })];
export const reminders = [wire("SessionReminder", { sessionId: "session-rich", title: "Sidebar polish", harness: "claude", cwd: WORLD.demo[0]!.cwd, dueAt: 4102444800000 })];
