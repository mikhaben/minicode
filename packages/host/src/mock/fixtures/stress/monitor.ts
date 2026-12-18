import { wire } from "../../wire";

export const local = wire("MachineStats", {
  cpu: { model: "Apple M1", cores: 8, usagePercent: 94 },
  memory: { usedBytes: 16106127360, totalBytes: 17179869184 },
  disk: { usedBytes: 515396075520, totalBytes: 549755813888 },
  gpus: [{ name: "Apple M1", usagePercent: null, memoryUsedBytes: null, memoryTotalBytes: null }],
});
export const remote = wire("MachineStats", {
  cpu: { model: "AMD Ryzen 9 5950X", cores: 32, usagePercent: 94 },
  memory: { usedBytes: 64424509440, totalBytes: 68719476736 },
  disk: { usedBytes: 2061584302080, totalBytes: 2199023255552 },
  gpus: [{ name: "NVIDIA RTX 4090", usagePercent: null, memoryUsedBytes: 24159191040, memoryTotalBytes: 25769803776 }],
});
