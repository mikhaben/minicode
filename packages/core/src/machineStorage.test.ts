import { describe, expect, it } from "vitest";
import type { MachineStorage } from "@minicode/protocol";
import { storageDismissKey, storageNotice } from "./machineStorage";

const GIB = 1024 ** 3;
const at = (level: MachineStorage["level"], availableBytes: number): MachineStorage =>
  ({ level, availableBytes, totalBytes: 926 * GIB, lowBytes: 25 * GIB, criticalBytes: 2 * GIB });

describe("storageNotice", () => {
  it("names free space, the total, the limit and the ask, and can't be dismissed when full", () => {
    expect(storageNotice("Studio", at("critical", 1.4 * GIB))).toEqual({
      level: "critical",
      title: "Disk full on Studio",
      detail: "1.4 GB free of 926 GB. New worktrees and automation runs are paused below 2 GB. Free space to continue.",
      dismissible: false,
    });
  });

  it("warns while space is low and may be dismissed", () => {
    expect(storageNotice("Studio", at("low", 18.25 * GIB))).toEqual({
      level: "low",
      title: "Disk almost full on Studio",
      detail: "18.3 GB free of 926 GB. New worktrees and automation runs pause below 2 GB. Free space before then.",
      dismissible: true,
    });
  });

  it("shows nothing at ok, for an unknown level or without a reading", () => {
    expect(storageNotice("Studio", at("ok", 300 * GIB))).toBeUndefined();
    expect(storageNotice("Studio", at("unknown", 0))).toBeUndefined();
    expect(storageNotice("Studio", undefined)).toBeUndefined();
    expect(storageNotice("Studio", null)).toBeUndefined();
  });

  it("keeps a dismissal for one machine's boot", () => {
    expect(storageDismissKey("env-1", "boot-a")).not.toBe(storageDismissKey("env-1", "boot-b"));
  });
});
