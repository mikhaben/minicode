import { rows as demo } from "../demo/automations";
import { wire } from "../../wire";
import { WORLD } from "../../world";
export const rows = demo.map(row => wire("Automation", { ...row, cwd: WORLD.stress[0]!.cwd, name: "Review the longest project name and its worktree changes", lastRunStatus: "failed", lastRunError: "The provider could not complete this run." }));
export const runs = [wire("AutomationRun", { id: "review-failed", automationId: "daily-review", trigger: "manual", status: "failed", scheduledFor: 1791374400000, createdAt: 1791374400000, completedAt: 1791374490000, error: "The provider could not complete this run." })];
export const reminders = [];
