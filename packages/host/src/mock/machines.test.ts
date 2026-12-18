import { expect, it, vi } from "vitest";
import { PROTOCOL_GENERATION } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "./index";
import { createWireValidator } from "./validate.testHelpers";

it("reports the daemon reason for an unknown machine", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate: createWireValidator() });
  await expect(host.call("machines.describe", { id: "missing" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "machine_not_found" } });
});

it("reconnects a mobile caller's saved SSH machine without a password request", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, clientKind: "mobile", validate: createWireValidator() });
  const prompt = vi.fn(async () => { throw new Error("Mobile has no SSH password UI"); });
  host.onClientRequest("ssh.prompt", prompt);
  const answer = host.call("machines.reconnect", { id: "machine-gateway", jobId: "mobile-reconnect" }).then(result => ({ result }), error => ({ error }));
  for (let step = 0; step < 8; step++) { scheduler.advance(0); await Promise.resolve(); await Promise.resolve(); }
  expect(await answer).toEqual({ result: { machineId: "machine-gateway" } });
  expect(prompt).not.toHaveBeenCalled();
  expect((await host.call("machines.describe", { id: "machine-gateway" })).machine.connection).toBe("connected");
});

it("preserves the scenario's SSH auth refusal for a noninteractive mobile reconnect", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "stress", scheduler, clientKind: "mobile", validate: createWireValidator() });
  const prompt = vi.fn(async () => ({ answer: "must-not-be-used" }));
  host.onClientRequest("ssh.prompt", prompt);
  const answer = host.call("machines.reconnect", { id: "machine-offline", jobId: "mobile-refused" }).then(result => ({ result }), error => ({ error }));
  for (let step = 0; step < 8; step++) { scheduler.advance(0); await Promise.resolve(); await Promise.resolve(); }
  expect(await answer).toMatchObject({ error: { wire: { code: "unavailable", reason: "ssh_auth_refused" } } });
  expect(prompt).not.toHaveBeenCalled();
  const snapshot = vi.fn();
  host.subscribe("machines", {}, { snapshot, event() {} }); scheduler.advance(0);
  expect(snapshot.mock.calls[0][0].find((row: { id: string }) => row.id === "machine-offline").connection).toBe("offline");
});

it.each(["desktop", "web"] as const)("keeps the %s caller's interactive SSH prompt simulation", async clientKind => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "stress", scheduler, clientKind, validate: createWireValidator() });
  const prompt = vi.fn(async () => ({ answer: "fixture-password" }));
  host.onClientRequest("ssh.prompt", prompt);
  const pending = host.call("machines.reconnect", { id: "machine-offline", jobId: "interactive" });
  for (let step = 0; step < 8; step++) { scheduler.advance(0); await Promise.resolve(); await Promise.resolve(); }
  expect(await pending).toEqual({ machineId: "machine-offline" });
  expect(prompt).toHaveBeenCalledOnce();
});

// Catches a mock whose disconnect leaves the bridge up, or lets a reconnect redial a machine the owner disconnected.
it("disconnects and connects a machine with history, and refuses a reconnect while disconnected", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  await expect(host.call("machines.disconnect", { id: "missing" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "machine_not_found" } });
  await expect(host.call("machines.connect", { id: "missing" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "machine_not_found" } });
  const disconnected = await host.call("machines.disconnect", { id: "machine-gateway" });
  expect(disconnected).toMatchObject({ connection: "disconnected", history: [{ event: "disconnected" }, { event: "added" }] });
  await expect(host.call("projects.list", {}, { env: "mock-remote" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
  await expect(host.call("machines.reconnect", { id: "machine-gateway", jobId: "after-disconnect" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "machine_disconnected" } });
  const connected = await host.call("machines.connect", { id: "machine-gateway" });
  expect(disconnected).toMatchObject({ build: null, protocol: null });
  expect(connected).toMatchObject({ connection: "connected", build: "mock", protocol: PROTOCOL_GENERATION, history: [{ event: "connected" }, { event: "disconnected" }, { event: "added" }] });
  expect(await host.call("projects.list", {}, { env: "mock-remote" })).not.toHaveLength(0);
});

// Defect: a connect slips in while a disconnect still waits for the machine's setup, so the two race (backend `machine_busy`).
it("refuses a second connect or disconnect of a machine while one runs", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, clientKind: "desktop", validate: createWireValidator() });
  host.onClientRequest("ssh.prompt", () => new Promise(() => {}));
  const reconnect = host.call("machines.reconnect", { id: "machine-gateway", jobId: "waiting" }).catch(() => undefined);
  for (let step = 0; step < 4; step++) { scheduler.advance(0); await Promise.resolve(); }
  const disconnect = host.call("machines.disconnect", { id: "machine-gateway" });
  await expect(host.call("machines.connect", { id: "machine-gateway" })).rejects.toMatchObject({ wire: { code: "busy", reason: "machine_busy" } });
  for (let step = 0; step < 8; step++) { scheduler.advance(0); await Promise.resolve(); await Promise.resolve(); }
  expect(await disconnect).toMatchObject({ connection: "disconnected" });
  await reconnect;
  expect(await host.call("machines.connect", { id: "machine-gateway" })).toMatchObject({ connection: "connected" });
});
