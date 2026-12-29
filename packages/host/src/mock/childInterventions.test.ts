import { expect, it } from "vitest";
import type { ActiveSessions, HostSession, WatchedSessions } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "./index";
import { createWireValidator } from "./validate.testHelpers";
import { domains } from "./registry";
import type { MockDomain } from "./state";

function fixture(parent = "agent-intervention-parent") {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
  let watched: WatchedSessions = { sessions: [] };
  const update = (value: WatchedSessions) => { watched = value; };
  host.subscribe("agents.watching", { sessionId: parent }, { snapshot: update, event: update });
  scheduler.advance(0);
  return { host, scheduler, entry: (id: string) => { scheduler.advance(0); return watched.sessions.find(entry => entry.sessionId === id); } };
}

it("does not lose user provenance, stop attribution, or turn boundaries while exercising a child", async () => {
  const { host, scheduler, entry } = fixture();
  const sessionId = "agent-intervention-user";
  await host.call("sessions.send", { sessionId, text: "User request" }, { commandId: "own-turn" });
  expect(entry(sessionId)?.row?.latestTurn).toMatchObject({ startedAt: 0, lastUserInputAt: 0, provenance: { initiatedBy: { kind: "user" }, exchangeId: "own-turn" } });
  scheduler.advance(25);
  await host.call("sessions.steer", { sessionId, text: "Also this" }, { commandId: "own-steer" });
  expect(entry(sessionId)?.row?.latestTurn?.lastUserInputAt).toBe(25);
  await host.call("sessions.cancel", { sessionId }, { commandId: "own-stop" });
  expect(entry(sessionId)?.row?.latestTurn).toMatchObject({ state: "stopped", startedAt: 0, endedAt: 25, stoppedBy: { kind: "user" }, provenance: { initiatedBy: { kind: "user" }, exchangeId: "own-turn" } });
  await expect(host.call("sessions.cancel", { sessionId }, { commandId: "stale-stop" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "stale_run" } });
});

// Defect: a message sent just as the turn ends is refused with `not_running` instead of starting the next turn.
it("starts the next turn with a user's steer once the turn it was meant for ended", async () => {
  const { host, scheduler } = fixture();
  const sessionId = "agent-intervention-user";
  await host.call("sessions.send", { sessionId, text: "User request" }, { commandId: "own-turn" });
  await host.call("sessions.cancel", { sessionId }, { commandId: "own-stop" });
  await host.call("sessions.steer", { sessionId, text: "One more thing" }, { commandId: "late-steer" });
  let value: HostSession | undefined;
  host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
  scheduler.advance(0);
  expect(value?.status).toBe("running");
  expect(value?.session.blocks.filter(block => block.role === "user").at(-1)).toMatchObject({ id: "late-steer", text: "One more thing" });
});

it("does not mutate a parent's initiator when the user steers into its running child", async () => {
  const { host, scheduler, entry } = fixture("agent-parent");
  scheduler.advance(10);
  await host.call("sessions.steer", { sessionId: "agent-test-writer", text: "A user steer" }, { commandId: "steer-task" });
  expect(entry("agent-test-writer")?.row?.latestTurn).toMatchObject({ lastUserInputAt: 10, provenance: { initiatedBy: { kind: "agent", sessionId: "agent-parent" } } });
});

it("does not retain net-zero setting changes, or carry them into a new turn", async () => {
  const { host, scheduler, entry } = fixture();
  const sessionId = "agent-intervention-user";
  const configure = (model: string) => host.call("sessions.configure", { sessionId, harness: "claude", model, modelSettings: {}, runtimeMode: "supervised" });
  scheduler.advance(10);
  await configure("changed-model");
  expect(entry(sessionId)?.row?.lastUserChange).toEqual({ at: 10, changes: [{ kind: "model", from: "claude:opus-5-5", to: "changed-model" }] });
  await configure("claude:opus-5-5");
  expect(entry(sessionId)?.row?.lastUserChange).toBeUndefined();
  await configure("changed-again");
  await host.call("sessions.send", { sessionId, text: "Next turn" });
  expect(entry(sessionId)?.row?.lastUserChange).toBeUndefined();
});

it("does not replace archive or deletion times with later saves or drop tombstone placement and mascot", async () => {
  const { host, scheduler, entry } = fixture();
  const sessionId = "agent-intervention-user", projectId = "project-notes";
  const createdAt = entry(sessionId)!.row!.createdAt;
  scheduler.advance(10);
  await host.call("sessions.update", { sessionId, projectId, archived: true, stopWorking: true });
  scheduler.advance(20);
  await host.call("sessions.update", { sessionId, projectId, title: "Archived child" });
  expect((await host.call("sessions.list", { projectId })).find(row => row.id === sessionId)).toMatchObject({ archived: true, archivedAt: 10 });
  await host.call("sessions.delete", { sessionId, projectId });
  expect(entry(sessionId)?.row).toBeUndefined();
  expect(entry(sessionId)?.tombstone).toMatchObject({ title: "Archived child", createdAt, mascot: "frog", harness: "claude", deletedAt: 30, deletedBy: { kind: "user" }, affected: 0 });
});

// Plan 2026-10-30-auto-archive, tasks 1.1 and 1.2. Defects: the mock still lists an archived child, a
// message leaves its session archived, archives what is below or above it, or a deleted archived
// child loses its tombstone.
it("an archived child leaves its parent's watch until it is restored, and a tombstone still marks its deletion", async () => {
  const { host, entry } = fixture("agent-parent");
  const projectId = "project-atlas", sessionId = "agent-docs-updater";
  expect(entry(sessionId)?.row).toBeDefined();
  await host.call("sessions.update", { sessionId, projectId, archived: true, stopWorking: true });
  expect(entry(sessionId)).toBeUndefined();
  await host.call("sessions.update", { sessionId, projectId, archived: false });
  expect(entry(sessionId)).toMatchObject({ relation: "child", reports: true, row: { title: expect.any(String) } });
  await host.call("sessions.update", { sessionId, projectId, archived: true, stopWorking: true });
  await host.call("sessions.delete", { sessionId, projectId });
  expect(entry(sessionId)?.tombstone).toBeDefined();
});

it("a cascade takes a grandchild off its parent's watch", async () => {
  const { host, entry } = fixture("agent-token-fixer");
  expect(entry("agent-fixture-builder")?.row).toBeDefined();
  await host.call("sessions.update", { sessionId: "agent-parent", projectId: "project-atlas", archived: true, stopWorking: true });
  expect(entry("agent-fixture-builder")).toBeUndefined();
});

it.each(["sessions.send", "sessions.queue", "sessions.editLastTurn"] as const)("%s brings back the addressed session alone", async method => {
  const { host, scheduler } = fixture("agent-parent");
  const projectId = "project-atlas", parent = "agent-token-fixer", below = "agent-fixture-builder";
  await host.call("sessions.update", { sessionId: "agent-parent", projectId, archived: true, stopWorking: true });
  const rows = async () => new Map((await host.call("sessions.list", { projectId })).map(row => [row.id, row]));
  expect((await rows()).get(parent)?.archived).toBe(true);
  const summaries: unknown[] = [];
  host.subscribe("sessions.list", { projectId }, { snapshot() {}, event: event => { if (event.kind === "upsert" && event.session.id === parent) summaries.push(event.session.archived); } });
  scheduler.advance(0);
  await host.call(method, { sessionId: parent, text: "One more thing" }, { commandId: "message" });
  scheduler.advance(0);
  const after = await rows();
  expect(after.get(parent)).toMatchObject({ archived: false });
  expect(after.get(parent)?.archivedAt).toBeUndefined();
  expect(after.get(below)?.archived).toBe(true);
  expect(after.get("agent-parent")?.archived).toBe(true);
  expect(summaries.at(-1)).toBe(false);
});

it("a held message brings its session back at the window's end, and a withdrawn one does not", async () => {
  const { host, scheduler } = fixture("agent-parent");
  const projectId = "project-atlas", sessionId = "agent-token-fixer";
  const archived = async () => (await host.call("sessions.list", { projectId })).find(row => row.id === sessionId)?.archived;
  await host.call("sessions.update", { sessionId, projectId, archived: true, stopWorking: true });
  await host.call("sessions.send", { sessionId, text: "Held", undoMs: 2500 }, { commandId: "withdrawn" });
  expect(await archived()).toBe(true);
  await host.call("sessions.undoSend", { sessionId, messageId: "withdrawn" });
  scheduler.advance(2500);
  expect(await archived()).toBe(true);
  await host.call("sessions.send", { sessionId, text: "Held", undoMs: 2500 }, { commandId: "kept" });
  expect(await archived()).toBe(true);
  scheduler.advance(2500);
  expect(await archived()).toBe(false);
});

it("a summary and an activity row carry who archived, and a restore clears it", async () => {
  const stamp: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize(ctx) {
    const row = ctx.slice("sessions").get("agent-docs-updater");
    if (row) Object.assign(row, { archived: true, archivedAt: 5, archivedBy: { kind: "daemon" } });
  } };
  domains.push(stamp);
  try {
    const scheduler = createManualScheduler();
    const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
    const projectId = "project-atlas", sessionId = "agent-docs-updater";
    const summary = async () => (await host.call("sessions.list", { projectId })).find(row => row.id === sessionId);
    let active: ActiveSessions = { sessions: [] };
    host.subscribe("agents.active", {}, { snapshot: list => { active = list; }, event: list => { active = list; } });
    scheduler.advance(0);
    expect(await summary()).toMatchObject({ archivedBy: { kind: "daemon" } });
    expect(active.sessions.find(item => item.id === sessionId)?.row).toMatchObject({ archived: true, archivedBy: { kind: "daemon" } });
    await host.call("sessions.update", { sessionId, projectId, archived: false });
    expect(await summary()).not.toHaveProperty("archivedBy");
  } finally { domains.pop(); }
});
