export interface Scheduler {
  now(): number;
  setTimeout(fn: () => void, ms: number): () => void;
}
export function createRealScheduler(): Scheduler {
  return {
    now: () => Date.now(),
    setTimeout(fn, ms) { const timer = globalThis.setTimeout(fn, ms); return () => globalThis.clearTimeout(timer); },
  };
}
export function createManualScheduler(): Scheduler & { advance(ms: number): void } {
  let now = 0;
  let sequence = 0;
  const queue: { at: number; sequence: number; fn: () => void; cancelled: boolean }[] = [];
  return {
    now: () => now,
    setTimeout(fn, ms) {
      const entry = { at: now + Math.max(0, ms), sequence: sequence++, fn, cancelled: false };
      queue.push(entry);
      return () => { entry.cancelled = true; };
    },
    advance(ms) {
      if (ms < 0) throw new Error("scheduler cannot advance backwards");
      const target = now + ms;
      for (;;) {
        queue.sort((a, b) => a.at - b.at || a.sequence - b.sequence);
        const entry = queue[0];
        if (!entry || entry.at > target) break;
        queue.shift();
        now = entry.at;
        if (!entry.cancelled) entry.fn();
      }
      now = target;
    },
  };
}
