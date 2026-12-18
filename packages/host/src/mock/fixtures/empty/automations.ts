import type { Automation, AutomationRun, SessionReminder } from "@minicode/protocol";
import { wire } from "../../wire";
export const params = wire("NoParams", {});
export const rows: Automation[] = [];
export const runs: AutomationRun[] = [];
export const reminders: SessionReminder[] = [];
