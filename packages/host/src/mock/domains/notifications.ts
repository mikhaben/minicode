import { isKnownBlock, type Notification, type NotificationCategory } from "@minicode/protocol";
import { serverError } from "../../errors";
import * as demo from "../fixtures/demo/notifications";
import * as empty from "../fixtures/empty/notifications";
import * as stress from "../fixtures/stress/notifications";
import { localWorld } from "../worldDescriptor";
import type { MockContext, MockDomain } from "../state";
import { onTurnEvent } from "../turns";

declare module "../state" {
  interface MockSlices { notifications: { rows: Map<string, Notification>; revision: number } }
}
const fixtures = { demo, empty, stress, agents: demo };
function pending(ctx: MockContext): Notification[] {
  return [...ctx.slice("notifications").rows.values()]
    .filter(row => row.acknowledgedAt == null || (row.openedAt != null && row.openConsumedAt == null))
    .sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id));
}
function publish(ctx: MockContext): void {
  ctx.publish("notifications", () => true, { kind: "event", data: pending(ctx), cursor: String(++ctx.slice("notifications").revision) });
}
export function notify(ctx: MockContext, row: Notification): void {
  const preference = row.projectId ? ctx.slice("settings").settings["notifications.projects"]?.[row.projectId] : undefined;
  const category = row.category;
  const occurred = row.createdAt;
  if (preference && (preference.muted === "forever" || preference.muted === "unknown" ||
    (preference.muted && typeof preference.muted === "object" && occurred < preference.muted.until) ||
    (category && preference.disabled.includes(category)) || occurred <= (preference.resumedAt ?? 0) ||
    (category && occurred <= (preference.enabledAfter?.[category] ?? 0)))) return;
  const rows = ctx.slice("notifications").rows;
  for (const [id, stored] of rows) {
    if (stored.acknowledgedAt != null && stored.createdAt < ctx.scheduler.now() - 30 * 24 * 60 * 60000) rows.delete(id);
  }
  if (rows.has(row.id)) return;
  rows.set(row.id, structuredClone(row));
  const unclaimed = [...rows.values()].filter(stored => stored.kind === row.kind && stored.acknowledgedAt == null)
    .sort((a, b) => b.createdAt - a.createdAt || b.id.localeCompare(a.id));
  for (const stored of unclaimed.slice(100)) stored.acknowledgedAt = ctx.scheduler.now();
  publish(ctx);
}
export const notificationsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ notifications: { rows: new Map(structuredClone(fixtures[scenario].rows).map(row => [row.id, { ...row, projectId: `local:${world.projects[0]!.cwd}` }])), revision: 0 } }),
  initialize(ctx) {
    onTurnEvent(ctx, event => {
      const host = ctx.slice("sessions").get(event.sessionId);
      if (!host || host.session.inboxAsk) return;
      const session = host.session;
      let kind: Notification["kind"], category: NotificationCategory, id: string, body: string;
      if (event.kind === "waiting_approval" || event.kind === "waiting_answer") {
        kind = event.kind === "waiting_answer" ? "question" : "approval";
        category = "agentInput";
        const approval = (session.blocks ?? []).filter(isKnownBlock).find(block => block.role === "tool" && block.approval && !block.approval.decided);
        const request = kind === "question" ? session.pendingQuestion?.requestId : approval?.role === "tool" ? approval.approval?.requestId : undefined;
        if (!request) return;
        id = `input:${session.id}:${event.runId}:${kind}:${request}`;
        body = kind === "question" ? session.pendingQuestion?.title ?? "Question" : approval?.role === "tool" ? approval.title : "Approval required";
      } else if (event.kind === "settled" || event.kind === "failed") {
        kind = "finished"; category = "agentFinished";
        id = `finished:${session.id}:${event.runId}`;
        body = event.kind === "failed" ? "The turn failed." : "The turn finished.";
      } else return;
      notify(ctx, { id, kind, category, sessionId: session.id, projectId: `local:${ctx.slice("projects").find(project => project.id === host.projectId)?.cwd ?? session.cwd}`,
        title: session.title || session.harness, body, createdAt: ctx.scheduler.now() });
    });
  },
  methods: {
    "notifications.claim": (ctx, { ids }) => {
      const rows = ctx.slice("notifications").rows, claimed: Notification[] = [];
      for (const id of ids) {
        const row = rows.get(id);
        if (row && row.acknowledgedAt == null && row.openedAt == null) {
          row.acknowledgedAt = ctx.scheduler.now(); claimed.push(structuredClone(row));
        }
      }
      if (claimed.length) publish(ctx);
      return claimed;
    },
    "notifications.open": (ctx, { id }) => {
      const row = ctx.slice("notifications").rows.get(id);
      if (!row) throw serverError("not_found", `Notification ${id} not found`);
      row.openedAt ??= ctx.scheduler.now(); row.acknowledgedAt ??= ctx.scheduler.now();
      publish(ctx); return {};
    },
    "notifications.consumeOpen": (ctx, { ids }) => {
      const rows = ctx.slice("notifications").rows, consumed: Notification[] = [];
      for (const id of ids) {
        const row = rows.get(id);
        if (row && row.openedAt != null && row.openConsumedAt == null) {
          row.openConsumedAt = ctx.scheduler.now(); consumed.push(structuredClone(row));
          const reminder = row.sessionId ? ctx.slice("automations").reminders.get(row.sessionId) : undefined;
          if (row.kind === "reminder" && reminder && row.id === `reminder:${row.sessionId}:${reminder.dueAt}`) ctx.slice("automations").reminders.delete(row.sessionId!);
        }
      }
      if (consumed.length) publish(ctx);
      return consumed;
    },
  },
  topics: { notifications: (ctx, _params, sink) => { sink.snapshot(pending(ctx), String(ctx.slice("notifications").revision)); return { close() {} }; } },
} satisfies MockDomain;
