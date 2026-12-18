import { PROTOCOL_GENERATION } from "@minicode/protocol";
import { wire } from "../../wire";
export const machines = [wire("Machine", {
  id: "machine-gateway", name: "Gateway server", ssh: { target: "demo@gateway" }, environmentId: "mock-remote",
  target: "linux-x64", createdAt: 1791460800000, connection: "connected", build: "mock", protocol: PROTOCOL_GENERATION,
  version: "0.1.0", stamp: { committedAt: 1791460800, commit: "a3f9c1e8b2d4f60718293a4b5c6d7e8f90a1b2c3", dirty: false }, history: [{ event: "added", at: 1791460800000 }],
})];
