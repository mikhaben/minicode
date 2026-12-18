import type { MockContext, MockDomain } from "../state";

export interface MockLifecycle {
  status(): Promise<{ state: "running" | "stopped" | "starting" }>;
  start(): Promise<void>;
  stop(): Promise<void>;
  restart(): Promise<void>;
}
declare module "../state" { interface MockSlices { lifecycle: { state: "running" | "stopped" | "starting"; pending?: Promise<void> } } }
export function mockLifecycle(ctx: MockContext): MockLifecycle {
  const value = ctx.slice("lifecycle");
  function transition(next: "running" | "stopped") {
    if (value.pending) return value.pending;
    if (value.state === next) return Promise.resolve();
    value.state = "starting";
    value.pending = new Promise<void>(resolve => ctx.scheduler.setTimeout(() => {
      value.state = next; value.pending = undefined; resolve();
    }, 0));
    return value.pending;
  }
  return { status: async () => ({ state: value.state }), start: () => transition("running"), stop: () => transition("stopped"), restart: () => { value.state = "stopped"; return transition("running"); } };
}
export const lifecycleDomain = {
  createSlice: () => ({ lifecycle: { state: "running" } }),
  methods: {}, topics: {},
} satisfies MockDomain;
