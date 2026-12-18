import { expect, it } from "vitest";
import type { Notification } from "@minicode/protocol";
import { dueReminderFixture } from "./capture";

it("fires the seeded reminder at its due time without advancing wall time or running future timers", async () => {
  const { host, scheduler } = dueReminderFixture();
  try {
    const reminders = await host.call("reminders.list", {});
    expect(reminders).toHaveLength(1);
    expect(reminders[0].firedAt).toBe(reminders[0].dueAt);
    expect(scheduler.now()).toBe(reminders[0].dueAt);
    const notices = await new Promise<Notification[]>(resolve => {
      const subscription = host.subscribe("notifications", {}, { snapshot: rows => { subscription.close(); resolve(rows); }, event() {} });
    });
    expect(notices.find(row => row.kind === "reminder")).toMatchObject({ sessionId: reminders[0].sessionId, createdAt: reminders[0].dueAt });
    await Promise.resolve();
    expect(scheduler.now()).toBe(reminders[0].dueAt);
  } finally { scheduler.stop(); }
});
