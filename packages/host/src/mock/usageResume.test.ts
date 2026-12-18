import { afterEach, expect, it, vi } from "vitest";
import { isKnownBlock, type HostSession } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "./index";
import * as fixtures from "./sessionFixtures";
import { usageDomain } from "./domains/usage";

afterEach(() => vi.restoreAllMocks());

async function limited(missingReset = false) {
  const manual = createManualScheduler();
  const epoch = 1791464399000;
  if (missingReset) {
    const original = fixtures.sessionFixtures;
    vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
      const rows = original(...args);
      rows[0].session.usageLimit = { resumeAtReset: false };
      return rows;
    });
    vi.spyOn(usageDomain.methods, "usage.get").mockReturnValue({ kind: "fetch", usage: {
      windows: [{ kind: "session", label: "5-hour", usedPercent: 100, windowMinutes: 300, resetsAt: Date.parse("2026-10-08T15:40:00Z") }], resets: [],
    } });
  }
  const source = createMockHost({ scenario: "demo", scheduler: { now: () => epoch + manual.now(), setTimeout: manual.setTimeout } });
  const row = (await source.call("sessions.list", { projectId: "project-minicode" })).find(row => row.id === "session-rich")!;
  let value!: HostSession;
  source.subscribe("session", { sessionId: row.id }, {
    snapshot: sync => { if (sync.kind === "snapshot") value = sync.value; },
    event: sync => {
      if (sync.kind !== "delta") return;
      const blocks = new Map(value.session.blocks?.map(block => [block.id, block]));
      for (const block of sync.blocks) blocks.set(block.id, block);
      value = { ...sync.value, session: { ...sync.value.session, blocks: (sync.blockIds ?? value.session.blocks!.map(block => block.id)).map(id => blocks.get(id)!) } };
    },
  });
  manual.advance(0);
  await source.call("sessions.usageLimit.update", { sessionId: row.id, resumeAtReset: true });
  manual.advance(0);
  return { source, manual, row, value: () => value, continues: () => value.session.blocks?.filter(isKnownBlock).filter(block => block.role === "user" && block.text === "Continue from where you left off.") };
}

it("continues once at the reset plus 60 seconds, even without a client connection", async () => {
  const f = await limited();
  f.manual.advance(60999);
  expect(f.continues()).toHaveLength(0);
  f.source.simulateReconnect();
  f.manual.advance(1);
  expect(f.continues()).toHaveLength(1);
  expect(f.value().session.usageLimit).toBeUndefined();
  f.manual.advance(60000);
  expect(f.continues()).toHaveLength(1);
});

// The control is the same armed session left alone: it continues, so no continue after the action is the cancellation's doing.
it.each(["flag off", "dismiss", "archive", "new turn", "delete"])("cancels automatic continuation on %s", async action => {
  const control = await limited();
  control.manual.advance(61000);
  expect(control.continues()).toHaveLength(1);
  const f = await limited();
  if (action === "flag off") await f.source.call("sessions.usageLimit.update", { sessionId: f.row.id, resumeAtReset: false });
  if (action === "dismiss") await f.source.call("sessions.usageLimit.update", { sessionId: f.row.id, dismiss: true });
  if (action === "archive") await f.source.call("sessions.update", { sessionId: f.row.id, projectId: f.row.projectId, archived: true });
  if (action === "new turn") await f.source.call("sessions.send", { sessionId: f.row.id, text: "Another turn" });
  if (action === "delete") await f.source.call("sessions.delete", { sessionId: f.row.id, projectId: f.row.projectId });
  f.manual.advance(61000);
  expect(f.continues()).toHaveLength(0);
  if (action === "new turn") expect(f.value().session.usageLimit).toBeUndefined();
  if (action === "archive") {
    await f.source.call("sessions.update", { sessionId: f.row.id, projectId: f.row.projectId, archived: false });
    f.manual.advance(0);
    expect(f.continues()).toHaveLength(1);
  }
});

it("fills a missing reset from the account place's exhausted usage", async () => {
  const f = await limited(true);
  expect(f.value().session.usageLimit?.resetsAt).toBe(Date.parse("2026-10-08T15:40:00Z"));
  expect(usageDomain.methods["usage.get"]).toHaveBeenCalledWith(expect.anything(), { source: { kind: "place", provider: "claude", placeId: "default" } });
});

// Backend composer::usage_limit leaves a session without a limit unchanged. Defect: the mock
// invents a limit, and a continuation, from a flag change alone.
it("leaves a session without a usage limit unchanged", async () => {
  const manual = createManualScheduler();
  const source = createMockHost({ scenario: "demo", scheduler: manual });
  const row = (await source.call("sessions.list", { projectId: "project-minicode" })).find(row => row.id !== "session-rich")!;
  const snapshots: HostSession[] = [];
  source.subscribe("session", { sessionId: row.id }, { snapshot: sync => { if (sync.kind === "snapshot") snapshots.push(sync.value); }, event: () => {} });
  manual.advance(0);
  await source.call("sessions.usageLimit.update", { sessionId: row.id, resumeAtReset: true, resetsAt: 1791464400000 });
  source.simulateReconnect();
  manual.advance(0);
  expect(snapshots.length).toBeGreaterThan(1);
  for (const value of snapshots) expect(value.session.usageLimit).toBeUndefined();
});
