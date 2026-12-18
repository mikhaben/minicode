import { expect, it } from "vitest";
import { createManualScheduler, createMockHost } from "../index";

const phone = (deviceId = "p1") => { const scheduler = createManualScheduler(), host = createMockHost({ scenario: "empty", scheduler, clientKind: "mobile", deviceId }); scheduler.advance(0); return host; };

// The backend's wire (docs/protocol.md). Defect: the mock lets a desktop register, so UI tests pass against behavior the daemon refuses.
it("refuses all but a paired phone", async () => {
  const scheduler = createManualScheduler(), desktop = createMockHost({ scenario: "empty", scheduler }); scheduler.advance(0);
  await expect(desktop.call("push.register", { token: "ExponentPushToken[a]" })).rejects.toMatchObject({ wire: { code: "forbidden", reason: "push_phone_only" } });
  await expect(desktop.call("push.unregister", {})).rejects.toMatchObject({ wire: { code: "forbidden", reason: "push_phone_only" } });
});

it("checks a token's shape and names the byte limit", async () => {
  const host = phone();
  await expect(host.call("push.register", { token: "nope" })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  const long = `ExponentPushToken[${"x".repeat(300)}]`;
  await expect(host.call("push.register", { token: long })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "push_token_bytes", max: 256, actual: 319 }, message: expect.stringMatching(/push_token_bytes=256, asked for 319$/) } });
});

// Defect: re-registering leaves two rows, status shows a token, or another app's phones.
it("upserts one row per device and never shows a token", async () => {
  const host = phone();
  await host.call("push.register", { token: "ExponentPushToken[a]" });
  await host.call("push.register", { token: "ExponentPushToken[b]" });
  const { phones } = await host.call("push.status", {});
  expect(phones).toEqual([{ deviceId: "p1", app: "minicode", name: "p1", updatedAt: expect.any(Number) }]);
  expect(JSON.stringify(phones)).not.toContain("PushToken");
  expect((await host.call("push.status", { app: "minibot" })).phones).toEqual([]);
  await host.call("push.unregister", {});
  await host.call("push.unregister", {});
  expect((await host.call("push.status", {})).phones).toEqual([]);
});
