import type { MachineStorage } from "@minicode/protocol";
import { formatBytes } from "./monitor";

export type StorageNotice = { level: "low" | "critical"; title: string; detail: string; dismissible: boolean };

export function storageNotice(name: string, storage: MachineStorage | null | undefined): StorageNotice | undefined {
  if (!storage || (storage.level !== "low" && storage.level !== "critical")) return undefined;
  const critical = storage.level === "critical";
  const room = `${formatBytes(storage.availableBytes)} free of ${formatBytes(storage.totalBytes)}.`;
  const limit = formatBytes(storage.criticalBytes);
  return critical
    ? { level: "critical", title: `Disk full on ${name}`, detail: `${room} New worktrees and automation runs are paused below ${limit}. Free space to continue.`, dismissible: false }
    : { level: "low", title: `Disk almost full on ${name}`, detail: `${room} New worktrees and automation runs pause below ${limit}. Free space before then.`, dismissible: true };
}

export function storageDismissKey(machine: string, bootId: string): string {
  return `${machine}:${bootId}`;
}
