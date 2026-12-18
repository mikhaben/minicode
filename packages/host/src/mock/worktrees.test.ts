import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { configureHost, host } from "../runtime";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

const project = WORLD.demo[0];
let scheduler: ReturnType<typeof createManualScheduler>;
function setup(scenario: "demo" | "stress" = "demo") {
  scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler, validate: createWireValidator() });
  configureHost({ ...source, async call(method, params, options) {
    const result = source.call(method, params, options);
    if (method === "worktrees.remove") {

      await Promise.resolve(); scheduler.advance(0);
    }
    return result;
  } });
}
beforeEach(() => setup());
afterEach(() => vi.restoreAllMocks());

it("lists WORLD worktrees and creates/removes a working copy that agrees with Git and files", async () => {
  const listed = await host.call("worktrees.list", { projectId: project.id });
  expect(listed.worktrees.map(tree => tree.path)).toEqual(project.worktrees!.map(tree => tree.path));
  const created = await host.call("worktrees.create", { projectId: project.id, branch: "mc/test", base: "HEAD", existing: false });
  expect(created).toMatchObject({ dirty: false, isMain: false, branch: "mc/test" });
  expect(await host.call("files.readText", { path: `${created.path}/src/main.ts` })).toMatchObject({ content: 'console.log("Hello, Minicode!");\n' });
  expect(await host.call("git.branches", { cwd: created.path })).toMatchObject({ current: "mc/test" });
  const based = await host.call("worktrees.create", { projectId: project.id, branch: "mc/based", base: project.worktrees![1].branch, existing: false });
  expect(based.head).toBe("b".repeat(40));
  const stop = host.onClientRequest("editorPreflight", () => ({ blockers: [] }));
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path })).toMatchObject({ removed: true, sessionIds: [], projectCwd: project.cwd });
  expect((await host.call("worktrees.list", { projectId: project.id })).worktrees.some(tree => tree.path === created.path)).toBe(false);
  await expect(host.call("files.readText", { path: `${created.path}/src/main.ts` })).rejects.toMatchObject({ wire: { code: "not_found" } });
  stop();
});

it("a folder without Git fails the worktree listing with Git's error and no reason, and lists no branches", async () => {
  const notes = WORLD.demo.find(item => !item.worktrees)!;
  const wire = (call: Promise<unknown>) => call.then(() => undefined, (error: { wire?: { code: string; reason?: string; message: string } }) => error.wire);
  const git = { code: "internal", message: "fatal: not a git repository (or any of the parent directories): .git", retryable: false, uncertain: false };
  expect(await wire(host.call("worktrees.list", { projectId: notes.id }))).toEqual(git);
  expect(await wire(host.call("worktrees.project", { cwd: notes.cwd }))).toEqual(git);
  expect(await host.call("git.branches", { cwd: notes.cwd })).toEqual({ detached: false, branches: [] });
});

it("An editor-preflight reply refuses open files even with force, reserves the path, and rechecks after the answer", async () => {
  const created = await host.call("worktrees.create", { projectId: project.id, branch: "mc/editor", base: "HEAD", existing: false });
  const reservations: string[][] = [];
  const subscription = host.subscribe("worktrees.reservations", {}, { snapshot(value) { reservations.push(value.map(entry => entry.path)); }, event(value) { reservations.push(value.map(entry => entry.path)); } });
  scheduler.advance(0);
  let files: { kind: "editor"; path: string }[] = [{ kind: "editor", path: `${created.path}/src/main.ts` }];
  const stop = host.onClientRequest("editorPreflight", () => ({ blockers: files }));
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path })).toMatchObject({ removed: false, reason: "open_editors", detail: expect.stringContaining(`${created.path}/src/main.ts`) });
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path, force: true })).toMatchObject({ removed: false, reason: "open_editors" });
  files = [];
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path })).toMatchObject({ removed: true });
  scheduler.advance(0);
  expect(reservations).toContainEqual([created.path]); expect(reservations[reservations.length - 1]).toEqual([]);
  stop(); subscription.close();
});

it("a non-answering editor owner refuses at exactly five seconds of mock time", async () => {
  const created = await host.call("worktrees.create", { projectId: project.id, branch: "mc/timeout", base: "HEAD", existing: false });
  let asked!: () => void;
  const requested = new Promise<void>(resolve => { asked = resolve; });
  const stop = host.onClientRequest("editorPreflight", () => { asked(); return new Promise(() => {}); });
  let settled = false;
  const removal = host.call("worktrees.remove", { projectId: project.id, path: created.path }).then(result => { settled = true; return result; });
  await requested;
  scheduler.advance(4999); await Promise.resolve(); expect(settled).toBe(false);
  scheduler.advance(1);
  expect(await removal).toMatchObject({ removed: false, reason: "preflight_timeout", detail: expect.stringContaining("client_request_ms=5000") });
  stop();
});

it("a phone holds no editors, so its removal asks nobody and proceeds", async () => {
  const phone = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator(), clientKind: "mobile" });
  const created = await phone.call("worktrees.create", { projectId: project.id, branch: "mc/phone", base: "HEAD", newBranch: false });
  expect(await phone.call("worktrees.remove", { projectId: project.id, path: created.path, force: false, keepSessions: false })).toMatchObject({ removed: true });
});

it("stress refuses sessions, dirty files and running terminals, while checkRemove leaves session checks to removal", async () => {
  setup("stress");
  const created = await host.call("worktrees.create", { projectId: project.id, branch: "mc/blockers", base: "HEAD", existing: false });
  await host.call("files.writeText", { path: `${created.path}/src/main.ts`, content: "dirty\n" });
  expect(await host.call("worktrees.checkRemove", { projectId: project.id, path: created.path, force: false })).toMatchObject({ removed: false, reason: "dirty" });
  const session = await host.call("sessions.create", { projectId: project.id, worktreeCwd: created.path, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" }, { commandId: "session" });
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path })).toMatchObject({ removed: false, reason: "sessions" });
  const creating = host.call("terminals.create", { cwd: created.path, cols: 80, rows: 24 }, { commandId: "terminal" });
  await Promise.resolve(); scheduler.advance(0);
  const terminal = await creating;
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path })).toMatchObject({ removed: false, reason: "terminals" });
  await host.call("terminals.kill", terminal); scheduler.advance(0);
  const stop = host.onClientRequest("editorPreflight", () => ({ blockers: [] }));
  expect(await host.call("worktrees.remove", { projectId: project.id, path: created.path, force: true, keepSessions: true })).toMatchObject({ removed: true, sessionIds: [session.sessionId], projectCwd: project.cwd });
  let moved: unknown;
  const view = host.subscribe("session", { sessionId: session.sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") moved = sync.value.session; }, event() {} });
  scheduler.advance(0);
  expect(moved).toMatchObject({ cwd: project.cwd, worktreeRemoved: true });
  view.close();
  stop();
});

async function edited(content?: string) {
  const created = await host.call("worktrees.create", { projectId: project.id, branch: "mc/review", base: "HEAD", existing: false });
  if (content != null) await host.call("files.writeText", { path: `${created.path}/src/main.ts`, content });
  const { sessionId } = await host.call("sessions.create", { projectId: project.id, worktreeCwd: created.path, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" }, { commandId: "review-session" });
  let runId = "", approvalId = "";
  const subscription = host.subscribe("session", { sessionId }, { snapshot(sync) { if (sync.kind === "snapshot") runId = sync.value.runId ?? ""; }, event(sync) { if (sync.kind === "delta") { runId = sync.value.runId ?? runId; const block = sync.blocks.find(item => item.role === "tool" && "approval" in item && item.approval); if (block && "approval" in block && block.approval) approvalId = block.approval.requestId; } } });
  scheduler.advance(0);
  await host.call("sessions.send", { sessionId, text: "Make a focused edit" }, { commandId: "edit" }); scheduler.advance(360);
  const before = content ?? (await host.call("files.readText", { path: `${created.path}/src/main.ts` })).content;
  await host.call("sessions.approve", { sessionId, runId, requestId: approvalId, decision: "allow" }, { commandId: "approve" }); scheduler.advance(360);
  subscription.close();
  return { sessionId, cwd: created.path, before };
}

it("a turn's real edit fills HostSession.checkpoint and the review wire methods; Undo restores only owned changes", async () => {
  const f = await edited();
  const changed: unknown[] = [];
  const subscription = host.subscribe("session", { sessionId: f.sessionId }, { snapshot: sync => changed.push(sync), event: sync => changed.push(sync) });
  const stop = () => subscription.close(); scheduler.advance(0);
  expect(await host.call("checkpoints.status", { sessionId: f.sessionId, cwd: f.cwd })).toMatchObject({ files: [{ relative: "src/main.ts", additions: 1, deletions: 0, exact: true, undoable: true }] });
  expect(await host.call("checkpoints.fileDiff", { sessionId: f.sessionId, cwd: f.cwd, relative: "src/main.ts" })).toMatchObject({ original: f.before, current: f.before + "export const ready = true;\n" });
  expect(await host.call("checkpoints.undo", { sessionId: f.sessionId, cwd: f.cwd })).toEqual({ files: [] }); scheduler.advance(0);
  expect((await host.call("git.diffIndex", { cwd: f.cwd })).stagedTotal).toBe(0);
  expect(changed.length).toBeGreaterThan(1);
  expect(await host.call("files.readText", { path: `${f.cwd}/src/main.ts` })).toEqual({ content: f.before });
  stop();
});

it("an outside edit blocks Undo without data loss; Keep dismisses only the review", async () => {
  const f = await edited();
  await host.call("files.writeText", { path: `${f.cwd}/src/main.ts`, content: "outside change\n" });
  expect(await host.call("checkpoints.status", { sessionId: f.sessionId, cwd: f.cwd })).toMatchObject({ files: [{ undoable: false }] });
  await expect(host.call("checkpoints.undo", { sessionId: f.sessionId, cwd: f.cwd })).rejects.toMatchObject({ wire: { reason: "not_undoable" } });
  expect(await host.call("checkpoints.keep", { sessionId: f.sessionId, cwd: f.cwd })).toEqual({ files: [] });
  expect(await host.call("files.readText", { path: `${f.cwd}/src/main.ts` })).toEqual({ content: "outside change\n" });
});

it("a NUL-containing checkpoint exposes a binary diff rather than text or line counts", async () => {
  const f = await edited("binary\0data");
  expect(await host.call("checkpoints.fileDiff", { sessionId: f.sessionId, cwd: f.cwd, relative: "src/main.ts" })).toMatchObject({ binary: true, original: "", current: "" });
  expect(await host.call("checkpoints.status", { sessionId: f.sessionId, cwd: f.cwd })).toMatchObject({ files: [{ additions: 0, deletions: 0 }] });
});

it("an edit crossing max_snapshot_bytes shows tooLarge and cannot be undone", async () => {

  const f = await edited("x".repeat(8 * 1024 * 1024));
  expect(await host.call("checkpoints.fileDiff", { sessionId: f.sessionId, cwd: f.cwd, relative: "src/main.ts" })).toMatchObject({ tooLarge: true, original: "", current: "" });
  expect(await host.call("checkpoints.status", { sessionId: f.sessionId, cwd: f.cwd })).toMatchObject({ files: [{ additions: 0, deletions: 0, undoable: false }] });
  await expect(host.call("checkpoints.undo", { sessionId: f.sessionId, cwd: f.cwd })).rejects.toMatchObject({ wire: { reason: "not_undoable" } });
});
