import { wire } from "../../wire";

export const local = wire("MachineStats", {
  cpu: { model: "Apple M1", cores: 8, usagePercent: 24 },
  memory: { usedBytes: 8589934592, totalBytes: 17179869184 },
  disk: { usedBytes: 274877906944, totalBytes: 549755813888 },
  gpus: [{ name: "Apple M1", usagePercent: 18, memoryUsedBytes: null, memoryTotalBytes: null }],
});
export const remote = wire("MachineStats", {
  cpu: { model: "AMD Ryzen 9 5950X", cores: 32, usagePercent: 42 },
  memory: { usedBytes: 34359738368, totalBytes: 68719476736 },
  disk: { usedBytes: 549755813888, totalBytes: 2199023255552 },
  gpus: [{ name: "NVIDIA RTX 4090", usagePercent: 63, memoryUsedBytes: 8589934592, memoryTotalBytes: 25769803776 }],
});
