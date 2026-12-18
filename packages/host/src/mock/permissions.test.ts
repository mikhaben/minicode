import { expect, it } from "vitest";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";

function host() {
  const scheduler = createManualScheduler();
  return Object.assign(createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }), { scheduler });
}

// Catches a mock that reports Full Disk Access for a Linux machine, or reports a Mac's daemon outside its app bundle.
it("reports a Mac's Full Disk Access and app bundle, and nothing to allow on Linux", async () => {
  const mock = host();
  const mac = await mock.call("backend.permissions.get", {});
  expect(mac).toMatchObject({ platform: "darwin", fullDiskAccess: "off", listedAs: "Minicode" });
  expect(mac.executable).toMatch(/\/Minicode\.app\/Contents\/MacOS\/minicode-host$/);
  const linux = await mock.call("backend.permissions.get", {}, { env: "mock-remote" });
  expect(linux).toMatchObject({ platform: "linux" });
  expect(linux.fullDiskAccess).toBeUndefined();
});
