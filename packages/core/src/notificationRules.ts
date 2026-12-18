import type { Notification } from "@minicode/protocol";
import { alertClass, type AlertToggles } from "./alertToggles";

export type NotificationPermission = "prompt" | "granted" | "denied" | "unsupported";
export type NotificationCategory = Exclude<NonNullable<Notification["category"]>, "unknown">;
export type NotificationIntent = Omit<Notification, "sessionId" | "projectId" | "category" | "body" | "acknowledgedAt" | "openedAt" | "openConsumedAt"> & {
  sessionId: string | null; projectId: string | null; category: NotificationCategory | null; body: string | null;
  acknowledgedAt: number | null; openedAt: number | null; openConsumedAt: number | null;
};
export function viewNotificationIntent(row: Notification): NotificationIntent {
  return { ...row, sessionId: row.sessionId ?? null, projectId: row.projectId ?? null, category: row.category === "unknown" ? null : row.category ?? null,
    body: row.body ?? null, acknowledgedAt: row.acknowledgedAt ?? null, openedAt: row.openedAt ?? null, openConsumedAt: row.openConsumedAt ?? null };
}

/**
 * A banner only earns its place while the user is looking elsewhere: another
 * app, or another session. The transcript already shows the change on the
 * session that is on screen. A banner its toggle turned off doesn't show at all.
 */
export function shouldNotify({
  enabled,
  permission,
  windowFocused,
  sessionVisible,
  alerts,
  intent,
}: {
  enabled: boolean;
  permission: NotificationPermission;
  windowFocused: boolean;
  sessionVisible: boolean;
  alerts: AlertToggles;
  intent: Pick<NotificationIntent, "kind" | "category">;
}): boolean {
  if (!enabled || (windowFocused && sessionVisible)) return false;
  const toggle = alertClass(intent);
  if (toggle && !alerts[toggle]) return false;
  return permission === "granted" || permission === "prompt";
}

type Category = NonNullable<NotificationIntent["category"]>;
type Cue = "turnFinished" | "inboxUnseen";
/** A project's preferences have no word for automations: its finished preference covers them. */
type PreferenceCategory = Exclude<Category, "automationFinished">;
type Subject = { projectId: string; category: PreferenceCategory; occurredAt: number };
export type NotificationPresenter = {
  allows(subject: Subject): boolean;
  /** shouldNotify's answer for this intent in this window. */
  bannerAllowed(intent: NotificationIntent): boolean;
  banner(intent: NotificationIntent, identifier: string): Promise<void>;
  playCue(cue: Cue, subject: Subject): boolean;
};

const fallbackCategory = (kind: NotificationIntent["kind"]): PreferenceCategory =>
  kind === "reminder" ? "reminders" : kind === "finished" ? "agentFinished" : "agentInput";
const preferenceCategory = (category: Category): PreferenceCategory => category === "automationFinished" ? "agentFinished" : category;

/**
 * The policy for every claimed intent: a banner when the user looks elsewhere, otherwise the in-app cue.
 * A batch plays each cue at most once.
 */
export async function presentNotifications(
  batch: Array<{ intent: NotificationIntent; identifier: string }>, presenter: NotificationPresenter,
): Promise<void> {
  const played = new Set<Cue>();
  for (const { intent, identifier } of batch) {
    const subject = intent.projectId
      ? { projectId: intent.projectId, category: preferenceCategory(intent.category ?? fallbackCategory(intent.kind)), occurredAt: intent.createdAt }
      : undefined;
    if (subject && !presenter.allows(subject)) continue;
    let shown = false;
    if (presenter.bannerAllowed(intent)) {
      try { await presenter.banner(intent, identifier); shown = true; }
      catch { /* A refused banner falls back to the cue. */ }
    }
    const cue: Cue | undefined = intent.kind === "finished" ? "turnFinished" : intent.kind === "inbox" ? "inboxUnseen" : undefined;
    if (!shown && cue && subject && !played.has(cue) && presenter.playCue(cue, subject)) played.add(cue);
  }
}
