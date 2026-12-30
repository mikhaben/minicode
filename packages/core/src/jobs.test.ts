import { describe, expect, it } from "vitest";
import type { Job, JobsActiveState } from "@minicode/protocol";
import {
  canStopJob,
  capLogText,
  classifyJob,
  emptyJobLogText,
  jobStateLabel,
  machineSlotsSummary,
} from "./jobs";

function makeJob(overrides: Partial<Job> = {}): Job {
  return {
    id: "job-1",
    seq: 1,
    role: "local",
    app: "minicode",
    cwd: "/tmp/repo",
    title: "pnpm test",
    status: "running",
    createdAt: 1,
    updatedAt: 2,
    ...overrides,
  };
}

describe("jobs core rules", () => {
  it("classifies active, offline and ended states without treating offline as finished", () => {
    const waiting = makeJob({ status: "queued", queuePosition: 3 });
    expect(jobStateLabel(classifyJob(waiting, false))).toBe("Waiting #3");
    expect(canStopJob(waiting)).toBe(true);

    const sending = makeJob({ status: "preparing", role: "origin" });
    expect(jobStateLabel(classifyJob(sending, false))).toBe("Sending source");

    const runningRemote = makeJob({ status: "running", role: "origin" });
    expect(jobStateLabel(classifyJob(runningRemote, true))).toBe("Machine offline (running)");
    expect(canStopJob(runningRemote)).toBe(true);

    const passed = makeJob({ status: "ended", outcome: { kind: "exited", code: 0 } });
    expect(jobStateLabel(classifyJob(passed, false))).toBe("Passed");
    expect(canStopJob(passed)).toBe(false);
    expect(emptyJobLogText(passed)).toBe("No output captured.");
    expect(emptyJobLogText(makeJob())).toBe("No output yet.");

    const failed = makeJob({
      status: "ended",
      role: "origin",
      outcome: { kind: "exited", code: 2 },
    });
    expect(jobStateLabel(classifyJob(failed, false))).toBe("Failed (exit 2)");
    expect(canStopJob(failed)).toBe(false);

    const stopped = makeJob({
      status: "ended",
      outcome: { kind: "stopped", by: "battery" },
    });
    expect(jobStateLabel(classifyJob(stopped, false))).toBe("Stopped (battery)");
  });

  it("excludes origin rows from local machine slot counts and caps log text", () => {
    const active: JobsActiveState = {
      slots: 2,
      paused: false,
      running: [
        makeJob({ id: "loc", role: "local" }),
        makeJob({ id: "rem", role: "origin", machineId: "env-2" }),
      ],
      queued: [makeJob({ id: "q-rem", role: "origin", status: "queued" })],
      recent: [],
      otherAppsRunning: 0,
      otherAppsQueued: 0,
      battery: { kind: "none" },
      updateReserved: false,
      acceptRemote: false,
    };
    expect(machineSlotsSummary(active)).toBe("1/2 slots");
    expect(capLogText("abcdef", 4)).toEqual({ text: "cdef", truncated: true });
  });
});
