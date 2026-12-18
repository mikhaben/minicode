import { afterEach, expect, it, vi } from "vitest";
import { isKnownBlock, type Attachment, type ClientKind, type HostSession } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "./index";
import * as fixtures from "./sessionFixtures";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

afterEach(() => vi.restoreAllMocks());
const config = { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" } as const;
const old: Attachment = { kind: "file", name: "old.txt", path: "/old.txt", mimeType: "text/plain", size: 1, origin: { kind: "web", deviceId: "computer" } };
const incoming: Attachment = { ...old, name: "new.txt", path: "/new.txt", origin: { kind: "desktop", deviceId: "forged" } };

function fixture(clientKind: ClientKind = "mobile") {
  const original = fixtures.sessionFixtures;
  vi.spyOn(fixtures, "sessionFixtures").mockImplementation((...args) => {
    const rows = original(...args), row = rows[0];
    row.status = "idle"; row.session.busy = false; row.session.pendingQuestion = undefined;
    row.session.queueStatus = "paused";
    row.session.queuedMessages = [{ id: "queued", text: "Old", attachments: [old] }];
    row.session.blocks = [{ id: "old", role: "user", text: "Old", attachments: [old], turn: { runId: "old-run", state: "settled" } }];
    return rows;
  });
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, clientKind, deviceId: "phone", validate: createWireValidator() });
  const read = (sessionId = "session-rich") => {
    let value!: HostSession;
    const sub = host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
    scheduler.advance(0); sub.close();
    return value;
  };
  return { host, scheduler, read };
}

it.each(["send", "queue", "steer", "draft", "create"] as const)("%s stamps mobile provenance instead of trusting client-sent origin", async method => {
  const { host, read } = fixture();
  let sessionId = "session-rich";
  if (method === "steer") await host.call("sessions.send", { sessionId, text: "Running" });
  const message = { text: "New", attachments: [incoming] };
  if (method === "create") sessionId = (await host.call("sessions.create", { ...config, initialMessage: message }, { commandId: "new" })).sessionId;
  else await host.call(`sessions.${method}`, { sessionId, ...message }, { commandId: "new" });
  const session = read(sessionId).session;
  const file = method === "queue" ? session.queuedMessages?.find(item => item.id === "new")?.attachments?.[0]
    : session.blocks?.filter(isKnownBlock).find(block => block.id === "new" && block.role === "user")?.attachments?.[0];
  expect(file?.origin).toEqual({ kind: "mobile", deviceId: "phone" });
});

it.each(["queue.update", "editLastTurn"] as const)("%s preserves stored origin by source and stamps only new files", async method => {
  const { host, read } = fixture();
  if (method === "editLastTurn") await host.call("sessions.queue.remove", { sessionId: "session-rich", queueId: "queued" });
  const params = { sessionId: "session-rich", queueId: "queued", text: "Edited", attachments: [{ ...old, origin: incoming.origin }, incoming] };
  if (method === "queue.update") await host.call("sessions.queue.update", params);
  else await host.call("sessions.editLastTurn", params, { commandId: "edited" });
  const session = read().session;
  const files = method === "queue.update" ? session.queuedMessages?.[0].attachments
    : session.blocks?.filter(isKnownBlock).find(block => block.id === "edited" && block.role === "user")?.attachments;
  expect(files?.map(file => file.origin)).toEqual([old.origin, { kind: "mobile", deviceId: "phone" }]);
});

it.each(["cli", "agent", "bridge", "unknown"] as const)("does not invent attachment origin for %s connections", async kind => {
  const { host, read } = fixture(kind);
  await host.call("sessions.queue", { sessionId: "session-rich", text: "New", attachments: [incoming] }, { commandId: "new" });
  expect(read().session.queuedMessages?.find(item => item.id === "new")?.attachments?.[0].origin).toBeUndefined();
});
