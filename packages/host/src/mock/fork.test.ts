import { expect, it } from "vitest";
import type { HostSession } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "./index";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

const BLOB_A = "33333333-3333-4333-8333-333333333333";

function fixture() {
  const scheduler = createManualScheduler();
  return {
    scheduler,
    host: createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }),
  };
}

function readSession(host: ReturnType<typeof createMockHost>, scheduler: ReturnType<typeof createManualScheduler>, sessionId: string): HostSession {
  let value!: HostSession;
  const sub = host.subscribe("session", { sessionId }, {
    snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; },
    event() {},
  });
  scheduler.advance(0);
  sub.close();
  return value;
}

it("forks an idle conversation with its settings, objectives, worktree and blobs while leaving the original untouched", async () => {
  const { host, scheduler } = fixture();
  const project = WORLD.demo[0];
  await host.call("blobs.upload", {
    id: BLOB_A,
    name: "diagram.png",
    mimeType: "image/png",
    size: 4,
    offset: 0,
    data: "AQIDBA==",
  });
  const created = await host.call("sessions.create", {
    projectId: project.id,
    harness: "claude",
    model: "claude:opus-5-5",
    modelSettings: { effort: "high" },
    runtimeMode: "auto-accept-edits",
    objectives: ["Keep diffs small"],
    presentation: { title: "claude · Refactor auth" },
    initialMessage: {
      text: "Check the auth flow",
      attachments: [{ blobId: BLOB_A, name: "diagram.png", mimeType: "image/png", size: 4, kind: "image" }],
    },
  }, { commandId: "create-1" });
  scheduler.advance(0);
  const running = readSession(host, scheduler, created.sessionId);
  await host.call("sessions.cancel", { sessionId: created.sessionId, runId: running.runId! });
  scheduler.advance(2400);
  await host.call("sessions.draft", { sessionId: created.sessionId, text: "Unsent draft" }, { commandId: "draft-1" });

  const receipt = await host.call("sessions.fork", { sessionId: created.sessionId }, { commandId: "fork-1" });
  expect(receipt.sessionId).not.toBe(created.sessionId);
  expect(receipt.revision).toBe(1);
  const replayed = await host.call("sessions.fork", { sessionId: created.sessionId }, { commandId: "fork-1" });
  expect(replayed).toEqual(receipt);

  const original = readSession(host, scheduler, created.sessionId);
  const forked = readSession(host, scheduler, receipt.sessionId);
  expect(forked.session.title).toBe("claude · Refactor auth (fork)");
  expect(forked.session.harness).toBe("claude");
  expect(forked.session.model).toBe("claude:opus-5-5");
  expect(forked.session.modelSettings).toEqual({ effort: "high" });
  expect(forked.session.runtimeMode).toBe("auto-accept-edits");
  expect(forked.objectives?.map(o => o.text)).toEqual(["Keep diffs small"]);
  expect(forked.seenAt).toBe(forked.updatedAt);
  expect(forked.session.providerSessionId).toBeUndefined();
  expect(forked.session.blocks?.some(block => block.role === "user" && block.draft)).toBe(false);
  expect(original.session.blocks?.some(block => block.role === "user" && block.draft)).toBe(true);

  await host.call("sessions.delete", { projectId: project.id, sessionId: created.sessionId });
  expect((await host.call("blobs.read", { id: BLOB_A, offset: 0 })).data).toBe("AQIDBA==");
  await host.call("sessions.delete", { projectId: project.id, sessionId: receipt.sessionId });
  await expect(host.call("blobs.read", { id: BLOB_A, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("refuses forking empty, running, needs-input, sending and MiniBot sessions with typed reasons", async () => {
  const { host, scheduler } = fixture();
  const project = WORLD.demo[0];
  const empty = await host.call("sessions.create", {
    projectId: project.id,
    harness: "claude",
    model: "claude:opus-5-5",
    runtimeMode: "supervised",
  }, { commandId: "empty-1" });
  await expect(host.call("sessions.fork", { sessionId: empty.sessionId })).rejects.toMatchObject({
    wire: { code: "bad_request", reason: "session_empty" },
  });

  await host.call("sessions.send", { sessionId: empty.sessionId, text: "Run task" }, { commandId: "send-1" });
  scheduler.advance(0);
  await expect(host.call("sessions.fork", { sessionId: empty.sessionId })).rejects.toMatchObject({
    wire: { code: "busy", reason: "session_running" },
  });

  const running = readSession(host, scheduler, empty.sessionId);
  await host.call("sessions.cancel", { sessionId: empty.sessionId, runId: running.runId! });
  scheduler.advance(2400);
  await host.call("sessions.send", { sessionId: empty.sessionId, text: "Held", undoMs: 5000 }, { commandId: "undo-1" });
  await expect(host.call("sessions.fork", { sessionId: empty.sessionId })).rejects.toMatchObject({
    wire: { code: "busy", reason: "session_sending" },
  });

  const minibot = await host.call("sessions.create", {
    app: "minibot",
    projectId: project.id,
    harness: "claude",
    model: "claude:opus-5-5",
    runtimeMode: "supervised",
    initialMessage: { text: "Home turn" },
  }, { commandId: "bot-1" });
  scheduler.advance(0);
  await expect(host.call("sessions.fork", { app: "minibot", sessionId: minibot.sessionId })).rejects.toMatchObject({
    wire: { code: "unsupported", reason: "fork_unsupported" },
  });
});

it("keeps an Off child's agentMode while dropping its parent link", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
  await host.call("sessions.cancel", { sessionId: "agent-docs-updater", runId: "run-agent-docs-updater" });
  scheduler.advance(0);
  const receipt = await host.call("sessions.fork", { sessionId: "agent-docs-updater" }, { commandId: "fork-off-child" });
  const forked = readSession(host, scheduler, receipt.sessionId);
  expect(forked.agentMode).toBe("off");
  expect(forked.session.parentSessionId).toBeUndefined();
});

it("keeps the (fork) suffix and counts code points on a 200-character emoji title", async () => {
  const { host, scheduler } = fixture();
  const project = WORLD.demo[0];
  const longTitle = "😀".repeat(200);
  const created = await host.call("sessions.create", {
    projectId: project.id,
    harness: "claude",
    model: "claude:opus-5-5",
    runtimeMode: "supervised",
    presentation: { title: longTitle },
    initialMessage: { text: "Hello" },
  }, { commandId: "create-long" });
  scheduler.advance(0);
  const running = readSession(host, scheduler, created.sessionId);
  await host.call("sessions.cancel", { sessionId: created.sessionId, runId: running.runId! });
  scheduler.advance(0);

  const receipt = await host.call("sessions.fork", { sessionId: created.sessionId }, { commandId: "fork-long" });
  const forked = readSession(host, scheduler, receipt.sessionId);
  expect(forked.session.title.endsWith(" (fork)")).toBe(true);
  expect(Array.from(forked.session.title).length).toBe(200);
  expect(forked.session.title).toBe(`${"😀".repeat(193)} (fork)`);
});
