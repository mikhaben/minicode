import { expect, it, vi } from "vitest";
import type { AutomationUpsert, WireError } from "@minicode/protocol";
import { HostError } from "../errors";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";
import { domains } from "./registry";
import type { MockContext, MockDomain } from "./state";
import { holdInboxBlob } from "./domains/blobs";
import { offerAutomationEvent } from "./domains/automations";
import { mediaUrl } from "./inboxFixtures";
import { WORLD } from "./world";

const cwd = WORLD.demo[0].cwd;
const session = { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" as const };
const blob = { id: "22222222-2222-4222-8222-222222222222", name: "image.png", mimeType: "image/png", size: 0, offset: 0, data: "" };
const automation: AutomationUpsert = {
  id: "limit-test", name: "Review", prompt: "Review changes", harness: "claude", model: "claude:opus-5-5",
  cwd, workspaceMode: "current", scheduleKind: "hourly", minute: 0, time: "09:00", dayOfWeek: 1,
  triggers: [{ kind: "time", scheduleKind: "hourly", minute: 0 }],
  nextRunAt: 4102444800000, missedRunGraceMinutes: 720,
};

function fixture() {
  const scheduler = createManualScheduler();
  let ctx!: MockContext;
  const capture: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize: context => { ctx = context; } };
  domains.push(capture);
  try {
    const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
    return { host, scheduler, ctx };
  } finally { domains.pop(); }
}
type Fixture = ReturnType<typeof fixture>;

it("keeps three event runs active, waits up to 100, reports overflow and promotes the oldest", async () => {
  const { host, ctx, scheduler } = fixture();
  scheduler.advance(0);
  await host.call("automations.upsert", { automation: { ...automation, reuseSession: false } });
  const started = [];
  for (let i = 0; i < 3; i++) started.push(await offerAutomationEvent(ctx, automation.id));
  expect(started.map(run => run.status)).toEqual(["running", "running", "running"]);
  const waiting = [];
  for (let i = 0; i < 100; i++) waiting.push(await offerAutomationEvent(ctx, automation.id));
  expect(waiting.every(run => run.status === "waiting")).toBe(true);
  const overflow = await offerAutomationEvent(ctx, automation.id);
  expect(overflow).toMatchObject({ status: "skipped", error: "max_pending_event_runs=100, asked for 101" });
  expect(await host.call("automations.runs.list", { id: automation.id })).toHaveLength(104);
  ctx.slice("automations").runs.push(...Array.from({ length: 101 }, (_, index) => ({ id: `finished-${index}`, automationId: automation.id, trigger: "event" as const, status: "succeeded" as const, createdAt: index, scheduledFor: index, completedAt: index })));
  await host.call("automations.upsert", { automation, mustExist: true });
  const retained = await host.call("automations.runs.list", { id: automation.id });
  expect(retained.filter(run => run.status === "running" || run.status === "waiting")).toHaveLength(103);
  expect(retained.filter(run => run.completedAt != null)).toHaveLength(100);
  expect(ctx.slice("automations").rows.get(automation.id)?.lastRunError).toBe("max_pending_event_runs=100, asked for 101");
  await host.call("sessions.cancel", { sessionId: started[0].sessionId!, runId: ctx.slice("sessions").get(started[0].sessionId!)!.runId! });
  await Promise.resolve();
  const runs = await host.call("automations.runs.list", { id: automation.id });
  expect(runs.find(run => run.id === waiting[0].id)?.status).toBe("running");
  expect(runs.filter(run => run.status === "waiting")).toHaveLength(99);
});
type Case = { site: string; name: string; max: number; actual: number; run(f: Fixture): unknown };
function sparse(f: Fixture, size: number) {
  const path = `${cwd}/oversized.png`;
  f.ctx.slice("files").environments.local[path] = {
    kind: "binary", bytes: [0], size, mtimeMs: 0,
    entry: { path, name: "oversized.png", isDir: false, ignored: false },
  };
  return path;
}
const cases: Case[] = [
  { site: "files.stat", name: "max_stat_files", max: 64, actual: 65, run: f => f.host.call("files.stat", { paths: Array(65).fill("/tmp/example") }) },
  { site: "projects.browse", name: "browse_path_chars", max: 4096, actual: 4097, run: f => f.host.call("projects.browse", { path: "/" + "x".repeat(4096) }) },
  { site: "files.readText", name: "max_text_file_bytes", max: 8388608, actual: 8388609, run: f => {
    const path = `${cwd}/oversized.txt`;
    f.ctx.slice("files").environments.local[path] = { kind: "text", content: "x".repeat(8388609), mtimeMs: 0, entry: { path, name: "oversized.txt", isDir: false, ignored: false } };
    return f.host.call("files.readText", { path });
  } },
  { site: "files.writeText", name: "max_text_file_bytes", max: 8388608, actual: 8388609, run: f => f.host.call("files.writeText", { path: `${cwd}/README.md`, content: "x".repeat(8388609) }) },
  { site: "files.readBytes preview", name: "max_preview_bytes", max: 26214400, actual: 26214401, run: f => f.host.call("files.readBytes", { path: sparse(f, 26214401), purpose: "preview" }) },
  { site: "files.readBytes attach", name: "max_attachment_embed_bytes", max: 20971520, actual: 20971521, run: f => f.host.call("files.readBytes", { path: sparse(f, 20971521), purpose: "attach" }) },
  { site: "files.readBytes media", name: "max_media_bytes", max: 268435456, actual: 268435457, run: f => f.host.call("files.readBytes", { path: sparse(f, 268435457), purpose: "media" }) },
  { site: "git.history", name: "git_history_commits", max: 500, actual: 501, run: f => f.host.call("git.history", { cwd, limit: 501 }) },
  { site: "git.stageContents", name: "max_text_file_bytes", max: 8388608, actual: 8388609, run: f => f.host.call("git.stageContents", { cwd, relative: "README.md", contents: "x".repeat(8388609) }) },
  { site: "sessions.search", name: "search_hits", max: 80, actual: 81, run: f => f.host.call("sessions.search", { query: "edit", limit: 81 }) },
  { site: "sessions.create title", name: "session_title_chars", max: 200, actual: 201, run: f => f.host.call("sessions.create", { ...session, presentation: { title: "😀".repeat(201) } }) },
  { site: "sessions.update title", name: "session_title_chars", max: 200, actual: 201, run: f => f.host.call("sessions.update", { sessionId: "session-rich", projectId: session.projectId, title: "😀".repeat(201) }) },
  { site: "sessions.send prompt", name: "prompt_chars", max: 256000, actual: 256001, run: async f => {
    const { sessionId } = await f.host.call("sessions.create", session);
    return f.host.call("sessions.send", { sessionId, text: "😀".repeat(256001) });
  } },
  { site: "sessions.queue attachments", name: "attachments", max: 20, actual: 21, run: async f => {
    const { sessionId } = await f.host.call("sessions.create", session);
    return f.host.call("sessions.queue", { sessionId, text: "Review", attachments: Array.from({ length: 21 }, () => ({ kind: "file" as const, name: "x", mimeType: "text/plain", size: 0, path: `${cwd}/README.md` })) });
  } },
  { site: "notes.upsert", name: "note_body_bytes", max: 1000000, actual: 1000001, run: f => f.host.call("notes.upsert", { note: { id: "oversized", title: "Large", body: "x".repeat(1000001) } }) },
  { site: "notes.upsert source block", name: "note_source_block_chars", max: 128, actual: 129, run: f => f.host.call("notes.upsert", { note: { id: "block", title: "Block", body: "", sourceSessionId: "session-rich", sourceBlockId: "😀".repeat(129) } }) },
  { site: "notes.saveImage path", name: "note_image_bytes", max: 20971520, actual: 20971521, run: f => f.host.call("notes.saveImage", { noteId: "note-architecture", path: sparse(f, 20971521) }) },
  { site: "notes.saveImage blob", name: "note_image_bytes", max: 20971520, actual: 20971521, run: f => {
    const bytes = Array<number>(20971521);
    f.ctx.slice("blobs")[blob.id] = { name: blob.name, mimeType: blob.mimeType, bytes };
    return f.host.call("notes.saveImage", { noteId: "note-architecture", blobId: blob.id });
  } },
  { site: "blobs.upload size", name: "blob_upload_bytes", max: 20971520, actual: 20971521, run: f => f.host.call("blobs.upload", { ...blob, size: 20971521 }) },
  { site: "blobs.upload name", name: "blob_name_chars", max: 255, actual: 256, run: f => f.host.call("blobs.upload", { ...blob, name: "n".repeat(256) }) },
  { site: "blobs.upload MIME", name: "blob_mime_chars", max: 128, actual: 129, run: f => f.host.call("blobs.upload", { ...blob, mimeType: "m".repeat(129) }) },
  { site: "blobs.upload chunk", name: "blob_chunk_bytes", max: 524288, actual: 524289, run: f => f.host.call("blobs.upload", { ...blob, size: 524289, data: "AAAA".repeat(174763) }) },
  { site: "blobs.read", name: "blob_read_bytes", max: 524286, actual: 524287, run: async f => {
    await f.host.call("blobs.upload", blob);
    return f.host.call("blobs.read", { id: blob.id, offset: 0, length: 524287 });
  } },
  { site: "links.preview", name: "max_url_bytes", max: 8192, actual: 8193, run: f => f.host.call("links.preview", { url: "https://" + "x".repeat(8185) }) },
  { site: "inbox.media.fetch URL", name: "max_url_bytes", max: 8192, actual: 8193, run: f => f.host.call("inbox.media.fetch", { url: "https://" + "x".repeat(8185) }) },
  { site: "inbox.media.fetch count", name: "inbox_media_blobs", max: 8, actual: 9, run: async f => {
    for (let i = 0; i < 8; i++) await f.host.call("inbox.media.fetch", { url: mediaUrl });
    return f.host.call("inbox.media.fetch", { url: mediaUrl });
  } },
  { site: "inbox media bytes", name: "max_media_bytes", max: 26214400, actual: 26214401, run: f => holdInboxBlob(f.ctx, Array<number>(26214401)) },
  { site: "client.document.set", name: "client_document_bytes", max: 2000000, actual: 2000001, run: f => f.host.call("client.document.set", { key: "limit-test", value: "x".repeat(1999999) }) },
  { site: "reminders.set", name: "reminder_due_at_ms", max: 253402300799999, actual: 253402300800000, run: f => f.host.call("reminders.set", { sessionId: "session-rich", dueAt: 253402300800000 }) },
  ...(["create", "resize"] as const).flatMap(method => (["cols", "rows"] as const).map(dimension => ({
    site: `terminals.${method} ${dimension}`, name: `terminal_${dimension}`, max: 65535, actual: 65536,
    run: (f: Fixture) => method === "create"
      ? f.host.call("terminals.create", { cwd, cols: 80, rows: 24, [dimension]: 65536 })
      : f.host.call("terminals.resize", { terminalId: "terminal-demo", cols: 80, rows: 24, [dimension]: 65536 }),
  }))),
  { site: "terminals.create count", name: "terminals_running", max: 32, actual: 33, run: f => {
    const terminals = f.ctx.slice("terminals"), initial = terminals.get("terminal-demo")!;
    for (let i = 1; i < 32; i++) terminals.set(`terminal-${i}`, structuredClone(initial));
    return f.host.call("terminals.create", { cwd, cols: 80, rows: 24 });
  } },
  { site: "terminal input", name: "terminal_write_bytes", max: 4194304, actual: 4194305, run: f => {
    let refused: WireError | undefined;
    const subscription = f.host.subscribe("terminal", { terminalId: "terminal-demo" }, { snapshot() {}, event: event => { refused = event.inputRefused ?? undefined; } });
    f.scheduler.advance(0);
    subscription.input(new Uint8Array(4194305), { seq: 1 }); f.scheduler.advance(0); subscription.close();
    if (!refused) throw new Error("Terminal did not report input refusal");
    throw new HostError(refused.message, { wire: refused });
  } },
  { site: "SSH answer", name: "ssh_answer_bytes", max: 8192, actual: 8193, run: async f => {
    let refused: WireError | undefined;
    f.host.onClientRequest("ssh.prompt", async (_params, context) => {
      refused = context.refused;
      return { answer: context.refused ? "password" : "x".repeat(8193) };
    });
    const answer = f.ctx.requestClient("ssh.prompt", { jobId: "limit-test", kind: "password", text: "Password" });
    vi.useFakeTimers();
    try {
      f.scheduler.advance(0);
      await vi.runAllTimersAsync();
      f.scheduler.advance(0);
      await answer;
    } finally { vi.useRealTimers(); }
    if (!refused) throw new Error("SSH answer did not report refusal");
    throw new HostError(refused.message, { wire: refused });
  } },
  ...([
    ["name", "max_automation_name", 200], ["prompt", "max_automation_prompt", 256000],
    ["worktreeCwd", "max_automation_worktree_cwd", 1000], ["sessionFolderId", "max_automation_folder_id", 80],
    ["triggerEvent", "max_trigger_event", 200],
  ] as const).map(([field, name, max]) => ({ site: `automations.upsert ${field}`, name, max, actual: max + 1,
    run: (f: Fixture) => f.host.call("automations.upsert", { automation: { ...automation, [field]: "x".repeat(max + 1) } }),
  })),
  { site: "automations.upsert triggers", name: "max_automation_triggers", max: 20, actual: 21, run: f => f.host.call("automations.upsert", { automation: { ...automation, triggers: Array.from({ length: 21 }, () => ({ kind: "time" as const, scheduleKind: "hourly" as const, minute: 0 })) } }) },
  ...([
    ["event", "max_trigger_event", 200], ["repo", "max_trigger_repo", 400],
    ["branch", "max_trigger_branch", 400], ["actor", "max_trigger_actor", 200],
  ] as const).map(([field, name, max]) => ({ site: `automation trigger ${field}`, name, max, actual: max + 1,
    run: (f: Fixture) => f.host.call("automations.upsert", { automation: { ...automation, triggers: [{ kind: "time", scheduleKind: "hourly", minute: 0, [field]: "x".repeat(max + 1) }] } }),
  })),
  { site: "automation trigger repos", name: "max_trigger_repos", max: 50, actual: 51, run: f => f.host.call("automations.upsert", { automation: { ...automation, triggers: [{ kind: "time", scheduleKind: "hourly", minute: 0, repos: Array(51).fill("demo/minicode") }] } }) },
  { site: "automation trigger repo entry", name: "max_trigger_repo", max: 400, actual: 401, run: f => f.host.call("automations.upsert", { automation: { ...automation, triggers: [{ kind: "time", scheduleKind: "hourly", minute: 0, repos: ["x".repeat(401)] }] } }) },
];

it.each(cases)("$site reports $name without a reason", async ({ run, name, max, actual }) => {
  const error = await Promise.resolve().then(() => run(fixture())).catch(error => error);
  expect(error).toBeInstanceOf(HostError);
  expect(error.wire).toMatchObject({ code: "limit_exceeded", limit: { name, max, actual } });
  expect(error.wire.reason).toBeUndefined();
  expect(error.wire.message).toMatch(new RegExp(`${name}=${max}, asked for ${actual}$`));
});

it("reads a sparse file at the exact 256 MiB media ceiling with aligned chunks and EOF", async () => {
  const f = fixture();
  const max = 268435456;
  const path = sparse(f, max);
  const head = await f.host.call("files.readBytes", { path, purpose: "media" });
  expect(head).toMatchObject({ offset: 524286, size: max, eof: false });
  expect(head.offset % 3).toBe(0);
  expect(Buffer.from(head.data, "base64").length).toBe(524286);
  const tail = await f.host.call("files.readBytes", { path, purpose: "media", offset: max - 524288 });
  expect(tail).toMatchObject({ offset: max, size: max, eof: true });
  expect(Buffer.from(tail.data, "base64").length).toBe(524288);
  const atEof = await f.host.call("files.readBytes", { path, purpose: "media", offset: max });
  expect(atEof).toEqual({ data: "", offset: max, size: max, eof: true });
  await expect(f.host.call("files.readBytes", { path, purpose: "media", offset: max + 1 })).rejects.toMatchObject({
    wire: { code: "bad_request", reason: "offset_past_end" },
  });
});
