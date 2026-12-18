import { describe, expect, it } from "vitest";
import { PROTOCOL_GENERATION, type Welcome } from "@minicode/protocol";
import { debugInfoText } from "./debugInfo";

const welcome = { protocol: 2, bootId: "boot-1", environmentId: "env-a", namespace: "prod", build: "build-hash", methods: [], topics: [], capabilities: [], connectionId: "conn-1", version: "0.2.0", stamp: { committedAt: 1, commit: "5d0e7b2c9a1f", dirty: true } } as unknown as Welcome;

describe("debugInfoText", () => {
  // Defects: a machine that can't connect loses the reason that makes the report useful, or a report leaves out which builds are involved.
  it("names this app, each machine's backend when open and its refusal when not", () => {
    const text = debugInfoText({ app: "Minicode", release: { version: "0.1.0", stamp: { committedAt: 1, commit: "abcdef0123", dirty: false } }, platform: "iOS 26.0", device: "Desk phone", at: 0, machines: [
      { name: "Studio", environmentId: "env-a", baseUrl: "https://studio.test", state: "paired", system: "macOS · arm64", status: { kind: "open", welcome }, lastEvent: { event: "connected", at: 0 } },
      { name: "Old box", environmentId: "env-b", baseUrl: "https://old.test", state: "paired", status: { kind: "failed", reason: "protocol_mismatch", message: "Update it." } },
    ] });
    expect(text).toContain("App: Minicode 0.1.0 · abcdef0");
    expect(text).toContain(`Protocol: ${PROTOCOL_GENERATION}`);
    expect(text).toContain("Device: Desk phone");
    for (const line of ["Machine: Studio", "Id: env-a", "Address: https://studio.test", "System: macOS · arm64", "Backend: 0.2.0 · 5d0e7b2-dirty", "Build id: build-hash", "Namespace: prod", "Boot id: boot-1", "Connection id: conn-1", "Last event: connected at 1970-01-01T00:00:00.000Z"]) expect(text).toContain(line);
    expect(text).toContain("Connection: failed: protocol_mismatch: Update it.");
  });
  // Defect: an unstamped build reads as an empty version instead of saying it has none.
  it("says when this app has no build stamp", () => {
    expect(debugInfoText({ app: "Mini", release: undefined, platform: "android 36", device: undefined, at: 0, machines: [] })).toContain("App: Mini (no build stamp)");
  });
});
