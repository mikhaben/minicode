import { wire } from "../../wire";

export const description = wire("BackendDescription", {
  arch: "aarch64", bootId: "mock-boot", build: "mock",
  capabilities: ["account-signin-v1", "data-folders-v1", "gateway-stream-v1", "inbox", "machine-settings-v1", "new-chat-defaults-v1", "opencode-keys-v1", "project-fields-v1", "session-chat-view-v1", "session-create-agent-mode-v1", "session-objectives-v1", "session-turn-v1", "terminals"],
  defaultCwd: "/Users/demo", environmentId: "mock-local", homeDir: "/Users/demo",
  hostName: "demo", namespace: "dev", platform: "darwin",
});
export const status = wire("BackendStatus", {
  bootId: "mock-boot", startedAt: 0, state: "running", updateReserved: false,
  running: { total: 0 },
});
/**
 * Devices paired with this machine; each expires 90 days after it was last seen (backend `DEVICE_IDLE_MS`).
 * The iPhone has a connection open, so the daemon lists it `online`; it omits the field for the others.
 */
export const devices = wire("DevicesListed", {
  devices: [
    {
      deviceId: "device-iphone", app: "minicode", name: "Alex’s iPhone", kind: "mobile", createdAt: 0, lastSeenAt: 0, expiresAt: 7_776_000_000, online: true,
      history: [{ event: "paired", actor: null, at: 0 }, { event: "disconnected", actor: "machine", at: -86_400_000 }, { event: "paired", actor: null, at: -3_456_000_000 }],
    },
    {
      deviceId: "device-browser", app: "minicode", name: "Workshop browser", kind: "web", createdAt: -172_800_000, lastSeenAt: -172_800_000, expiresAt: 7_603_200_000,
      history: [{ event: "paired", actor: null, at: -172_800_000 }],
    },
  ],
});
