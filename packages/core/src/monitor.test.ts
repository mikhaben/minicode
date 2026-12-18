import { describe, expect, it } from "vitest";
import { appendSample, formatBytes, formatDiskBytes, meterTone, reduceMonitor, usedPercent, type MonitorState } from "./index";
import type { MachineStats, WireError } from "@minicode/protocol";

const stats: MachineStats = { cpu: { model: "CPU", cores: 8, usagePercent: 24 }, memory: { usedBytes: 1, totalBytes: 2 }, disk: { usedBytes: 1, totalBytes: 2 }, gpus: [{ name: "GPU", usagePercent: 18, memoryUsedBytes: null, memoryTotalBytes: null }] };
const reading: MonitorState = { kind: "reading" };
describe("monitor states", () => {
  it.each([
    ["not_found", "error"], ["environment_offline", "offline"],
    ["forbidden", "error"], ["failed", "error"], ["shutdown", "error"],
  ] as const)("maps the %s end to %s", (end, kind) => {
    expect(reduceMonitor(reading, { end }).kind).toBe(kind);
  });
  // Defect: an ended monitor keeps only its message, so a client can't put its reason in plain words.
  it("keeps the end reason of a monitor that ended without an error", () => {
    expect(reduceMonitor(reading, { end: "failed" })).toEqual({ kind: "error", message: "Monitor unavailable: failed", reason: "failed" });
  });
  it("ignores unsubscribe and requires fresh data after route loss", () => {
    const live = reduceMonitor(reading, { stats });
    expect(reduceMonitor(live, { end: "unsubscribed" })).toBe(live);
    const offline = reduceMonitor(live, { routeOpen: false });
    expect(offline).toEqual({ kind: "offline" });
    expect(reduceMonitor(offline, { routeOpen: true })).toBe(offline);
    expect(reduceMonitor(offline, { stats })).toMatchObject({ kind: "live", cpu: [24], gpus: [[18]] });
  });
  it("preserves a wire error's detail across the final end", () => {
    const error: WireError = { code: "internal", message: "GPU source failed", retryable: false, uncertain: false };
    const failed = reduceMonitor(reading, { error });
    expect(failed).toEqual({ kind: "error", message: "GPU source failed" });
    expect(reduceMonitor(failed, { end: "failed" })).toBe(failed);
  });
  it("starts reading on null and appends only known GPU load", () => {
    const live = reduceMonitor(reading, { stats });
    expect(reduceMonitor(live, { stats: null })).toEqual(reading);
    const unknown = { ...stats, cpu: { ...stats.cpu, usagePercent: 30 }, gpus: [{ ...stats.gpus[0], usagePercent: null }] };
    expect(reduceMonitor(live, { stats: unknown })).toMatchObject({ cpu: [24, 30], gpus: [[18]] });
    expect(reduceMonitor(reading, { stats: unknown })).toMatchObject({ gpus: [[]] });
  });
});
it("keeps only the last 60 history samples without mutating its input", () => {
  const history = Array.from({ length: 60 }, (_, index) => index);
  expect(appendSample(history, 60)).toEqual([...Array.from({ length: 59 }, (_, index) => index + 1), 60]);
  expect(history[0]).toBe(0);
});
it("uses the agreed meter boundaries and binary byte units", () => {
  expect([79, 80, 89, 90].map(meterTone)).toEqual(["normal", "warm", "warm", "hot"]);
  expect(formatBytes(17179869184)).toBe("16 GB");
  expect(formatBytes(536870912)).toBe("512 MB");
  expect(formatBytes(16965120819)).toBe("15.8 GB");
  expect(formatBytes(1979120929997)).toBe("1.8 TB");
  expect([usedPercent(1, 0), usedPercent(-1, 2), usedPercent(3, 2), usedPercent(1, 2)]).toEqual([0, 0, 100, 50]);
});
// Defect: disk sizes in binary units, so a 994.6 GB disk reads "926.3 GB" beside Finder's 994.6 GB.
it("shows disk space in decimal units", () => {
  expect(formatDiskBytes(994_610_155_520)).toBe("994.6 GB");
  expect(formatDiskBytes(701_263_072_880)).toBe("701.3 GB");
  expect(formatDiskBytes(2_000_398_934_016)).toBe("2 TB");
  expect(formatDiskBytes(512_000_000)).toBe("512 MB");
  expect(formatBytes(994_610_155_520)).toBe("926.3 GB");
});
