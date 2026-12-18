import { expect, it } from "vitest";
import type { HostSession } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "./index";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

function fixture() {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const project = WORLD.demo[0];
  const snapshot = (sessionId: string) => {
    let value: HostSession | undefined;
    const sub = host.subscribe("session", { sessionId }, {
      snapshot(sync) { if (sync.kind === "snapshot") value = sync.value; },
      event() {},
    });
    scheduler.advance(0);
    sub.close();
    if (!value) throw new Error("The session snapshot did not arrive");
    return value;
  };
  return { host, scheduler, project, snapshot };
}

it("creating and selecting a worktree keeps project cwd and clears pending mode metadata", async () => {
  const { host, project, snapshot } = fixture();
  const tree = await host.call("worktrees.create", { projectId: project.id, branch: "mc/mock-path", base: "HEAD", existing: false });
  const created = await host.call("sessions.create", { projectId: project.id, worktreeCwd: tree.path, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" });
  expect(snapshot(created.sessionId).session).toMatchObject({ cwd: project.cwd, worktreeCwd: tree.path });
  await host.call("sessions.selectWorktree", { sessionId: created.sessionId, mode: "worktree", base: "main" });
  const pending = snapshot(created.sessionId).session;
  expect(pending).toMatchObject({ cwd: project.cwd, workspaceMode: "worktree", worktreeBase: "main" });
  expect(pending.worktreeCwd).toBeUndefined();
  await host.call("sessions.selectWorktree", { sessionId: created.sessionId, worktreePath: tree.path, autoWorktreeBranch: "mc/mock-path" });
  const selected = snapshot(created.sessionId);
  expect(selected.session).toMatchObject({ cwd: project.cwd, worktreeCwd: tree.path });
  expect(selected.session.workspaceMode).toBeUndefined();
  expect(selected.session.worktreeBase).toBeUndefined();
  expect(selected.autoWorktreeBranch).toBe("mc/mock-path");
  await host.call("sessions.selectWorktree", { sessionId: created.sessionId, worktreePath: project.cwd });
  expect(snapshot(created.sessionId).session.worktreeCwd).toBeUndefined();
});

it("a worktree turn exposes its membership and previews files from its execution checkout", async () => {
  const { host, project, snapshot, scheduler } = fixture();
  const tree = await host.call("worktrees.create", { projectId: project.id, branch: "mc/mock-execution", base: "HEAD", existing: false });
  const created = await host.call("sessions.create", { projectId: project.id, worktreeCwd: tree.path, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" });
  const listed = await host.call("worktrees.list", { projectId: project.id });
  expect(listed.worktrees.find(item => item.path === tree.path)?.sessionIds).toContain(created.sessionId);
  await host.call("sessions.send", { sessionId: created.sessionId, text: "Edit this checkout" });
  await expect(host.call("git.checkout", { cwd: tree.path, name: "main" })).rejects.toMatchObject({ wire: { reason: "sessions_running" } });
  scheduler.advance(360);
  const value = snapshot(created.sessionId);
  const read = value.session.blocks?.find(block => block.role === "tool" && block.title === "Read src/main.ts");
  expect(read).toMatchObject({ preview: { path: `${tree.path}/src/main.ts` } });
});
