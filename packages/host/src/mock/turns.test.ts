import { afterEach, expect, it, vi } from "vitest";
import { isKnownBlock, type HostSession, type SessionSync } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "./index";
import * as fixtures from "./sessionFixtures";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

afterEach(() => vi.restoreAllMocks());

it("resumes a recovered edit directly without submitting Continue first", async () => {
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].status = "idle"; rows[0].session.busy = false;
    rows[0].session.queueStatus = "paused"; rows[0].session.queuePause = "edit";
    rows[0].session.queuedMessages = [{ id: "recovered-edit", text: "The edited prompt" }];
    return rows;
  });
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler });
  scheduler.advance(0);
  await host.call("sessions.queue.resume", { sessionId: "session-rich" }, { commandId: "resume" });
  let value!: HostSession;
  const sub = host.subscribe("session", { sessionId: "session-rich" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
  scheduler.advance(0);
  expect(value.session.blocks?.filter(isKnownBlock).filter(block => block.role === "user").at(-1)).toMatchObject({ id: "recovered-edit", text: "The edited prompt" });
  expect(value.session.queuedMessages).toEqual([]);
  expect(value.session.queuePause).toBeUndefined();
  sub.close();
});

async function fixture(text = "Make a focused change") {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const created = await host.call("sessions.create", { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" }, { commandId: "create" });
  let value!: HostSession;
  const updates: SessionSync[] = [];
  host.subscribe("session", { sessionId: created.sessionId }, {
    snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; },
    event(sync) {
      updates.push(sync);
      if (sync.kind !== "delta") throw new Error("Expected dense deltas");
      const known = new Map((value.session.blocks ?? []).map((block) => [block.id, block]));
      for (const block of sync.blocks) known.set(block.id, block);
      value = { ...sync.value, session: { ...sync.value.session, blocks: (sync.blockIds ?? value.session.blocks!.map((block) => block.id)).map((id) => known.get(id)!) } };
    },
  });
  scheduler.advance(0);
  await host.call("sessions.send", { sessionId: created.sessionId, text }, { commandId: "prompt" });
  scheduler.advance(0);
  return { host, scheduler, updates, value: () => value, id: created.sessionId };
}
function approval(value: HostSession) {
  const block = value.session.blocks?.filter(isKnownBlock).find((block) => block.role === "tool" && block.approval && !block.approval.decided);
  if (!block || block.role !== "tool" || !block.approval) throw new Error("Expected pending edit approval");
  return { sessionId: value.session.id, runId: value.runId!, requestId: block.approval.requestId, decision: "allow" as const };
}

it("Send streams dense ordered revisions and waits for the user's edit approval", async () => {
  const f = await fixture();
  f.scheduler.advance(360);
  expect(f.value().session.blocks?.map((block) => block.role)).toEqual(["user", "reasoning", "tool", "tool"]);
  expect(f.value().session.blocks?.[0]).toMatchObject({ id: "prompt", turn: { state: "running" } });
  const gate = approval(f.value()), revision = f.value().revision;
  f.scheduler.advance(1200); expect(f.value().revision).toBe(revision);
  await f.host.call("sessions.approve", gate); f.scheduler.advance(0);
  await expect(f.host.call("sessions.approve", gate)).rejects.toMatchObject({ wire: { code: "conflict", reason: "already_resolved" } });
  f.scheduler.advance(360);
  expect(f.value()).toMatchObject({ status: "idle", session: { busy: false, blocks: [{ turn: { state: "settled" } }, {}, {}, {}, { role: "assistant", text: "The focused change is complete.", streaming: false }] } });
  expect(f.updates.map((sync) => sync.kind === "delta" ? sync.value.revision : -1)).toEqual([2, 3, 4, 5, 6, 7, 8, 9]);
  for (const update of f.updates) if (update.kind === "delta") expect(update.value.revision).toBe(update.base + 1);
});

it("Stop pauses queued follow-ups, refuses stale runs and releases the Git checkout lock", async () => {
  const f = await fixture();
  await expect(f.host.call("sessions.send", { sessionId: f.id, text: "Another turn" })).rejects.toMatchObject({ wire: { code: "busy", reason: "session_running" } });
  await expect(f.host.call("git.checkout", { cwd: WORLD.demo[0].cwd, name: "ui/sidebar-polish" })).rejects.toMatchObject({ wire: { code: "busy", reason: "sessions_running", message: `“${f.value().session.title}” is running a turn in this checkout; stop it or wait for it first` } });
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Follow up" }, { commandId: "queued" });
  await expect(f.host.call("sessions.cancel", { sessionId: f.id, runId: "stale" })).rejects.toMatchObject({ wire: { reason: "stale_run" } });
  await f.host.call("sessions.cancel", { sessionId: f.id, runId: f.value().runId! }); f.scheduler.advance(2400);
  expect(f.value()).toMatchObject({ status: "idle", session: { queueStatus: "paused", queuedMessages: [{ id: "queued" }], blocks: [{ turn: { state: "stopped" } }, { notice: "interrupt" }] } });
  await expect(f.host.call("git.checkout", { cwd: WORLD.demo[0].cwd, name: "ui/sidebar-polish" })).resolves.toEqual({ branch: "ui/sidebar-polish" });
});

// Defects: the mock's compaction block lacks the daemon's `compaction` marker, or a sent `/compact`
// text gains one.
it("Compact marks its block with the user's origin and a sent /compact text stays a message", async () => {
  const f = await fixture();
  await f.host.call("sessions.cancel", { sessionId: f.id, runId: f.value().runId! }); f.scheduler.advance(2400);
  await f.host.call("sessions.compact", { sessionId: f.id }, { commandId: "compact" }); f.scheduler.advance(0);
  expect(f.value().session.blocks?.find((block) => block.id === "compact")).toMatchObject({ text: "/compact", compaction: { origin: "user" }, turn: { state: "running" } });
  const sent = await fixture("/compact");
  expect(sent.value().session.blocks?.[0]).toMatchObject({ id: "prompt", text: "/compact" });
  expect(sent.value().session.blocks?.[0]).not.toHaveProperty("compaction");
});

it("A queued message starts after settlement, in original command-ID order", async () => {
  const f = await fixture();
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Second" }, { commandId: "second" });
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Third" }, { commandId: "third" });
  f.scheduler.advance(360); await f.host.call("sessions.approve", approval(f.value())); f.scheduler.advance(360);
  expect(f.value().status).toBe("running");
  expect(f.value().session.blocks?.filter(isKnownBlock).filter((block) => block.role === "user").map((block) => block.id)).toEqual(["prompt", "second"]);
  expect(f.value().session.queuedMessages?.map((entry) => entry.id)).toEqual(["third"]);
});

// Plan 2026-10-30-auto-archive, What unarchives. Defect: a queue drain restores what the user archived after queueing.
it("An archive of a working session refuses until the stop is approved, and its queue stays", async () => {
  const f = await fixture();
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Second" }, { commandId: "second" });
  const params = { projectId: WORLD.demo[0].id, sessionId: f.id, archived: true };
  await expect(f.host.call("sessions.update", params)).rejects.toMatchObject({ wire: { reason: "session_working" } });
  expect(f.value().archived).toBeFalsy();
  await f.host.call("sessions.update", { ...params, stopWorking: true });
  f.scheduler.advance(360);
  expect(f.value()).toMatchObject({ archived: true, status: "idle", session: { queueStatus: "paused" } });
  expect(f.value().session.queuedMessages).toHaveLength(1);
});

// Backend D274. Defects: Force steer pauses the queue like a Stop, so nothing is sent; sends a
// message other than the forced one first; or keeps the forced message's hold.
it("Force steer stops the turn and sends the forced message next, ahead of the rest", async () => {
  const f = await fixture();
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Second" }, { commandId: "second" });
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Third" }, { commandId: "third" });
  await f.host.call("sessions.queue.hold", { sessionId: f.id, queueId: "third" });
  await f.host.call("sessions.queue.forceSteer", { sessionId: f.id, queueId: "third" }); f.scheduler.advance(0);
  const users = f.value().session.blocks?.filter(isKnownBlock).filter((block) => block.role === "user");
  expect(users?.map((block) => [block.id, block.role === "user" ? block.turn?.state : undefined])).toEqual([["prompt", "stopped"], ["third", "running"]]);
  expect(f.value().session.queuedMessages?.map((entry) => entry.id)).toEqual(["second"]);
  expect(f.value().session.editingQueuedMessageId).toBeUndefined();
  expect(f.value().session.queueStatus).toBeUndefined();
});

it("Question answers release the form gate, while failed turns stop queued work", async () => {
  const f = await fixture("question then fail");
  f.scheduler.advance(360); await f.host.call("sessions.approve", approval(f.value())); f.scheduler.advance(120);
  const question = f.value().session.pendingQuestion!;
  const revision = f.value().revision; f.scheduler.advance(1200); expect(f.value().revision).toBe(revision);
  await f.host.call("sessions.answer", { sessionId: f.id, runId: f.value().runId!, requestId: question.requestId, reply: { kind: "skipped" } }); f.scheduler.advance(0);
  expect(f.value().session.pendingQuestion).toBeUndefined();
  await expect(f.host.call("sessions.answer", { sessionId: f.id, runId: f.value().runId!, requestId: question.requestId, reply: { kind: "skipped" } })).rejects.toMatchObject({ wire: { reason: "already_resolved" } });
  f.scheduler.advance(120);
  expect(f.value()).toMatchObject({ status: "idle", session: { queueStatus: "paused", blocks: [{ turn: { state: "failed", error: "Mock turn failed" } }, {}, {}, {}, { notice: "error" }] } });
});

it("Session search returns titles first, matches messages and reports real caps", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "stress", scheduler, validate: createWireValidator() });
  const result = await host.call("sessions.search", { query: "Review", limit: 1 });
  expect(result).toMatchObject({ truncated: true, hits: [{ kind: "conversation" }] });
  const messages = await host.call("sessions.search", { query: "focused", projectId: WORLD.stress[0].id });
  expect(messages.hits?.every((hit) => hit.kind === "message" && hit.role === "assistant" && !!hit.blockId)).toBe(true);
  expect(messages.hits).toHaveLength(40); expect(messages.truncated).toBe(true);
  expect(await host.call("sessions.search", { query: " " })).toEqual({ hits: [], truncated: false });
  await expect(host.call("sessions.search", { query: "Review", limit: 0 })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(host.call("sessions.search", { query: "Review", limit: 81 })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "search_hits", max: 80, actual: 81 } } });
});

it("Deleting a session closes its transcript and removes the sidebar row", async () => {
  const f = await fixture(), reasons: string[] = [], removed: string[] = [];
  f.host.subscribe("session", { sessionId: f.id }, { snapshot() {}, event() {}, end: (reason) => reasons.push(reason) });
  f.host.subscribe("sessions.list", { projectId: WORLD.demo[0].id }, { snapshot() {}, event: (value) => { if (value.kind === "remove") removed.push(value.sessionId); } });
  f.scheduler.advance(0);
  await f.host.call("sessions.delete", { sessionId: f.id, projectId: WORLD.demo[0].id }); f.scheduler.advance(1200);
  expect(reasons).toEqual(["not_found"]); expect(removed).toEqual([f.id]);
  expect((await f.host.call("sessions.list", { projectId: WORLD.demo[0].id })).some((row) => row.id === f.id)).toBe(false);
});

it("The command picker keeps a project's skills and a harness's native commands separate", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate: createWireValidator() });
  const created = await host.call("sessions.create", { projectId: WORLD.demo[1].id, harness: "codex", model: "codex:gpt-5.4", runtimeMode: "supervised" });
  const commands = await host.call("commands.list", { sessionId: created.sessionId });
  expect(commands.some(command => command.kind === "native" && command.source === "claude")).toBe(false);
  expect(commands.filter(command => command.kind === "file").map(command => command.path)).toEqual([`${WORLD.demo[1].cwd}/.agents/skills/review/SKILL.md`]);
});

it("Search excerpts keep emoji intact within the wire's UTF-8 preview budget", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate: createWireValidator() });
  await host.call("sessions.create", { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised", initialMessage: { text: `${"😀".repeat(22)}needle${"😀".repeat(22)}` } });
  const result = await host.call("sessions.search", { query: "needle" });
  expect(result.hits?.find(hit => hit.kind === "message")?.preview).toBe(`…${"😀".repeat(10)}needle${"😀".repeat(10)}…`);
});

// Catches a queued message that forgets the sending device's follow-up choice (B2.7).
it("A queued message keeps its follow-up choice", async () => {
  const f = await fixture();
  await f.host.call("sessions.queue", { sessionId: f.id, text: "Later", followUp: "queue" }, { commandId: "later" });
  f.scheduler.advance(0);
  expect(f.value().session.queuedMessages).toMatchObject([{ id: "later", followUp: "queue" }]);
});

// D243. Defects: a harness switch stops or joins the running turn, a steer reaches the old
// harness, or the turn on the new harness doesn't record what it handed over, or records it twice.
it("A harness switch waits for the running turn, and the next turn records the handoff once", async () => {
  const f = await fixture();
  const configure = (harness: string, model: string) =>
    f.host.call("sessions.configure", { sessionId: f.id, harness, model, modelSettings: {}, runtimeMode: "supervised" });
  const finishTurn = async () => { f.scheduler.advance(360); await f.host.call("sessions.approve", approval(f.value())); f.scheduler.advance(360); };
  const users = () => f.value().session.blocks!.filter(isKnownBlock).flatMap((block) => block.role === "user" ? [block] : []);
  await configure("codex", "codex:gpt-5.4"); f.scheduler.advance(0);
  expect(f.value()).toMatchObject({ status: "running", session: { harness: "codex", handoff: { from: "claude", model: "claude:opus-5-5" } } });
  expect(users()[0]).toMatchObject({ turn: { state: "running" }, turnModel: { harness: "claude", id: "claude:opus-5-5", name: "Claude Opus 5.5" } });

  await f.host.call("sessions.queue", { sessionId: f.id, text: "Queued" }, { commandId: "queued" });
  await f.host.call("sessions.steer", { sessionId: f.id, text: "Steer" }, { commandId: "steer" });
  f.scheduler.advance(0);
  expect(f.value().session.queuedMessages?.map((message) => message.id)).toEqual(["steer", "queued"]);
  expect(users().map((block) => block.id)).toEqual(["prompt"]);

  await finishTurn();
  expect(users().map((block) => [block.id, block.handoff])).toEqual([
    ["prompt", undefined],
    ["steer", { from: "claude", model: "claude:opus-5-5", messages: 2, omitted: 0 }],
  ]);
  expect(users()[1]).toMatchObject({ turnModel: { harness: "codex", id: "codex:gpt-5.4", name: "GPT-5.4" } });
  expect(f.value().session.handoff).toBeUndefined();
  await finishTurn();
  expect(users().map((block) => block.id)).toEqual(["prompt", "steer", "queued"]);
  expect(users()[2]!.handoff).toBeUndefined();
});

// D243. Defects: a second switch forgets where the conversation came from, or switching back
// before a turn still hands the conversation over to the harness that already holds it.
it("A second switch keeps the first source, and switching back drops the handoff", async () => {
  const f = await fixture();
  f.scheduler.advance(360); await f.host.call("sessions.approve", approval(f.value())); f.scheduler.advance(360);
  const configure = (harness: string, model: string) =>
    f.host.call("sessions.configure", { sessionId: f.id, harness, model, modelSettings: {}, runtimeMode: "supervised" });
  await configure("codex", "codex:gpt-5.4");
  await configure("pi", "pi:default"); f.scheduler.advance(0);
  expect(f.value().session).toMatchObject({ harness: "pi", handoff: { from: "claude", model: "claude:opus-5-5" } });
  await configure("claude", "claude:opus-5-5"); f.scheduler.advance(0);
  expect(f.value().session.handoff).toBeUndefined();
});

// Backend D298. Defects: the user can't discard another session's message from a paused queue, so
// the owner edits the database; or a client removes one while the queue runs, so a report is lost.
it("The user removes another session's queued message only while the queue is paused", async () => {
  const report = { version: 1, kind: "outcome", status: "settled", from: "agent-token-fixer", to: "session-rich", body: "Done" } as const;
  const original = fixtures.sessionFixtures;
  let paused = false;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].status = paused ? "idle" : "running";
    rows[0].session.busy = !paused;
    rows[0].session.queueStatus = paused ? "paused" : undefined;
    rows[0].session.queuedMessages = [{ id: "report", text: "Done", agentMessages: [report] }];
    return rows;
  });
  for (const pausedNow of [false, true]) {
    paused = pausedNow;
    const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
    let value!: HostSession;
    host.subscribe("session", { sessionId: "session-rich" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event(sync) { value = sync.value; } });
    scheduler.advance(0);
    const removed = host.call("sessions.queue.remove", { sessionId: "session-rich", queueId: "report" });
    if (!pausedNow) {
      await expect(removed).rejects.toMatchObject({ wire: { code: "unsupported", reason: "agent_message" } });
      continue;
    }
    await removed; scheduler.advance(0);
    expect(value.session.queuedMessages).toEqual([]);
  }
});

// Backend D272. Defects: a client holds, edits or steers another session's queued message, so its
// report joins a turn it was queued after; or the refusal also catches the user's own.
it("Another session's queued message refuses every queue command but a paused queue's remove; the user's own keeps them", async () => {
  const report = { version: 1, kind: "outcome", status: "settled", from: "agent-token-fixer", to: "session-rich", body: "Done" } as const;
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].session.queueStatus = "paused";
    rows[0].session.queuedMessages = [{ id: "report", text: "Done", agentMessages: [report] }, { id: "own", text: "Mine" }];
    return rows;
  });
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  let value!: HostSession;
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event(sync) { value = sync.value; } });
  scheduler.advance(0);
  const entry = (queueId: string) => ({ sessionId: "session-rich", queueId });
  const refusal = { wire: { code: "unsupported", reason: "agent_message" } };
  await expect(host.call("sessions.queue.update", { ...entry("report"), text: "Edited" })).rejects.toMatchObject(refusal);
  await expect(host.call("sessions.queue.hold", entry("report"))).rejects.toMatchObject(refusal);
  await expect(host.call("sessions.queue.steer", entry("report"))).rejects.toMatchObject(refusal);
  await host.call("sessions.queue.hold", entry("own")); scheduler.advance(0);
  expect(value.session.editingQueuedMessageId).toBe("own");
  await host.call("sessions.queue.update", { ...entry("own"), text: "Mine, edited" });
  await host.call("sessions.queue.release", entry("own"));
  await host.call("sessions.queue.remove", entry("own")); scheduler.advance(0);
  expect(value.session.queuedMessages).toEqual([{ id: "report", text: "Done", agentMessages: [report] }]);
  expect(value.session.editingQueuedMessageId).toBeUndefined();
});

// Backend D273. Defects: an edit's files are ignored, an edit that sends none drops them, or a blank
// edit whose last file was removed is admitted.
it("A queued edit replaces its message's files with the list it sends and keeps them when it sends none", async () => {
  const doc = { name: "notes.md", mimeType: "text/markdown", kind: "file", size: 7, path: "/repo/notes.md" } as const;
  const shot = { name: "shot.png", mimeType: "image/png", kind: "image", size: 4, path: "/repo/shot.png" } as const;
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].session.queueStatus = "paused";
    rows[0].session.queuedMessages = [{ id: "own", text: "Mine", attachments: [doc] }];
    return rows;
  });
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  let value!: HostSession;
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event(sync) { value = sync.value; } });
  scheduler.advance(0);
  const entry = { sessionId: "session-rich", queueId: "own" };
  const files = () => { scheduler.advance(0); return value.session.queuedMessages?.[0]?.attachments; };
  await host.call("sessions.queue.update", { ...entry, text: "Mine, edited" });
  expect(files()).toEqual([doc]);
  await host.call("sessions.queue.update", { ...entry, text: "Mine", attachments: [shot] });
  expect(files()).toEqual([{ ...shot, origin: { kind: "desktop" } }]);
  await expect(host.call("sessions.queue.update", { ...entry, text: " ", attachments: [] }))
    .rejects.toMatchObject({ wire: { code: "bad_request", reason: "empty_message" } });
  expect(files()).toEqual([{ ...shot, origin: { kind: "desktop" } }]);
  await host.call("sessions.queue.update", { ...entry, text: "Text only", attachments: [] });
  expect(files()).toEqual([]);
});

// Backend `queue::release`, as the daemon does it. Defects: the mock refuses to give back a hold
// once the message left the queue, or when nothing is held, so a save whose release answer was
// lost can never finish on mock data; or it releases a hold on another message.
it("A release needs no queued message, and refuses only a hold on another one", async () => {
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].session.queueStatus = "paused";
    rows[0].session.queuedMessages = [{ id: "own", text: "Mine" }, { id: "next", text: "Then this" }];
    return rows;
  });
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  let value!: HostSession;
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event(sync) { value = sync.value; } });
  scheduler.advance(0);
  const entry = (queueId: string) => ({ sessionId: "session-rich", queueId });
  await host.call("sessions.queue.release", entry("own"));
  await host.call("sessions.queue.hold", entry("next"));
  await expect(host.call("sessions.queue.release", entry("own"))).rejects.toMatchObject({ wire: { code: "bad_request", reason: "hold_mismatch" } });
  await host.call("sessions.queue.remove", entry("own"));
  await host.call("sessions.queue.release", entry("next"));
  await host.call("sessions.queue.release", entry("own"));
  scheduler.advance(0);
  expect(value.session.editingQueuedMessageId).toBeUndefined();
});

// Backend D275, as the daemon does it. Defects: the mock saves or removes over a version another
// device saved since the edit began, so the conflict never shows on mock data; it refuses without
// the message as it is now; it tells files apart by name instead of blob and path; or it refuses a
// command without `expected`.
it("A queued edit goes through only over the message it started from", async () => {
  const doc = { name: "notes.md", mimeType: "text/markdown", kind: "file", size: 7, path: "/repo/notes.md" } as const;
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args);
    rows[0].session.queueStatus = "paused";
    rows[0].session.queuedMessages = [{ id: "own", text: "Mine", attachments: [doc] }];
    return rows;
  });
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  let value!: HostSession;
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event(sync) { value = sync.value; } });
  scheduler.advance(0);
  const entry = { sessionId: "session-rich", queueId: "own" };
  const changed = (current: unknown) => ({ wire: { code: "conflict", reason: "queued_message_changed", current } });
  await host.call("sessions.queue.update", { ...entry, text: "From the phone", expected: { text: "Mine", attachments: [{ ...doc, name: "renamed.md" }] } });
  const newer = { id: "own", text: "From the phone", attachments: [doc] };
  await expect(host.call("sessions.queue.update", { ...entry, text: "From the desk", expected: { text: "Mine", attachments: [doc] } })).rejects.toMatchObject(changed(newer));
  await expect(host.call("sessions.queue.remove", { ...entry, expected: { text: "From the phone", attachments: [{ ...doc, path: "/repo/other.md" }] } })).rejects.toMatchObject(changed(newer));
  scheduler.advance(0);
  expect(value.session.queuedMessages).toEqual([newer]);
  await host.call("sessions.queue.update", { ...entry, text: "From the desk", expected: { text: "From the phone", attachments: [doc] } });
  await host.call("sessions.queue.update", { ...entry, text: "Without a baseline" });
  scheduler.advance(0);
  expect(value.session.queuedMessages?.[0]?.text).toBe("Without a baseline");
  await host.call("sessions.queue.remove", { ...entry, expected: { text: "Without a baseline", attachments: [doc] } });
  scheduler.advance(0);
  expect(value.session.queuedMessages ?? []).toEqual([]);
});

// Backend D276. Defects: the mock starts a held message at once, or never; Undo leaves it to go;
// the list row of a held create reads idle; the window lets a steer out as a second turn.
it("holds a message for its Undo window, then sends it under its command id, and Undo takes it back", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const { sessionId } = await host.call("sessions.create", { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised", initialMessage: { text: "First", undoMs: 2500 } }, { commandId: "first" });
  let value!: HostSession;
  host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
  scheduler.advance(0);
  const read = async () => {
    host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
    scheduler.advance(0);
    return value;
  };
  const listed = async () => (await host.call("sessions.list", { projectId: WORLD.demo[0].id })).find(row => row.id === sessionId);
  expect((await read()).session.sending).toMatchObject([{ id: "first", method: "send", text: "First" }]);
  expect(await listed()).toMatchObject({ status: "idle", sending: true });
  scheduler.advance(2499);
  expect((await read()).status).toBe("idle");
  scheduler.advance(1);
  const went = await read();
  expect(went.status).toBe("running");
  expect(went.session.sending ?? []).toEqual([]);
  expect(went.session.blocks?.find(block => block.id === "first")).toBeTruthy();
  expect((await listed())?.sending).toBeUndefined();

  await host.call("sessions.steer", { sessionId, text: "Small", undoMs: 2500 }, { commandId: "steer" });
  await host.call("sessions.undoSend", { sessionId, messageId: "steer" });
  scheduler.advance(2500);
  expect((await read()).session.blocks?.some(block => block.id === "steer")).toBe(false);
  await expect(host.call("sessions.undoSend", { sessionId, messageId: "first" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "already_sent" } });
  await expect(host.call("sessions.send", { sessionId, text: "x", undoMs: 10_001 })).rejects.toMatchObject({ wire: { code: "limit_exceeded" } });

  await host.call("sessions.steer", { sessionId, text: "Once", undoMs: 2500 }, { commandId: "once" });
  scheduler.advance(2500);
  const steered = await read();
  expect(steered.session.blocks?.filter(block => block.id === "once")).toHaveLength(1);
  expect(steered.session.blocks?.filter(block => isKnownBlock(block) && block.role === "user" && !!block.turn)).toHaveLength(1);
});

// Backend D276 parity. Defects: the mock holds what the daemon refuses at the tap; it stores no
// follow-up choice, or places a held message by a guess; a held queue to an idle session waits in
// the queue instead of sending; Undo of a create's first message leaves the session; archiving
// still sends what it held.
it("checks a held message at the tap, keeps the machine's follow-up choice and settles it as the daemon does", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const projectId = WORLD.demo[0].id;
  const create = { projectId, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" } as const;
  const read = (sessionId: string) => {
    let value: HostSession | undefined;
    host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {}, end() {} });
    scheduler.advance(0);
    return value;
  };
  await host.call("settings.set", { key: "sessions.followUpBehavior", value: "queue" });
  const { sessionId } = await host.call("sessions.create", { ...create, initialMessage: { text: "Turn" } }, { commandId: "turn" });
  scheduler.advance(0);
  await expect(host.call("sessions.send", { sessionId, text: "Now", undoMs: 2500 })).rejects.toMatchObject({ wire: { code: "busy", reason: "session_running" } });
  await host.call("sessions.queue", { sessionId, text: "Later", undoMs: 2500 }, { commandId: "later" });
  expect(read(sessionId)?.session.sending).toMatchObject([{ id: "later", followUp: "queue" }]);

  const idle = await host.call("sessions.create", create, { commandId: "idle" });
  await host.call("sessions.queue", { sessionId: idle.sessionId, text: "Go", undoMs: 2500 }, { commandId: "go" });
  scheduler.advance(2500);
  expect(read(idle.sessionId)?.session.blocks?.find(block => block.id === "go")).toMatchObject({ role: "user" });

  const first = await host.call("sessions.create", { ...create, initialMessage: { text: "First", undoMs: 2500 } }, { commandId: "first" });
  expect(read(first.sessionId)?.session.sending).toMatchObject([{ id: "first", created: true }]);
  await host.call("sessions.undoSend", { sessionId: first.sessionId, messageId: "first" });
  expect(read(first.sessionId)).toBeUndefined();
  expect((await host.call("sessions.list", { projectId })).some(row => row.id === first.sessionId)).toBe(false);

  const archived = await host.call("sessions.create", create, { commandId: "archived" });
  await host.call("sessions.send", { sessionId: archived.sessionId, text: "Kept?", undoMs: 2500 }, { commandId: "kept" });
  await host.call("sessions.update", { projectId, sessionId: archived.sessionId, archived: true });
  scheduler.advance(2500);
  expect(read(archived.sessionId)?.session.blocks?.some(block => block.id === "kept")).toBe(false);
});
