import type { Scheduler } from "./source";
export function manualScheduler(): Scheduler & {
  advance(ms: number): void;
  pending(): number;
} {
  let now = 0,
    serial = 0;
  const jobs = new Map<number, { at: number; run: () => void }>();
  return {
    after(ms, run) {
      const id = serial++;
      jobs.set(id, { at: now + ms, run });
      return () => {
        jobs.delete(id);
      };
    },
    advance(ms) {
      const end = now + ms;
      for (;;) {
        const next = [...jobs]
          .filter(([, j]) => j.at <= end)
          .sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0];
        if (!next) break;
        now = next[1].at;
        jobs.delete(next[0]);
        next[1].run();
      }
      now = end;
    },
    pending: () => jobs.size,
  };
}
