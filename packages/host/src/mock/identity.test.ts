import { expect, it } from "vitest";
import type { BackendStatus } from "@minicode/protocol";
import { HostError } from "../errors";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";

function host() {
  const scheduler = createManualScheduler();
  return Object.assign(createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }), { scheduler });
}

async function refusal(call: Promise<unknown>) {
  const error = await call.then(() => undefined, (caught: unknown) => caught);
  expect(error).toBeInstanceOf(HostError);
  return (error as HostError).wire;
}

it.each(["demo", "empty", "stress", "agents"] as const)("anchors %s uptime to the injected clock and keeps the boot time through updates", async scenario => {
  const scheduler = createManualScheduler();
  scheduler.advance(1_000_000_000);
  const mock = createMockHost({ scenario, scheduler });
  const seen: BackendStatus[] = [];
  const subscription = mock.subscribe("backend.status", {}, { snapshot: value => seen.push(value), event: value => seen.push(value) });
  scheduler.advance(0);
  // The sample uptime policy is three days and four hours.
  expect(seen[0].startedAt).toBe(726_400_000);
  scheduler.advance(60_000);
  await mock.call("backend.identity.set", { name: "Kitchen" });
  scheduler.advance(0);
  expect(seen.at(-1)?.startedAt).toBe(726_400_000);
  subscription.close();
});

// Catches a mock that accepts any name or icon, so the apps' error paths never run against it.
it("refuses names and icons the backend refuses, with its reason codes and limit", async () => {
  const mock = host();
  expect((await refusal(mock.call("backend.identity.set", { name: "  " }))).reason).toBe("invalid_name");
  expect((await refusal(mock.call("backend.identity.set", { icon: "Laptop" }))).reason).toBe("invalid_icon");
  const tooLong = await refusal(mock.call("backend.identity.set", { name: "x".repeat(101) }));
  expect(tooLong.code).toBe("limit_exceeded");
  expect(tooLong.message).toMatch(/name_chars=100, asked for 101$/);
});

// Catches a rename that the describe result keeps but the status topic never pushes.
it("publishes a rename on backend.status and clears it again", async () => {
  const mock = host();
  const seen: BackendStatus[] = [];
  const subscription = mock.subscribe("backend.status", {}, { snapshot: (status) => seen.push(status), event: (status) => seen.push(status) });
  await mock.call("backend.identity.set", { name: " Netcup ", icon: "server" });
  mock.scheduler.advance(0);
  expect(seen.at(-1)).toMatchObject({ name: "Netcup", icon: "server" });
  expect(await mock.call("backend.describe", {})).toMatchObject({ name: "Netcup", icon: "server" });
  await mock.call("backend.identity.set", { clearName: true });
  mock.scheduler.advance(0);
  expect(seen.at(-1)?.name).toBeUndefined();
  expect(seen.at(-1)?.icon).toBe("server");
  subscription.close();
});
