import { machines as demo } from "../demo/machines";
import { wire } from "../../wire";
export const machines = [...demo, wire("Machine", {
  id: "machine-offline", name: "Offline build machine", ssh: { target: "demo@build" }, environmentId: "mock-offline",
  target: "linux-x64", createdAt: 1791460900000, connection: "offline",
  problem: { kind: "auth_refused", message: "SSH authentication was refused. Reconnect to sign in." },
})];
