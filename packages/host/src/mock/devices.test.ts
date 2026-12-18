import { expect, it, vi } from "vitest";
import { createMockHost, createManualScheduler } from "./index";
import { createWireValidator } from "./validate.testHelpers";

function host(scenario: "demo" | "empty" = "demo") {
  const scheduler = createManualScheduler();
  return { host: createMockHost({ scenario, scheduler, validate: createWireValidator() }), scheduler };
}

// Catches a devices topic without history, expiry or presence, or one that keeps a revoked device listed.
it("lists devices with history, expiry and presence on auth.devices and drops a revoked one", async () => {
  const { host: mock, scheduler } = host();
  const snapshot = vi.fn(), event = vi.fn();
  mock.subscribe("auth.devices", {}, { snapshot, event }); scheduler.advance(0);
  const [{ devices }] = snapshot.mock.calls[0];
  expect(devices[0]).toMatchObject({ deviceId: "device-iphone", name: "Alex’s iPhone", expiresAt: expect.any(Number), online: true, history: [{ event: "paired" }, { event: "disconnected", actor: "machine" }, { event: "paired" }] });
  expect(devices[1].name).toBe("Workshop browser");
  expect(devices[1]).not.toHaveProperty("online");
  expect((await mock.call("push.status", {})).phones).toContainEqual(expect.objectContaining({ deviceId: "device-iphone", name: "Alex’s iPhone" }));
  await expect(mock.call("auth.devices.revoke", { deviceId: "missing" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_device" } });
  await mock.call("auth.devices.revoke", { deviceId: "device-iphone" }); scheduler.advance(0);
  expect(event.mock.calls.at(-1)?.[0].devices.map((device: { deviceId: string }) => device.deviceId)).toEqual(["device-browser"]);
});

// Catches a pairing code without the QR the desktop draws, or one minted for an address the backend refuses.
it("creates a pairing code with a QR and refuses a missing or insecure base", async () => {
  const { host: mock } = host("empty");
  await expect(mock.call("auth.pairing.create", {})).rejects.toMatchObject({ wire: { code: "bad_request", reason: "pairing_base_required" } });
  await expect(mock.call("auth.pairing.create", { base: "https://a.example", tailscale: true })).rejects.toMatchObject({ wire: { reason: "pairing_base_required" } });
  await expect(mock.call("auth.pairing.create", { base: "http://a.example" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "pairing_base_insecure" } });
  const created = await mock.call("auth.pairing.create", { base: "https://mac.tail0.ts.net" });
  expect(created.link).toBe(`https://mac.tail0.ts.net/pair#code=${created.code}`);
  expect(created.expiresAt).toBe(300_000);
  expect(created.qr?.modules).toMatch(new RegExp(`^[01]{${created.qr!.size ** 2}}$`));
  expect((await mock.call("auth.pairing.create", { tailscale: true })).link).toMatch(/^https:\/\/demo\.tail0mock\.ts\.net\/pair#code=/);
});

// Catches a rename that skips the backend's refusals, writes on a refused call, or leaves the topic stale.
it("renames a device and picks its icon with the backend's refusals, and publishes the change", async () => {
  const { host: mock, scheduler } = host();
  const event = vi.fn();
  mock.subscribe("auth.devices", {}, { snapshot: vi.fn(), event }); scheduler.advance(0);
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "nothing_to_update" } });
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", name: "  " })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_device_name" } });
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", name: "a\u0007b" })).rejects.toMatchObject({ wire: { reason: "invalid_device_name" } });
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", name: "x".repeat(65), icon: "laptop" })).rejects.toMatchObject({
    message: "A device name is too long: device_name_chars=64, asked for 65",
    wire: { code: "limit_exceeded", reason: "invalid_device_name", limit: { name: "device_name_chars", max: 64, actual: 65 } },
  });
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", name: "Phone", icon: "Laptop" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_icon" } });
  await expect(mock.call("auth.devices.update", { deviceId: "missing", name: "Phone" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_device" } });
  expect(event).not.toHaveBeenCalled();

  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", icon: "travel" })).resolves.toEqual({ name: "Alex’s iPhone", icon: "travel", updatedAt: 0 });
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", name: `  ${"é".repeat(64)}  ` })).resolves.toEqual({ name: "é".repeat(64), icon: "travel", updatedAt: 0 });
  scheduler.advance(0);
  expect(event.mock.calls.at(-1)?.[0].devices[0]).toMatchObject({ deviceId: "device-iphone", name: "é".repeat(64), icon: "travel" });
});

// Catches a paired device that can rename another device, or a device connection the mock doesn't list.
it("lets a paired device's connection update only its own device", async () => {
  const scheduler = createManualScheduler();
  const mock = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator(), clientKind: "mobile", deviceId: "phone-1" });
  await expect(mock.call("auth.devices.update", { deviceId: "device-iphone", name: "Mine" })).rejects.toMatchObject({ wire: { code: "forbidden", reason: "other_device" } });
  await expect(mock.call("auth.devices.update", { deviceId: "phone-1", name: "Mine", icon: "coffee" })).resolves.toEqual({ name: "Mine", icon: "coffee", updatedAt: 0 });
  const snapshot = vi.fn();
  mock.subscribe("auth.devices", {}, { snapshot, event: vi.fn() }); scheduler.advance(0);
  expect(snapshot.mock.calls[0][0].devices.find((device: { deviceId: string }) => device.deviceId === "phone-1")).toMatchObject({ name: "Mine", icon: "coffee", kind: "mobile" });
});

// D252. Defect: a paired device's connection never learns the name this machine keeps for it, so a
// rename made here never reaches the device.
it("answers a paired device's identity in welcome, after a rename on its next open", async () => {
  const scheduler = createManualScheduler();
  const mock = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator(), clientKind: "mobile", deviceId: "phone-1" });
  scheduler.advance(0);
  expect(mock.status).toMatchObject({ kind: "open", welcome: { device: { name: "phone-1", updatedAt: 0 } } });
  scheduler.advance(5000);
  await mock.call("auth.devices.update", { deviceId: "phone-1", name: "Kitchen phone", icon: "phone" });
  mock.simulateReconnect(); scheduler.advance(0);
  expect(mock.status).toMatchObject({ kind: "open", welcome: { device: { name: "Kitchen phone", icon: "phone", updatedAt: scheduler.now() } } });
});
