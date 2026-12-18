import { createManualScheduler, createRealScheduler, type Scheduler } from "@minicode/host/mock";

export type StoppableScheduler = Scheduler & { stop(): void; advance?(milliseconds: number): void };

export function createScheduler(playback: number, clock?: "manual"): StoppableScheduler {
  const real = createRealScheduler();
  const manual = clock === "manual" ? createManualScheduler() : undefined;
  const origin = real.now();
  const pending = new Set<() => void>();
  let stopped = false;
  return {
    now: manual ? () => origin + manual.now() : real.now,
    advance: manual ? milliseconds => {
      if (!Number.isSafeInteger(origin + manual.now() + milliseconds))
        throw new RangeError(`mock clock time must be at most ${Number.MAX_SAFE_INTEGER}; current=${origin + manual.now()}, advance=${milliseconds}; request a smaller advance`);
      manual.advance(milliseconds);
    } : undefined,
    setTimeout(fn, ms) {
      if (stopped) return () => {};
      const scheduler = manual && ms > 0 ? manual : real;
      const cancel = scheduler.setTimeout(() => { pending.delete(cancel); fn(); }, ms * playback);
      pending.add(cancel);
      return () => { pending.delete(cancel); cancel(); };
    },
    stop() { stopped = true; for (const cancel of pending) cancel(); pending.clear(); },
  };
}
