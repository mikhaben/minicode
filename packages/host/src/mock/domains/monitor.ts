import type { MachineStats } from "@minicode/protocol";
import * as demo from "../fixtures/demo/monitor";
import * as empty from "../fixtures/empty/monitor";
import * as stress from "../fixtures/stress/monitor";
import type { MockDomain } from "../state";
import { localWorld } from "../worldDescriptor";

declare module "../state" {
  interface MockSlices { monitor: { stats: MachineStats } }
}
const fixtures = { demo, empty, stress, agents: demo };
// Deterministic demo load changes, not measurements of the client's machine.
const loadOffsets = [0, 7, -4, 12, -8];
export const monitorDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ monitor: {
    stats: structuredClone(fixtures[scenario][world.environmentId === localWorld(scenario).environmentId ? "local" : "remote"]),
  } }),
  methods: {},
  topics: {
    "monitor.stats": (ctx, _params, sink) => {
      sink.snapshot(null, "0");
      let index = 0;
      const tick = () => {
        const stats = structuredClone(ctx.slice("monitor").stats);
        const offset = loadOffsets[index % loadOffsets.length];
        stats.cpu.usagePercent = Math.min(100, Math.max(0, stats.cpu.usagePercent + offset));
        for (const gpu of stats.gpus) if (gpu.usagePercent != null) gpu.usagePercent = Math.min(100, Math.max(0, gpu.usagePercent + offset));
        sink.event(stats, String(++index));
        cancel = ctx.scheduler.setTimeout(tick, 2000); // D05/D12 sampling cadence.
      };
      let cancel = ctx.scheduler.setTimeout(tick, 200); // D12 warm-up.
      return { close() { cancel(); } };
    },
  },
} satisfies MockDomain;
