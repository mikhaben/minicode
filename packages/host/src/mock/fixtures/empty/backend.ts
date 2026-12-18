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
export const devices = wire("DevicesListed", { devices: [] });
