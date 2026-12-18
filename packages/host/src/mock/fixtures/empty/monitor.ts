import { wire } from "../../wire";

export const local = wire("MachineStats", {
  cpu: { model: "Apple M1", cores: 8, usagePercent: 3 },
  memory: { usedBytes: 4294967296, totalBytes: 17179869184 },
  disk: null,
  gpus: [],
});
export const remote = wire("MachineStats", { ...local, cpu: { model: "AMD Ryzen 9 5950X", cores: 32, usagePercent: 3 } });
