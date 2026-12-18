import type { MachineStorage } from "@minicode/protocol";
import { storageNotice } from "../../src/machineStorage";

const GIB = 1024 ** 3;
const LIMITS = { totalBytes: 926 * GIB, lowBytes: 25 * GIB, criticalBytes: 2 * GIB };
const storage = (level: MachineStorage["level"], availableBytes: number): MachineStorage => ({ level, availableBytes, ...LIMITS });

const inputs: { name: string; storage: MachineStorage | null }[] = [
  { name: "Studio", storage: null },
  { name: "Studio", storage: storage("ok", 300 * GIB) },
  { name: "Studio", storage: storage("unknown", 0) },
  { name: "Studio", storage: storage("low", 18.25 * GIB) },
  { name: "This Mac", storage: storage("critical", Math.round(1.4 * GIB)) },
  { name: "Studio", storage: storage("critical", 0) },
];

export const STORAGE_VECTORS: Record<string, () => string> = {
  "machine-storage/notice": () =>
    `${JSON.stringify(inputs.map((input) => ({ input, output: storageNotice(input.name, input.storage) ?? null })), null, 2)}\n`,
};
