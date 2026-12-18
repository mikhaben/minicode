import { PROTOCOL_GENERATION } from "@minicode/protocol";
import { describe, expect, it } from "vitest";
import { buildLabel, runningItems, runningSummary, systemLabel, deviceBuildLabel, deviceUpdateNote } from "./backendLabels";

const idle = { total: 0 };

describe("running work", () => {
  it("lists only the kinds that are running, singular for one", () => {
    expect(
      runningItems({ kinds: { session: 2, terminal: 1, automationLaunch: 1 }, total: 4 }),
    ).toEqual([
      { kind: "session", count: 2, label: "sessions" },
      { kind: "terminal", count: 1, label: "terminal" },
      { kind: "automationLaunch", count: 1, label: "automation launch" },
    ]);
    expect(runningSummary({ kinds: { session: 1, terminal: 1 }, total: 2 })).toBe(
      "1 session, 1 terminal",
    );
  });

  it("shows agent reports, and an unknown kind under its own name", () => {
    expect(runningItems({ kinds: { report: 1 }, total: 1 })).toEqual([
      { kind: "report", count: 1, label: "agent report" },
    ]);
    expect(runningSummary({ kinds: { report: 1 }, total: 1 })).toBe("1 agent report");
    expect(runningSummary({ kinds: { novel: 2 }, total: 2 })).toBe("2 novel");
  });

  it("names what a restart interrupts, and nothing when nothing runs", () => {
    expect(
      runningSummary({ kinds: { session: 2, accountRefresh: 3 }, total: 5 }),
    ).toBe("2 sessions, 3 account refreshes");
    expect(runningSummary(idle)).toBeNull();
    expect(runningSummary(null)).toBeNull();
  });
});

// Defect: the row shows a full hash, hides a dirty build, or goes blank for a daemon that names no version.
describe("buildLabel", () => {
  const stamp = { committedAt: 1791460800, commit: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678", dirty: false };
  it("shows the release version and short commit", () => {
    expect(buildLabel({ version: "0.1.0", stamp }, "abc123")).toBe("0.1.0 · a1b2c3d");
  });
  it("marks a commit built with uncommitted changes", () => {
    expect(buildLabel({ version: "0.1.0", stamp: { ...stamp, dirty: true } }, null)).toBe("0.1.0 · a1b2c3d-dirty");
  });
  it("falls back to the build id when the daemon names neither", () => {
    expect(buildLabel({ version: null, stamp: null }, "abc123")).toBe("abc123");
    expect(buildLabel(undefined, "abc123")).toBe("abc123");
  });
});

// Defect: the page shows the wire's raw "darwin"/"aarch64", or renames Linux's architecture to Apple's.
describe("systemLabel", () => {
  it("names the system and Apple's architecture name on macOS only", () => {
    expect(systemLabel({ platform: "darwin", arch: "aarch64" })).toBe("macOS · arm64");
    expect(systemLabel({ platform: "linux", arch: "aarch64" })).toBe("Linux · aarch64");
    expect(systemLabel({ platform: "unknown", arch: "x86_64" })).toBe("Unknown system · x86_64");
  });
});

describe("device compatibility", () => {
  // Defects: the wrong side is told to update, or a current or unreported device is flagged.
  it("names the older side of a device's last hello, and nothing when they match or it named none", () => {
    expect(deviceUpdateNote({ appProtocol: PROTOCOL_GENERATION - 1 })).toContain("Update the app");
    expect(deviceUpdateNote({ appProtocol: PROTOCOL_GENERATION + 1 })).toContain("Update the backend");
    expect(deviceUpdateNote({ appProtocol: PROTOCOL_GENERATION })).toBeNull();
    expect(deviceUpdateNote({})).toBeNull();
  });
  // Defect: a device that named no release shows a blank build instead of none.
  it("labels a device's build only when it named one", () => {
    expect(deviceBuildLabel({ appVersion: "0.1.0", appStamp: { committedAt: 1, commit: "5d0e7b2c9a", dirty: true } })).toBe("0.1.0 · 5d0e7b2-dirty");
    expect(deviceBuildLabel({})).toBeFalsy();
  });
});
