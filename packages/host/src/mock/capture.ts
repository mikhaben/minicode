import { reminders } from "./fixtures/demo/automations";
import { createMockHost } from "./host";
import { createManualScheduler, type Scheduler } from "./scheduler";

export function dueReminderFixture(workspace?: string) {
  const clock = createManualScheduler();
  clock.advance(reminders[0]!.dueAt);
  let stopped = false;
  const pending = new Set<() => void>();
  const scheduler: Scheduler & { stop(): void } = {
    now: clock.now,
    setTimeout(fn, ms) {
      if (stopped) return () => {};
      const cancel = clock.setTimeout(() => { pending.delete(cancel); fn(); }, ms);
      pending.add(cancel);
      if (ms === 0) void Promise.resolve().then(() => { if (!stopped) clock.advance(0); });
      return () => { pending.delete(cancel); cancel(); };
    },
    stop() { stopped = true; for (const cancel of pending) cancel(); pending.clear(); },
  };
  const host = createMockHost({ scenario: "demo", workspace, scheduler, app: "minicode" });
  clock.advance(0);
  return { host, scheduler };
}
