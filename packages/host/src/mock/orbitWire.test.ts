import { afterEach, expect, it, vi } from "vitest";
import type { HostSession, SessionSync } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "./index";
import * as fixtures from "./sessionFixtures";

afterEach(() => vi.restoreAllMocks());

it("project identity round-trips without changing its mascot and rejects invalid icons", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const projectId = (await host.call("projects.list", {}))[0].id;
  await host.call("projects.update", { projectId, mascot: "cat", identity: "icon", icon: "rocket" });
  expect((await host.call("projects.list", {})).find(p => p.id === projectId)).toMatchObject({ identity: "icon", icon: "rocket", mascot: "cat" });
  await expect(host.call("projects.update", { projectId, icon: "Rocket!" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_params", message: expect.stringContaining("Rocket!") } });
  await host.call("projects.update", { projectId, identity: "none", clearIcon: true });
  expect((await host.call("projects.list", {})).find(p => p.id === projectId)).toMatchObject({ identity: "none", mascot: "cat" });
  expect((await host.call("projects.list", {})).find(p => p.id === projectId)?.icon).toBeUndefined();
});

it("queue moves publish before-id and end order, refuse missing ids and leave self moves unchanged", async () => {
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].session.queuedMessages = ["a", "b", "c"].map(id => ({ id, text: id }));
    rows[0].session.queueStatus = "paused";
    return rows;
  });
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler });
  let value!: HostSession;
  const receive = (sync: SessionSync) => { if (sync.kind !== "unchanged") value = sync.value; };
  const sub = host.subscribe("session", { sessionId: "session-rich" }, { snapshot: receive, event: receive });
  scheduler.advance(0);
  const move = (queueId: string, beforeQueueId?: string) => host.call("sessions.queue.move", { sessionId: "session-rich", queueId, beforeQueueId });
  await move("c", "a"); scheduler.advance(0);
  expect(value.session.queuedMessages?.map(q => q.id)).toEqual(["c", "a", "b"]);
  await move("c"); scheduler.advance(0);
  expect(value.session.queuedMessages?.map(q => q.id)).toEqual(["a", "b", "c"]);
  await move("b", "b"); scheduler.advance(0);
  expect(value.session.queuedMessages?.map(q => q.id)).toEqual(["a", "b", "c"]);
  await expect(move("missing")).rejects.toMatchObject({ wire: { code: "not_found" } });
  await expect(move("a", "missing")).rejects.toMatchObject({ wire: { code: "not_found" } });
  await expect(host.call("sessions.queue.move", { sessionId: "missing", queueId: "a" })).rejects.toMatchObject({ wire: { code: "not_found" } });
  await host.call("sessions.queue.hold", { sessionId: "session-rich", queueId: "b" });
  await expect(move("c", "a")).rejects.toMatchObject({ wire: { reason: "queue_held" } });
  await expect(move("a")).rejects.toMatchObject({ wire: { reason: "queue_held" } });
  await move("b", "c");
  scheduler.advance(0);
  expect(value.session.queuedMessages?.map(q => q.id)).toEqual(["a", "b", "c"]);
  sub.close();
});
