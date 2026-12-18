import { expect, it } from "vitest";
import { recordedFixtures } from "./wire";
import { validateRecordedFixtures } from "./validate.testHelpers";

const modules = import.meta.glob("./fixtures/**/*.ts", { eager: true });
it("every fixture module records wire data and all recorded values conform to the protocol", () => {
  const files = Object.keys(modules);
  expect(files.length).toBeGreaterThan(0);
  for (const file of files) {
    expect(recordedFixtures.some((fixture) => fixture.file.includes(file.slice(2))), `no wire fixture recorded by ${file}`).toBe(true);
  }
  expect(validateRecordedFixtures()).toEqual([]);
});

// Defect: a label key the app never reads (`account:<provider>:<id>`), so the mock's sample names never show.
it("every login label fixture uses the account:<id> key of a login in the same world", async () => {
  const demo = { settings: await import("./fixtures/demo/settings"), accounts: await import("./fixtures/demo/accounts") };
  const stress = { settings: await import("./fixtures/stress/settings"), accounts: await import("./fixtures/stress/accounts") };
  const remote = await import("./fixtures/demo/remote");
  const worlds = [
    { name: "demo", labels: demo.settings.settings.settings["accounts.labels"], snapshots: [demo.accounts.claude, demo.accounts.codex] },
    { name: "stress", labels: stress.settings.settings.settings["accounts.labels"], snapshots: [stress.accounts.claude, stress.accounts.codex] },
    { name: "remote", labels: remote.settings.settings["accounts.labels"], snapshots: [remote.claude, remote.codex] },
  ];
  for (const world of worlds) {
    const ids = new Set(world.snapshots.flatMap(snapshot => snapshot.accounts.map(account => account.id)));
    const keys = Object.keys(world.labels ?? {}).filter(key => key.startsWith("account:"));
    expect(keys.length, world.name).toBeGreaterThan(0);
    for (const key of keys) expect(ids.has(key.slice("account:".length)), `${world.name}: ${key}`).toBe(true);
  }
});
