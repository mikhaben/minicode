import { expect, it } from "vitest";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";
import type { ModelsChanged } from "@minicode/protocol";

it("serves a wire-valid models.changed snapshot before scoped model reads", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const snapshots: ModelsChanged[] = [];
  const subscription = host.subscribe("models.changed", {}, {
    snapshot: value => snapshots.push(value), event() {},
  });
  scheduler.advance(0);
  expect(snapshots).toEqual([{ harnesses: ["claude", "codex", "opencode", "pi", "antigravity"] }]);
  const catalog = await host.call("models.list", { projectId: "project-atlas", harnesses: ["pi"] });
  expect(Object.keys(catalog.models)).toEqual(["pi"]);
  subscription.close();
});
