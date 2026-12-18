import type { Scheduler } from "./source";
declare function setTimeout(run: () => void, ms: number): number;
declare function clearTimeout(id: number): void;
export const timerScheduler: Scheduler = {
  after(ms, run) {
    const id = globalThis.setTimeout(run, ms);
    return () => globalThis.clearTimeout(id);
  },
};
