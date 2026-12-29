import { expect, it } from "vitest";
import type { ClientDocument, FoldersState, HostSession, HostSessionSummary, KnownBlock, SessionSync, SessionsListEvent, SessionsListSnapshot } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { WORLD } from "../world";
import { sessionFixtures } from "../sessionFixtures";
import { chatForm, publishSession, sessionSummary } from "./sessions";
import { cursorRevision, decodeBase64 } from "../base64";
import { domains } from "../registry";
import type { MockContext, MockDomain } from "../state";

it("archive refuses oversized pages with the same limit as the daemon", async () => {
  const host = createMockHost({ scenario: "empty", scheduler: createManualScheduler() });
  await expect(host.call("sessions.archive", { limit: 501 })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: expect.stringMatching(/archive_sessions=500, asked for 501$/) } });
  expect(await host.call("sessions.archive", { limit: 500 })).toEqual({ sessions: [], total: 0 });
});

it("the agent parent's session snapshot and checkpoint method show the same changed files", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
  let parent: HostSession | undefined;
  const subscription = host.subscribe("session", { sessionId: "agent-parent", view: "chat" }, {
    snapshot(sync) { if (sync.kind === "snapshot") parent = sync.value; }, event() {},
  });
  scheduler.advance(0);
  if (!parent) throw new Error("The agent parent snapshot must arrive");
  const status = await host.call("checkpoints.status", { sessionId: "agent-parent", cwd: parent.session.cwd });
  const changes = (files: typeof status.files) => files.map(({ relative, additions, deletions }) => ({ relative, additions, deletions }));
  expect(status.files).toHaveLength(2);
  expect(changes(parent.checkpoint?.files ?? [])).toEqual(changes(status.files));
  subscription.close();
});

it.each(["demo", "stress", "empty"] as const)("%s projects, workspace and transcript share the fixture world", async (scenario) => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario, scheduler, validate: createWireValidator() });
  expect((await host.call("projects.list", {})).map((project) => project.id).sort()).toEqual(WORLD[scenario].map((project) => project.id).sort());
  const document = await host.call("client.document.get", { key: "workspace.snapshot.v1" });
  if (scenario === "empty") { expect(document.value).toBeNull(); return; }
  expect(document.value).toMatchObject({ projectCwd: WORLD[scenario][0].cwd, sessions: [{ backend: { sessionId: "session-rich", projectId: WORLD[scenario][0].id } }] });
  const rows = await host.call("sessions.list", { projectId: WORLD[scenario][0].id });
  expect(rows).toHaveLength(scenario === "stress" ? 200 : 4);
  let pins: string[] = [];
  host.subscribe("pins", { projectId: WORLD[scenario][0].id }, { snapshot(value) { pins = value.sessionIds; }, event() {} });
  scheduler.advance(0);
  expect(rows.some((row) => pins.includes(row.id))).toBe(true);
  expect(rows.some((row) => row.archived)).toBe(true);
  let sync: SessionSync | undefined, cursor = "";
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(value, next) { sync = value; cursor = next; }, event() {} });
  scheduler.advance(0);
  expect(sync?.kind).toBe("snapshot");
  if (sync?.kind !== "snapshot") throw new Error("Expected snapshot");
  expect(sync.value.session.blocks).toHaveLength(scenario === "stress" ? 400 : 17);
  expect(sync.value.session.blocks).not.toContainEqual(expect.objectContaining({ authRequired: true }));
  expect(cursorRevision(cursor, "session-rich")).toBe(sync.value.revision);
  if (scenario === "stress") expect(host.outbox).toMatchObject([{ state: "uncertain" }]);
});

it("the demo sign-in chat ends in a typed provider refusal", () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", workspace: "sign-in-refusal", scheduler, validate: createWireValidator() });
  let sync: SessionSync | undefined;
  const subscription = host.subscribe("session", { sessionId: "session-sign-in-refusal" }, { snapshot(value) { sync = value; }, event() {} });
  scheduler.advance(0);
  subscription.close();
  expect(sync).toMatchObject({
    kind: "snapshot", value: { status: "idle", session: { blocks: [
      { role: "user", turn: { state: "failed", error: "The provider refused this request." } },
      { role: "system", text: "The provider refused this request.", notice: "error", authRequired: true },
    ] } },
  });
});

it("a session change produces a delta and resumable cursor rather than a stale unchanged transcript", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const seen: SessionSync[] = [], cursors: string[] = [];
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(value, cursor) { seen.push(value); cursors.push(cursor); }, event(value, cursor) { seen.push(value); cursors.push(cursor); } });
  scheduler.advance(0);
  await host.call("sessions.update", { sessionId: "session-rich", projectId: WORLD.demo[0].id, title: "Renamed" });
  scheduler.advance(0);
  expect(seen[1]).toMatchObject({ kind: "delta", base: 1, value: { revision: 2, session: { title: "Renamed" } }, blocks: [] });
  let resumed: SessionSync | undefined;
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(value) { resumed = value; }, event() {} }, { cursor: cursors[0] });
  scheduler.advance(0); expect(resumed).toEqual(seen[1]);
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(value) { resumed = value; }, event() {} }, { cursor: cursors[1] });
  scheduler.advance(0); expect(resumed).toEqual({ kind: "unchanged", revision: 2 });
  await expect(host.call("projects.open", { cwd: "relative" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "path_not_absolute" } });
});

it("folder assignment moves membership, prunes emptied folders and isolates projects", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id, states: FoldersState[] = [];
  host.subscribe("folders", { projectId }, { snapshot: (value) => states.push(value), event: (value) => states.push(value) });
  scheduler.advance(0);
  await host.call("folders.assign", { projectId, sessionId: "session-rich", folderId: "folder-review", sort: 0 });
  scheduler.advance(0);
  expect(states.at(-1)?.folders?.find((folder) => folder.id === "folder-active")?.sessionIds).toEqual(["session-3"]);
  expect(states.at(-1)?.folders?.find((folder) => folder.id === "folder-review")?.sessionIds?.[0]).toBe("session-rich");
  await host.call("folders.assign", { projectId, sessionId: "session-3", folderId: null });
  scheduler.advance(0); expect(states.at(-1)?.folders?.map((folder) => folder.id)).toEqual(["folder-review"]);
  const revision = states.at(-1)!.revision;
  await expect(host.call("folders.upsert", { folder: { id: "bad", projectId, name: "Bad", sort: 0, collapsed: false, sessionIds: ["session-1"] } })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "session_in_other_project" } });
  scheduler.advance(0); expect(states.at(-1)!.revision).toBe(revision);
});

it("named document tabs and entry updates survive reconnect; null removes an entry", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", workspace: "files-editor", scheduler, validate: createWireValidator() });
  const doc = await host.call("client.document.get", { key: "workspace.snapshot.v1" });
  expect(doc.value).toMatchObject({ activeTabId: "deck-file", tabs: [{ focusedId: "session-rich" }, { editorPanes: [{ files: [{ path: `${WORLD.demo[0].cwd}/src/main.ts` }] }] }] });
  const seen: ClientDocument[] = [];
  host.subscribe("client.document", { key: "entries" }, { snapshot: (value) => seen.push(value), event: (value) => seen.push(value) });
  scheduler.advance(0);
  await host.call("client.document.update", { key: "entries", entry: "a", value: 3 });
  await host.call("client.document.update", { key: "entries", entry: "b", value: 4 });
  await host.call("client.document.update", { key: "entries", entry: "a", value: null });
  scheduler.advance(0); expect(seen.at(-1)?.value).toEqual({ b: 4 });
  host.simulateReconnect(); scheduler.advance(0); expect(seen.at(-1)?.value).toEqual({ b: 4 });
  expect(() => createMockHost({ scenario: "demo", workspace: "missing", scheduler })).toThrow("Unknown workspace missing");
});

it("blob reads preserve bytes and offsets, and refuse the daemon's read limit visibly", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate: createWireValidator() });
  const first = await host.call("blobs.read", { id: "00000000-0000-4000-8000-000000000001", offset: 0, length: 4 });
  expect(first.offset).toBe(3); expect(decodeBase64(first.data)).toEqual([137, 80, 78]);
  const next = await host.call("blobs.read", { id: "00000000-0000-4000-8000-000000000001", offset: first.offset });
  expect(next.offset).toBe(next.size);
  await expect(host.call("blobs.read", { id: "00000000-0000-4000-8000-000000000001", offset: 0, length: 524287 })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "blob_read_bytes", max: 524286, actual: 524287 } } });
  await expect(host.call("blobs.read", { id: "00000000-0000-4000-8000-000000000001", offset: next.size + 1 })).rejects.toMatchObject({ wire: { code: "bad_request" } });
});

function listed(host: ReturnType<typeof createMockHost>, projectId: string) {
  const events: SessionsListEvent[] = [];
  host.subscribe("sessions.list", { projectId }, { snapshot() {}, event: (event) => events.push(event) });
  return events;
}
function upserts(events: SessionsListEvent[], sessionId: string): HostSessionSummary[] {
  return events.flatMap((event) => event.kind === "upsert" && event.session.id === sessionId ? [event.session] : []);
}

it("list snapshots, upserts and removals share a project cursor and resume unchanged only with opt-in", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id;
  const cursors: string[] = [];
  const sub = host.subscribe("sessions.list", { projectId, acceptUnchanged: true }, {
    snapshot: (_value, cursor) => cursors.push(cursor), event: (_event, cursor) => cursors.push(cursor),
  });
  scheduler.advance(0);
  const reopen = (cursor: string, acceptUnchanged?: boolean) => {
    let result: { value: SessionsListSnapshot; cursor: string } | undefined;
    const next = host.subscribe("sessions.list", { projectId, ...(acceptUnchanged === undefined ? {} : { acceptUnchanged }) }, {
      snapshot: (value, cursor) => { result = { value, cursor }; }, event() {},
    }, { cursor });
    scheduler.advance(0); next.close();
    return result!;
  };
  expect(reopen(cursors[0], true)).toEqual({ value: { kind: "unchanged" }, cursor: cursors[0] });
  expect(Array.isArray(reopen(cursors[0]).value)).toBe(true);
  await host.call("sessions.update", { projectId, sessionId: "session-rich", title: "First change" });
  scheduler.advance(0);
  const afterUpsert = cursors.at(-1)!;
  expect(afterUpsert).not.toBe(cursors[0]);
  expect(reopen(afterUpsert, true)).toEqual({ value: { kind: "unchanged" }, cursor: afterUpsert });
  expect(Array.isArray(reopen(cursors[0], true).value)).toBe(true);
  await host.call("sessions.update", { projectId, sessionId: "session-3", title: "Second change" });
  scheduler.advance(0);
  expect(cursors.at(-1)).not.toBe(afterUpsert);
  expect(Array.isArray(reopen(afterUpsert, true).value)).toBe(true);
  await host.call("sessions.delete", { projectId, sessionId: "session-3" });
  scheduler.advance(0);
  const afterRemove = cursors.at(-1)!;
  expect(reopen(afterRemove, true)).toEqual({ value: { kind: "unchanged" }, cursor: afterRemove });
  const full = reopen(afterRemove).value;
  expect(Array.isArray(full) && full.some(row => row.id === "session-3")).toBe(false);
  await host.call("sessions.create", { projectId: WORLD.demo[1].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" });
  expect(reopen(afterRemove, true)).toEqual({ value: { kind: "unchanged" }, cursor: afterRemove });
  sub.close();
});

// The daemon records a turn for every sent message, and clients hide rows without one (ios-redesign
// D62). Defect: fixtures without turns leave the phone's demo and stress homes empty.
it.each(["demo", "stress"] as const)("%s summaries carry a latest turn for every session with a sent message", (scenario) => {
  const sessions = sessionFixtures(scenario);
  const sent = sessions.filter((value) => value.session.blocks?.some((block) => "role" in block && block.role === "user")).map((value) => value.session.id);
  expect(sessions.map(value => sessionSummary(value)).filter((row) => row.latestTurn).map((row) => row.id)).toEqual(sent);
  expect(sent.length).toBe(scenario === "stress" ? 200 : 12);
});

it("steering keeps the running turn in list reads and topic upserts, including its later settlement", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = "project-minicode", sessionId = "session-3", events = listed(host, projectId);
  scheduler.advance(0);
  await host.call("sessions.send", { sessionId, text: "Build it" });
  const row = async () => (await host.call("sessions.list", { projectId })).find(item => item.id === sessionId)!;
  const runId = (await row()).latestTurn!.runId;
  await host.call("sessions.steer", { sessionId, text: "Keep it small" });
  scheduler.advance(0);
  expect((await row()).latestTurn).toMatchObject({ runId, state: "running" });
  expect(upserts(events, sessionId).at(-1)?.latestTurn).toMatchObject({ runId, state: "running" });
  await host.call("sessions.cancel", { sessionId, runId });
  scheduler.advance(0);
  expect((await row()).latestTurn).toMatchObject({ runId, state: "stopped" });
  expect(upserts(events, sessionId).at(-1)?.latestTurn).toMatchObject({ runId, state: "stopped" });
});

it("sessions.markSeen stores the mock clock, emits a list upsert, keeps updatedAt and refuses foreign sessions", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id, events = listed(host, projectId);
  scheduler.advance(0);
  const before = (await host.call("sessions.list", { projectId })).find((row) => row.id === "session-rich")!;
  expect(before.seenAt).toBeUndefined();
  scheduler.advance(5000);
  const { seenAt } = await host.call("sessions.markSeen", { projectId, sessionId: "session-rich" });
  expect(seenAt).toBe(scheduler.now());
  scheduler.advance(0);
  const [upsert] = upserts(events, "session-rich");
  expect(upsert).toMatchObject({ seenAt, revision: before.revision + 1, createdAt: before.createdAt, updatedAt: before.updatedAt });
  expect((await host.call("sessions.list", { projectId })).find((row) => row.id === "session-rich")).toMatchObject({ seenAt, updatedAt: before.updatedAt });
  await expect(host.call("sessions.markSeen", { projectId, sessionId: "missing" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "session_not_found" } });
  await expect(host.call("sessions.markSeen", { projectId: WORLD.demo[1].id, sessionId: "session-rich" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "session_in_other_project" } });
});

it("a change made before a new subscription's handler runs arrives inside its snapshot, never as an earlier event", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id;
  const before = (await host.call("sessions.list", { projectId })).find((row) => row.id === "session-rich")!;
  const received: string[] = [];
  host.subscribe("session", { sessionId: "session-rich" }, {
    snapshot(sync) { received.push(sync.kind === "snapshot" ? `snapshot ${sync.value.revision}` : sync.kind); },
    event(sync) { received.push(`event ${sync.kind}`); },
  });
  await host.call("sessions.markSeen", { projectId, sessionId: "session-rich" });
  scheduler.advance(0);
  expect(received).toEqual([`snapshot ${before.revision + 1}`]);
});

it("a session row carries attention while an approval or question waits, and drops it once decided", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id, events = listed(host, projectId);
  const { sessionId } = await host.call("sessions.create", { projectId, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" }, { commandId: "create" });
  await host.call("sessions.send", { sessionId, text: "question please" }, { commandId: "prompt" });
  scheduler.advance(360);
  const rows = () => upserts(events, sessionId);
  expect(rows().at(-1)).toMatchObject({ needsInput: true, attention: { kind: "approval", title: "Update src/main.ts" } });
  const summary = async () => (await host.call("sessions.list", { projectId })).find((row) => row.id === sessionId)!;
  const approval = (await summary());
  await host.call("sessions.approve", { sessionId, runId: approval.runId!, requestId: `${approval.runId}/approval`, decision: "allow" });
  scheduler.advance(120);
  expect(rows().at(-1)).toMatchObject({ needsInput: true, attention: { kind: "question", title: "Choose the next step" } });
  await host.call("sessions.answer", { sessionId, runId: approval.runId!, requestId: `${approval.runId}/question`, reply: { kind: "skipped" } });
  scheduler.advance(0);
  expect((await summary()).needsInput).toBe(false);
  expect(rows().at(-1)!.attention).toBeUndefined();
});

it("attention titles follow the backend rule: trimmed, question title else header else prompt, cut to 200 characters", async () => {
  const scheduler = createManualScheduler();
  let ctx!: MockContext;
  const capture: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize: (context) => { ctx = context; } };
  domains.push(capture);
  let host!: ReturnType<typeof createMockHost>;
  try { host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }); } finally { domains.pop(); }
  const projectId = WORLD.demo[0].id;
  const { sessionId } = await host.call("sessions.create", { projectId, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" }, { commandId: "create" });
  await host.call("sessions.send", { sessionId, text: "hello" }, { commandId: "prompt" });
  scheduler.advance(0);
  const value = ctx.slice("sessions").get(sessionId)!.session;
  const attention = async () => (await host.call("sessions.list", { projectId })).find((row) => row.id === sessionId)!.attention;
  const question = (title: string | undefined, header: string | undefined, prompt: string) => ({ requestId: "q", title, questions: [{ id: "a", header, prompt, multiSelect: false, allowCustom: false, options: [] }] });
  value.pendingQuestion = question("  ", "Header", "Prompt?");
  expect(await attention()).toEqual({ kind: "question", title: "Header" });
  value.pendingQuestion = question(undefined, undefined, " Prompt? ");
  expect(await attention()).toEqual({ kind: "question", title: "Prompt?" });
  value.pendingQuestion = question("x".repeat(201), undefined, "p");
  expect((await attention())!.title).toBe(`${"x".repeat(199)}…`);
  value.pendingQuestion = question("y".repeat(200), undefined, "p");
  expect((await attention())!.title).toBe("y".repeat(200));
  value.pendingQuestion = undefined;
  expect(await attention()).toBeUndefined();
});

it("a session row carries the branch of its worktree", async () => {
  const scheduler = createManualScheduler();
  let ctx!: MockContext;
  const capture: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize: (context) => { ctx = context; } };
  domains.push(capture);
  let host!: ReturnType<typeof createMockHost>;
  try { host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }); } finally { domains.pop(); }
  const projectId = WORLD.demo[0].id, row = async () => (await host.call("sessions.list", { projectId })).find((item) => item.id === "session-rich")!;
  expect((await row()).branch).toBeUndefined();
  ctx.slice("sessions").get("session-rich")!.session.branch = "mc/feature";
  expect((await row()).branch).toBe("mc/feature");
});

/** The demo daemon with its context, so a test can save a session the way a turn does. */
function chatViewWorld() {
  const scheduler = createManualScheduler();
  let ctx!: MockContext;
  const capture: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize: (context) => { ctx = context; } };
  domains.push(capture);
  let host!: ReturnType<typeof createMockHost>;
  try { host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }); } finally { domains.pop(); }
  const save = (edit: (blocks: KnownBlock[], session: HostSession) => void) => {
    const next = structuredClone(ctx.slice("sessions").get("session-rich")!);
    edit(next.session.blocks as KnownBlock[], next);
    next.revision++; next.updatedAt++;
    publishSession(ctx, next);
    scheduler.advance(0);
  };
  const subscribe = (view: "chat" | "full" | undefined, cursor?: string) => {
    const seen: { sync: SessionSync; cursor: string }[] = [];
    const record = (sync: SessionSync, next: string) => { seen.push({ sync, cursor: next }); };
    host.subscribe("session", { sessionId: "session-rich", ...(view ? { view } : {}) }, { snapshot: record, event: record }, cursor ? { cursor } : {});
    scheduler.advance(0);
    return seen;
  };
  return { host, scheduler, save, subscribe };
}
const tool = (blocks: KnownBlock[], id: string) => blocks.find((block): block is Extract<KnownBlock, { role: "tool" }> => block.id === id && block.role === "tool")!;

// L1 (backend 7dbc4352). Defects: the chat view carries tool output, or drops what the chat reads
// (an approval's text, reasoning, previews' kind and path), or the capability is not advertised.
it("the chat view leaves out tool output and nothing else, and is advertised", async () => {
  const { host, scheduler, save, subscribe } = chatViewWorld();
  scheduler.advance(0);
  if (host.status.kind !== "open") throw new Error("Expected the mock open");
  expect(host.status.welcome.capabilities).toContain("session-chat-view-v1");
  expect((await host.call("backend.describe", {})).capabilities).toContain("session-chat-view-v1");
  save(blocks => { tool(blocks, "read").detail = "file contents"; tool(blocks, "edit").detail = "npm test"; });
  const [chat] = subscribe("chat"), [full] = subscribe(undefined);
  if (chat!.sync.kind !== "snapshot" || full!.sync.kind !== "snapshot") throw new Error("Expected snapshots");
  const shown = chat.sync.value.session.blocks as KnownBlock[], whole = full.sync.value.session.blocks as KnownBlock[];
  expect(tool(whole, "read")).toMatchObject({ detail: "file contents", preview: { lines: [expect.anything()] } });
  expect(tool(whole, "execute").preview?.output).toBe("All checks passed.");
  expect(tool(shown, "read").detail).toBeUndefined();
  expect(tool(shown, "read").preview).toEqual({ kind: "read", path: tool(whole, "read").preview!.path });
  expect(tool(shown, "execute").preview).toEqual({ kind: "shell" });
  expect(tool(shown, "edit").detail).toBe("npm test");
  expect(shown.find(block => block.role === "reasoning")).toEqual(whole.find(block => block.role === "reasoning"));
  expect(chat.sync.value).toEqual(chatForm(full.sync.value));
  const ended: string[] = [];
  host.subscribe("session", { sessionId: "session-rich", view: "outline" as never }, { snapshot() {}, event() {}, end: reason => { ended.push(reason); } });
  scheduler.advance(0); scheduler.advance(0);
  expect(ended).toEqual(["not_found"]);
});

// Defects: a save that changes only tool output reaches the chat view (the daemon sends nothing),
// or the next visible change is a delta from a revision the chat subscriber never had.
it("a save that changes only tool output reaches only the full view", () => {
  const { save, subscribe } = chatViewWorld();
  const chat = subscribe("chat"), full = subscribe("full");
  const base = chat[0]!.sync.kind === "snapshot" ? chat[0]!.sync.value.revision : -1;
  save(blocks => { tool(blocks, "execute").preview!.output = "Still running"; tool(blocks, "read").detail = "more output"; });
  expect(full).toHaveLength(2);
  expect(full[1]!.sync).toMatchObject({ kind: "delta", base, blocks: [{ id: "read" }, { id: "execute" }] });
  expect(chat).toHaveLength(1);
  save((_blocks, session) => { session.session.title = "Renamed"; });
  expect(chat).toHaveLength(2);
  expect(chat[1]!.sync).toMatchObject({ kind: "delta", base, value: { revision: base + 2, session: { title: "Renamed" } }, blocks: [] });
  const [resumed] = subscribe("chat", chat[1]!.cursor);
  expect(resumed!.sync).toEqual({ kind: "unchanged", revision: base + 2 });
});

// Mirrors the daemon's `turns.rs::running_subagents`. Defects: an earlier turn's, a finished or an
// approval-gated run counts, a shell counts, or a stopped session keeps counting.
it("a working session's row counts the latest turn's open subagent calls", () => {
  const base = sessionFixtures("demo")[0];
  const tool = (id: string, kind: string, title: string, status: string, extra: Partial<KnownBlock> = {}) =>
    ({ id, role: "tool", kind, title, status, ...extra }) as KnownBlock;
  const blocks = [
    { id: "u1", role: "user", text: "go", startedAt: 1 },
    tool("old", "task", "Task: old", "in_progress"),
    { id: "u2", role: "user", text: "again", startedAt: 2 },
    tool("a", "task", "Task: audit", "in_progress"),
    tool("b", "other", "Agent: scout", "pending"),
    tool("done", "subagent", "Subagent", "completed"),
    tool("sh", "execute", "npm test", "in_progress"),
    tool("w", "task", "Task: wait", "pending", { approval: { requestId: "1" } } as Partial<KnownBlock>),
  ] as KnownBlock[];
  const value = (status: HostSession["status"], backgroundTasks?: string[]): HostSession =>
    ({ ...base, status, session: { ...base.session, blocks, backgroundTasks } });
  expect(sessionSummary(value("running")).runningSubagents).toBe(2);
  expect(sessionSummary(value("idle")).runningSubagents).toBeUndefined();
  expect(sessionSummary(value("idle", ["Task: audit"])).runningSubagents).toBe(2);
  // Backend D278. Defect: the row loses how many of its background tasks are the agent's subagents.
  const backgrounded = (agents: number) => ({ ...value("idle", ["Review", "npm test"]), session: { ...value("idle", ["Review", "npm test"]).session, backgroundAgents: agents } });
  expect(sessionSummary(backgrounded(1))).toMatchObject({ backgroundTasks: 2, backgroundAgents: 1 });
  expect(sessionSummary(backgrounded(5)).backgroundAgents).toBe(2);
  expect(sessionSummary(backgrounded(0)).backgroundAgents).toBeUndefined();
});

it("runningSubagents counts distinct running native agents, excludes waits, avoids double counting source calls, and preserves unlinked tools", () => {
  const base = sessionFixtures("demo")[0];
  const native = (id: string, patch: Partial<NonNullable<HostSession["session"]["nativeAgents"]>[number]> = {}): NonNullable<HostSession["session"]["nativeAgents"]>[number] => ({
    id,
    name: `Agent ${id}`,
    sourceCallIds: ["call-1"],
    profile: "stop_only",
    availability: "addressable",
    execution: { id: `exec-${id}`, state: "running", startedAt: 10 },
    ...patch,
  });
  const make = (status: HostSession["status"], nativeAgents: NonNullable<HostSession["session"]["nativeAgents"]>, extraBlocks: KnownBlock[] = []): HostSession => ({
    ...base,
    status,
    session: {
      ...base.session,
      blocks: [
        { id: "u1", role: "user", text: "Fan out", startedAt: 5 },
        { id: "t1", role: "tool", callId: "call-1", kind: "agent", title: "Spawn", status: "in_progress" },
        ...extraBlocks,
      ],
      nativeAgents,
    },
  });

  expect(sessionSummary(make("running", [native("na-1"), native("na-2")])).runningSubagents).toBe(2);
  expect(sessionSummary(make("idle", [native("na-1"), native("na-2")])).runningSubagents).toBe(2);
  expect(sessionSummary(make("running", [
    native("na-1"),
    native("na-2", { interactions: [{ requestId: "req-1", executionId: "exec-na-2", kind: "approval", title: "Approve" }] }),
  ])).runningSubagents).toBe(1);
  expect(sessionSummary(make("running", [
    native("na-1", { execution: { id: "exec-1", state: "waiting" } }),
  ])).runningSubagents).toBeUndefined();
  expect(sessionSummary(make("running", [
    native("na-1", { availability: "process_gone" }),
  ])).runningSubagents).toBeUndefined();
  expect(sessionSummary(make("running", [
    native("na-1", { execution: { id: "exec-1", state: "settled" } }),
  ])).runningSubagents).toBeUndefined();
  expect(sessionSummary(make("running", [
    native("na-1"),
  ], [
    { id: "t2", role: "tool", callId: "call-2", kind: "task", title: "Task: audit", status: "in_progress" },
  ])).runningSubagents).toBe(2);
  expect(sessionSummary(make("idle", [
    native("na-detached", { sourceCallIds: [] }),
  ])).runningSubagents).toBe(1);
});

// Backend c0aed739: a session cursor is base64url of `[2,"<sessionId>",<revision>]`. Defects: the
// mock hands out the unversioned cursor, or resumes an unversioned, other-version or malformed one
// with `unchanged` or a delta instead of a snapshot, or stops resuming its own cursors.
it("session cursors carry version 2, and an older or malformed cursor gets a snapshot in both views", () => {
  const { save, subscribe } = chatViewWorld();
  const v2r1 = "WzIsInNlc3Npb24tcmljaCIsMV0", v2r2 = "WzIsInNlc3Npb24tcmljaCIsMl0"; // [2,"session-rich",1], [2,"session-rich",2]
  const unversioned = "WyJzZXNzaW9uLXJpY2giLDFd"; // ["session-rich",1]
  const stale = { unversioned, v1: "WzEsInNlc3Npb24tcmljaCIsMV0", v3: "WzMsInNlc3Npb24tcmljaCIsMV0", other: "WzIsIm90aGVyIiwxXQ", negative: "WzIsInNlc3Npb24tcmljaCIsLTFd", garbage: "not a cursor" };
  const kinds = (view: "full" | "chat") => Object.fromEntries(Object.entries(stale).map(([name, cursor]) => [name, subscribe(view, cursor)[0]!.sync.kind]));
  const snapshots = Object.fromEntries(Object.keys(stale).map((name) => [name, "snapshot"]));
  const seen = (view: "full" | "chat") => ({ issued: subscribe(view)[0]!.cursor, unchanged: kinds(view) });
  const before = { full: seen("full"), chat: seen("chat") };
  save((_blocks, session) => { session.session.title = "Renamed"; });
  const after = (view: "full" | "chat") => {
    const resumed = subscribe(view, v2r1)[0]!;
    return { changed: kinds(view), resumed: { kind: resumed.sync.kind, base: resumed.sync.kind === "delta" ? resumed.sync.base : undefined, cursor: resumed.cursor }, again: subscribe(view, resumed.cursor)[0]!.sync };
  };
  const expected = (view: "full" | "chat") => ({ ...before[view], changed: snapshots, resumed: { kind: "delta", base: 1, cursor: v2r2 }, again: { kind: "unchanged", revision: 2 } });
  expect({ full: { ...before.full, ...after("full") }, chat: { ...before.chat, ...after("chat") } }).toEqual({
    full: { ...expected("full"), issued: v2r1, unchanged: snapshots },
    chat: { ...expected("chat"), issued: v2r1, unchanged: snapshots },
  });
});
