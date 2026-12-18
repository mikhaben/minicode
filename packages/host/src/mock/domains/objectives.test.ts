import { expect, it } from "vitest";
import type { HostSession, SessionSync } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function fixture() {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  let session: HostSession | undefined;
  const sync = (value: SessionSync) => { if (value.kind !== "unchanged") session = value.value; };
  host.subscribe("session", { sessionId: "session-2" }, { snapshot: sync, event: sync });
  scheduler.advance(0);
  return { host, scheduler, session: () => session! };
}

it("publishes normalized add/edit/remove and replays an add without duplicates or reverting edits", async () => {
  const { host, scheduler, session } = fixture();
  const receipt = await host.call("sessions.addObjective", { sessionId: "session-2", text: "\u0085# Goal\r\nkeep context\u2003" }, { commandId: "goal" });
  scheduler.advance(0);
  expect(receipt).toMatchObject({ commandId: "goal", sessionId: "session-2" });
  expect(session().objectives).toEqual([{ id: "obj-goal", text: "# Goal\nkeep context", createdAt: 0, updatedAt: 0 }]);
  await host.call("sessions.updateObjective", { sessionId: "session-2", objectiveId: "obj-goal", text: "changed" });
  await host.call("sessions.addObjective", { sessionId: "session-2", text: "\u0085# Goal\r\nkeep context\u2003" }, { commandId: "goal" });
  scheduler.advance(0);
  expect(session().objectives?.map((item) => item.text)).toEqual(["changed"]);
  await host.call("sessions.removeObjective", { sessionId: "session-2", objectiveId: "obj-goal" });
  scheduler.advance(0);
  expect(session().objectives).toBeUndefined();
  await expect(host.call("sessions.removeObjective", { sessionId: "session-2", objectiveId: "obj-goal" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "objective_not_found" } });
});

it("enforces scalar text and count limits on create and mutations, and refuses ask sessions", async () => {
  const { host } = fixture();
  await expect(host.call("sessions.addObjective", { sessionId: "session-1", text: "goal" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "ask_session" } });
  await expect(host.call("sessions.addObjective", { sessionId: "session-2", text: "\u0085" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_params" } });
  const create = { projectId: "project-atlas", harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" } as const;
  await expect(host.call("sessions.create", { ...create, objectives: Array(21).fill("goal") })).rejects.toMatchObject({ message: "objectives_count=20, asked for 21", wire: { code: "limit_exceeded" } });
  const { sessionId } = await host.call("sessions.create", { ...create, objectives: ["😀".repeat(8000)] });
  await expect(host.call("sessions.addObjective", { sessionId, text: "x" })).rejects.toMatchObject({ message: "objectives_chars=8000, asked for 8001", wire: { code: "limit_exceeded" } });
});
