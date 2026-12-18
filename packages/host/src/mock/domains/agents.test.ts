import { expect, it } from "vitest";
import type { ActiveSessions, HostSession, HostSessionSummary, SessionsListEvent, WatchedSessions } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function agents(scenario: "agents" | "demo" = "agents") {
  const scheduler = createManualScheduler();
  return { scheduler, host: createMockHost({ scenario, scheduler, validate: createWireValidator() }) };
}
function watch(host: ReturnType<typeof agents>["host"], sessionId: string) {
  const lists: string[][] = [];
  const push = (list: WatchedSessions) => lists.push(list.sessions.map((entry) => `${entry.relation}:${entry.sessionId}`));
  const subscription = host.subscribe("agents.watching", { sessionId }, { snapshot: push, event: push });
  return { lists, subscription };
}

it("serves the agents scenario's tree: children first in start order, the grandchild under its parent, Operator's watched session", async () => {
  const { host, scheduler } = agents();
  const parent = watch(host, "agent-parent"), fixer = watch(host, "agent-token-fixer"), operator = watch(host, "agent-operator"), unknown = watch(host, "nobody");
  scheduler.advance(0);
  expect(parent.lists).toEqual([["child:agent-token-fixer", "child:agent-docs-updater", "child:agent-test-writer"]]);
  expect(fixer.lists).toEqual([["child:agent-fixture-builder"]]);
  expect(operator.lists).toEqual([["watched:session-rich"]]);
  expect(unknown.lists).toEqual([[]]);
  const rows = new Map((await host.call("sessions.list", { projectId: "project-atlas" })).map((row) => [row.id, row]));
  expect(rows.get("agent-parent")).toMatchObject({ status: "idle", needsInput: false });
  expect(rows.get("agent-parent")?.parentSessionId).toBeUndefined();
  expect(rows.get("agent-token-fixer")).toMatchObject({ parentSessionId: "agent-parent", attributes: { "module:agents": { mascot: "frog" } }, agentMode: "orchestrate", status: "idle" });
  expect(rows.get("agent-docs-updater")).toMatchObject({ parentSessionId: "agent-parent", status: "running", needsInput: true, attention: { kind: "approval" } });
  expect(rows.get("agent-test-writer")).toMatchObject({ parentSessionId: "agent-parent", status: "running", needsInput: false });
  expect(rows.get("agent-fixture-builder")).toMatchObject({ parentSessionId: "agent-token-fixer", needsInput: true, attention: { kind: "question", title: "Fixture format" } });
  const [operatorRow] = (await host.call("sessions.list", { projectId: "project-notes" })).filter((row) => row.id === "agent-operator");
  expect(operatorRow).toMatchObject({ agentMode: "operator" });
});

it("carries each watched session's row, and sends watches and activity again only when a row reads differently", async () => {
  const { host, scheduler } = agents();
  const lists: WatchedSessions[] = [], active: string[][] = [];
  host.subscribe("agents.watching", { sessionId: "agent-parent" }, { snapshot: (list) => lists.push(list), event: (list) => lists.push(list) });
  const push = (list: ActiveSessions) => active.push(list.sessions.map((entry) => `${entry.id}@${entry.revision}`));
  host.subscribe("agents.active", {}, { snapshot: push, event: push });
  scheduler.advance(0);
  expect(lists[0]!.sessions.find((entry) => entry.sessionId === "agent-docs-updater")?.row).toMatchObject({ projectId: "project-atlas", title: "Docs updater", status: "running", needsInput: true });
  expect(active).toHaveLength(1);
  // Marking a child seen saves a new revision that no row shows.
  await host.call("sessions.markSeen", { projectId: "project-atlas", sessionId: "agent-docs-updater" });
  scheduler.advance(0);
  expect(lists).toHaveLength(1);
  expect(active).toHaveLength(1);
  await host.call("sessions.update", { projectId: "project-atlas", sessionId: "agent-docs-updater", title: "Docs writer" });
  scheduler.advance(0);
  expect(lists.at(-1)!.sessions.find((entry) => entry.sessionId === "agent-docs-updater")?.row?.title).toBe("Docs writer");
  expect(active).toHaveLength(2);
});

// BE 7b5f9770. Defect: a watched agent holding the user's message reads idle until its turn starts.
it("marks a watched agent's row sending while the user's message to it waits out its Undo window", async () => {
  const { host, scheduler } = agents();
  const watched: WatchedSessions[] = [];
  host.subscribe("agents.watching", { sessionId: "agent-parent" }, { snapshot: (list) => watched.push(list), event: (list) => watched.push(list) });
  scheduler.advance(0);
  const row = () => watched.at(-1)!.sessions.find((entry) => entry.sessionId === "agent-token-fixer")?.row;
  expect(row()).not.toHaveProperty("sending");
  await host.call("sessions.send", { sessionId: "agent-token-fixer", text: "Also the docs", undoMs: 2500 }, { commandId: "held-to-agent" });
  scheduler.advance(0);
  expect(row()).toMatchObject({ status: "idle", sending: true });
  scheduler.advance(2500);
  expect(row()).toMatchObject({ status: "running" });
  expect(row()).not.toHaveProperty("sending");
});

// BE ee3858bf: a list, watched or active row carries its session's model settings and omits empty
// ones. Defects: one of the three rows dropping them, an empty map sent, or a settings change not
// reaching a watch.
it("carries each session's model settings on its list, watched and active rows, and none when it has none", async () => {
  const { host, scheduler } = agents();
  const watched: WatchedSessions[] = [], active: ActiveSessions[] = [];
  host.subscribe("agents.watching", { sessionId: "agent-parent" }, { snapshot: (list) => watched.push(list), event: (list) => watched.push(list) });
  host.subscribe("agents.active", {}, { snapshot: (list) => active.push(list), event: (list) => active.push(list) });
  scheduler.advance(0);
  const rows = new Map((await host.call("sessions.list", { projectId: "project-atlas" })).map((row) => [row.id, row]));
  const watchedRow = (id: string) => watched.at(-1)!.sessions.find((entry) => entry.sessionId === id)?.row;
  const activeRow = (id: string) => active.at(-1)!.sessions.find((entry) => entry.id === id)?.row;
  expect(rows.get("agent-token-fixer")?.modelSettings).toEqual({ effort: "high" });
  expect(watchedRow("agent-token-fixer")?.modelSettings).toEqual({ effort: "high" });
  expect(activeRow("agent-token-fixer")?.modelSettings).toEqual({ effort: "high" });
  expect(rows.get("agent-docs-updater")).not.toHaveProperty("modelSettings");
  expect(watchedRow("agent-docs-updater")).not.toHaveProperty("modelSettings");
  expect(activeRow("agent-docs-updater")).not.toHaveProperty("modelSettings");
  // Review M1: Stop all reads an agent's harness from its row.
  expect([watchedRow("agent-docs-updater")?.harness, activeRow("agent-docs-updater")?.harness]).toEqual(["pi", "pi"]);

  await host.call("sessions.configure", { sessionId: "agent-token-fixer", model: "claude:opus-5-5", modelSettings: { effort: "low" }, runtimeMode: "supervised" });
  scheduler.advance(0);
  expect(watchedRow("agent-token-fixer")?.modelSettings).toEqual({ effort: "low" });
  expect(activeRow("agent-token-fixer")?.modelSettings).toEqual({ effort: "low" });
});

it("sets a session's agent mode, returns its receipt and updates its list row", async () => {
  const { host, scheduler } = agents();
  const events: SessionsListEvent[] = [];
  host.subscribe("sessions.list", { projectId: "project-atlas" }, { snapshot() {}, event(event) { events.push(event); } });
  scheduler.advance(0);
  const receipt = await host.call("sessions.setAgentMode", { sessionId: "agent-parent", mode: "operator" });
  scheduler.advance(0);
  expect(receipt).toMatchObject({ sessionId: "agent-parent", agentMode: "operator", revision: 2 });
  expect(events.at(-1)).toMatchObject({ kind: "upsert", session: { id: "agent-parent", agentMode: "operator", revision: 2 } });
  await host.call("sessions.setAgentMode", { sessionId: "agent-parent", mode: "orchestrate" });
  const row = (await host.call("sessions.list", { projectId: "project-atlas" })).find((value) => value.id === "agent-parent");
  expect(row?.agentMode).toBe("orchestrate");
});

it("refuses agent access for a child and lets it be turned off", async () => {
  const { host } = agents();
  for (const mode of ["operator", "orchestrate"] as const)
    await expect(host.call("sessions.setAgentMode", { sessionId: "agent-token-fixer", mode })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "attached_session" } });
  await expect(host.call("sessions.setAgentMode", { sessionId: "agent-token-fixer", mode: "off" })).resolves.toMatchObject({ agentMode: "off" });
  await expect(host.call("sessions.setAgentMode", { sessionId: "nobody", mode: "off" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("creates a session in the agent mode it names, before its first turn, as a daemon advertising it does", async () => {
  const { host } = agents("demo");
  expect((await host.call("backend.describe", {})).capabilities).toContain("session-create-agent-mode-v1");
  const project = (await host.call("projects.list", {}))[0]!;
  const create = { projectId: project.id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" } as const;
  const { sessionId } = await host.call("sessions.create", { ...create, agentMode: "operator", initialMessage: { text: "Tidy every project" } });
  const row = (await host.call("sessions.list", { projectId: project.id })).find((value) => value.id === sessionId);
  expect(row).toMatchObject({ agentMode: "operator", status: "running" });
});

it("answers the waiting child's approval and the grandchild's question through their live turns", async () => {
  const { host, scheduler } = agents();
  await host.call("sessions.approve", { sessionId: "agent-docs-updater", runId: "run-agent-docs-updater", requestId: "agent-docs-updater/approval", decision: "allow" });
  await host.call("sessions.answer", { sessionId: "agent-fixture-builder", runId: "run-agent-fixture-builder", requestId: "agent-fixture-builder/question", reply: { kind: "answered", answers: { format: ["json"] } } });
  scheduler.advance(1000);
  const rows = new Map((await host.call("sessions.list", { projectId: "project-atlas" })).map((row): [string, HostSessionSummary] => [row.id, row]));
  expect(rows.get("agent-docs-updater")).toMatchObject({ status: "idle", needsInput: false, latestTurn: { state: "settled" } });
  expect(rows.get("agent-fixture-builder")).toMatchObject({ status: "idle", needsInput: false, latestTurn: { state: "settled" } });
  await expect(host.call("sessions.cancel", { sessionId: "agent-test-writer", runId: "run-agent-test-writer" })).resolves.toMatchObject({ sessionId: "agent-test-writer" });
});

it("keeps deleted children's tombstones in their watch order and removes the watch when its parent is deleted", async () => {
  const { host, scheduler } = agents();
  const parent = watch(host, "agent-parent"), fixer = watch(host, "agent-token-fixer");
  scheduler.advance(0);
  await host.call("sessions.delete", { sessionId: "agent-docs-updater", projectId: "project-atlas" });
  scheduler.advance(0);
  expect(parent.lists.at(-1)).toEqual(["child:agent-token-fixer", "child:agent-docs-updater", "child:agent-test-writer"]);
  await host.call("sessions.delete", { sessionId: "agent-token-fixer", projectId: "project-atlas" });
  scheduler.advance(0);
  expect(parent.lists.at(-1)).toEqual(["child:agent-token-fixer", "child:agent-docs-updater", "child:agent-test-writer"]);
  expect(fixer.lists.at(-1)).toEqual([]);
  const removed = (await host.call("sessions.list", { projectId: "project-atlas" })).find((row) => row.id === "agent-fixture-builder");
  expect(removed).toBeUndefined();
  await expect(host.call("sessions.setAgentMode", { sessionId: "agent-fixture-builder", mode: "orchestrate" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("keeps the demo scenario free of agents", async () => {
  const { host } = agents("demo");
  const rows = (await Promise.all(["project-minicode", "project-atlas", "project-notes"].map((projectId) => host.call("sessions.list", { projectId })))).flat();
  expect(rows).toHaveLength(11);
  expect(rows.filter((row) => row.id.startsWith("agent-") || row.parentSessionId || row.agentMode)).toEqual([]);
});

// Defect: the recorded review drifts from what the mock serves, or a second record of one session replaces the first.
it("serves the parent's own changes, both files, as its recorded review", async () => {
  const { host } = agents();
  const { review } = await import("../fixtures/agents/checkpoints");
  const cwd = review.files[0]!.path.replace(/\/README\.md$/, "");
  expect(await host.call("checkpoints.status", { sessionId: "agent-parent", cwd })).toEqual({ ...review, revision: expect.any(String) });
});

// Backend W1, W6, W16. Defects: the scenario's wake run or its waiting row missing from the wire,
// or the mock letting a client edit a turn the daemon refuses (`wake_not_editable`).
it("serves a wake run whose session still waits on background work, and refuses to edit it", async () => {
  const { host, scheduler } = agents();
  const rows = await host.call("sessions.list", { projectId: "project-atlas" });
  expect(rows.find((row) => row.id === "agent-wake")).toMatchObject({ status: "idle", backgroundTasks: 1 });
  expect(rows.find((row) => row.id === "agent-parent")?.backgroundTasks).toBeUndefined();
  let value: HostSession | undefined;
  host.subscribe("session", { sessionId: "agent-wake" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
  scheduler.advance(0);
  expect(value?.session.backgroundTasks).toEqual(["pnpm dev"]);
  expect(value?.session.blocks?.find((block) => block.id === "agent-wake-woke")).toMatchObject({ role: "user", wake: { reason: "background" } });
  await expect(host.call("sessions.editLastTurn", { sessionId: "agent-wake", text: "Again" }, { commandId: "edit-wake" }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "wake_not_editable" } });
});

// Backend D283. Defects: Stop all stopping only the session it names, missing a grandchild, or
// answering a tree with nothing left to stop.
it("stops every agent below a session with agents, and refuses once nothing in the tree runs", async () => {
  const { host, scheduler } = agents();
  await host.call("sessions.cancel", { sessionId: "agent-parent", agents: true }, { commandId: "stop-all" });
  scheduler.advance(0);
  const rows = new Map((await host.call("sessions.list", { projectId: "project-atlas" })).map((row): [string, HostSessionSummary] => [row.id, row]));
  for (const id of ["agent-docs-updater", "agent-test-writer", "agent-fixture-builder"])
    expect(rows.get(id), id).toMatchObject({ status: "idle", needsInput: false, latestTurn: { state: "stopped" } });
  expect(rows.get("agent-token-fixer")).toMatchObject({ status: "idle", latestTurn: { state: "settled" } });
  expect(rows.get("agent-wake")?.backgroundTasks).toBe(1);
  await expect(host.call("sessions.cancel", { sessionId: "agent-parent", agents: true }, { commandId: "stop-all-again" }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "stale_run" } });
});

// Backend W21, W24. Defects: Stop between turns needing a run id, leaving the waiting row behind,
// or answering a stop with nothing to stop; a harness switch silently ending the background work.
it("stops a waiting session's background work without a run id, and refuses a harness switch while it runs", async () => {
  const { host, scheduler } = agents();
  let value: HostSession | undefined;
  host.subscribe("session", { sessionId: "agent-wake" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event(sync) { if (sync.kind === "delta") value = sync.value; } });
  scheduler.advance(0);
  await expect(host.call("sessions.configure", { sessionId: "agent-wake", harness: "codex", model: "codex:gpt-5.4", runtimeMode: "supervised" }, { commandId: "switch" }))
    .rejects.toMatchObject({ wire: { code: "busy", reason: "background_work_running", message: "1 background task is running; this change restarts the agent. Stop them or wait." } });
  await host.call("sessions.cancel", { sessionId: "agent-wake" }, { commandId: "stop-wake" });
  scheduler.advance(0);
  expect(value?.session.backgroundTasks).toBeUndefined();
  expect((await host.call("sessions.list", { projectId: "project-atlas" })).find((row) => row.id === "agent-wake")?.backgroundTasks).toBeUndefined();
  await expect(host.call("sessions.cancel", { sessionId: "agent-wake" }, { commandId: "stop-again" }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "stale_run" } });
});
