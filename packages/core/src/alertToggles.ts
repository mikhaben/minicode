import type { NotificationIntent } from "./notificationRules";

/** What alerts this app, on this device: approvals and questions, finished turns, automation runs. Each app owns its values. */
export type AlertToggles = { attention: boolean; finished: boolean; automations: boolean };
export type AlertKey = keyof AlertToggles;

export const ALL_ALERTS: AlertToggles = { attention: true, finished: true, automations: true };
export const ALERT_KEYS: readonly AlertKey[] = ["attention", "finished", "automations"];

/** A value the app saved, or a device with nothing saved: what isn't explicitly off is on. */
export function parseAlertToggles(raw: unknown): AlertToggles {
  const value = raw && typeof raw === "object" ? raw as Partial<Record<AlertKey, unknown>> : {};
  return { attention: value.attention !== false, finished: value.finished !== false, automations: value.automations !== false };
}

/** The toggles' words; MiniBot says Routines for automations. */
export const ALERT_TITLES: Readonly<Record<AlertKey, string>> = { attention: "Needs attention", finished: "Session finished", automations: "Automations" };

export const anyAlert = (alerts: AlertToggles) => ALERT_KEYS.some(key => alerts[key]);

/** The toggle a banner answers to; reminders, inbox and account banners answer to none. */
export function alertClass({ kind, category }: Pick<NotificationIntent, "kind" | "category">): AlertKey | undefined {
  if (kind === "approval" || kind === "question") return "attention";
  if (kind !== "finished") return undefined;
  return category === "automationFinished" ? "automations" : "finished";
}
