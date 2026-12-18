import type { EndReason, MachineStats, WireError } from "@minicode/protocol";

export type MeterTone = "normal" | "warm" | "hot";
export function meterTone(percent: number): MeterTone {
  return percent >= 90 ? "hot" : percent >= 80 ? "warm" : "normal";
}
export function usedPercent(used: number, total: number): number {
  return total <= 0 ? 0 : Math.min(100, Math.max(0, used / total * 100));
}
/** Memory and video memory in Apple's binary convention, as Activity Monitor and Stats show it: 24 GiB reads "24 GB". */
export function formatBytes(bytes: number): string {
  return inUnits(bytes, 1024);
}
/** Disk space in decimal units, as Finder and Stats show it: 994,610,155,520 bytes read "994.6 GB". */
export function formatDiskBytes(bytes: number): string {
  return inUnits(bytes, 1000);
}
function inUnits(bytes: number, step: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = Math.max(0, bytes), unit = 0;
  while (value >= step && unit < units.length - 1) { value /= step; unit++; }
  return `${Number(value.toFixed(1))} ${units[unit]}`;
}

/** Two minutes of samples at the monitor's two-second cadence (D11). */
export const MONITOR_HISTORY = 60;
export function appendSample(history: readonly number[], value: number): number[] {
  return [...history.slice(-(MONITOR_HISTORY - 1)), value];
}

export type MonitorState =
  | { kind: "reading" }
  | { kind: "live"; stats: MachineStats; cpu: number[]; gpus: number[][] }
  | { kind: "offline" }
  /** `reason` is the end reason of a topic that ended without an error of its own, for a client's plain words. */
  | { kind: "error"; message: string; reason?: EndReason };

export function reduceMonitor(state: MonitorState, input: { stats: MachineStats | null } | { end: EndReason } | { error: WireError } | { routeOpen: boolean }): MonitorState {
  if ("routeOpen" in input) return input.routeOpen ? state : { kind: "offline" };
  if ("error" in input) return { kind: "error", message: input.error.message };
  if ("end" in input) {
    if (input.end === "unsubscribed") return state;
    if (input.end === "environment_offline") return { kind: "offline" };
    return state.kind === "error" ? state : { kind: "error", message: `Monitor unavailable: ${input.end}`, reason: input.end };
  }
  if (input.stats === null) return { kind: "reading" };
  const previous = state.kind === "live" ? state : undefined;
  return {
    kind: "live", stats: input.stats,
    cpu: appendSample(previous?.cpu ?? [], input.stats.cpu.usagePercent),
    gpus: input.stats.gpus.map((gpu, index) => gpu.usagePercent == null
      ? [...(previous?.gpus[index] ?? [])]
      : appendSample(previous?.gpus[index] ?? [], gpu.usagePercent)),
  };
}
