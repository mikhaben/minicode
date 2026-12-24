import { describe, expect, it } from "vitest";
import type { HostSession, TurnState } from "@minicode/protocol";
import { activeRun, approvalRequest, planCancel, runningTurnHarness } from "./sessionRequests";

function session(status: HostSession["status"], turn?: TurnState, backgroundTasks?: string[]): HostSession {
  return {
    app: "minibot", projectId: "p1", revision: 3, createdAt: 1, updatedAt: 2, status, runId: turn ? "r1" : undefined,
    session: {
      id: "s", cwd: "/tmp/p", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", title: "s",
      blocks: turn ? [{ id: "u1", role: "user", text: "Go", turn: { runId: "r1", state: turn } }] : [], ...(backgroundTasks ? { backgroundTasks } : {}),
    },
  };
}

it("shows the literal approval command rather than its inferred label or bare tool name", () => {
  const command = "find /work -name '*.md' -delete";
  const block = { id: "t", role: "tool" as const, title: "Find *.md", kind: "Bash", approval: { requestId: "a" }, preview: { kind: "shell" as const, command } };
  expect(approvalRequest(block, "r", "/work")?.command).toBe(command);
  expect(approvalRequest({ ...block, preview: { kind: "shell" }, title: "Bash" }, "r", "/work")?.command).toBeUndefined();
  expect(approvalRequest({ ...block, preview: { kind: "shell", command: command.repeat(100) } }, "r", "/work")?.command).toBe(command.repeat(100));
  expect(approvalRequest({ ...block, title: "Edit", preview: { kind: "write", path: "/work/src/x.ts" } }, "r", "/work")).toMatchObject({ title: "Edit src/x.ts" });
  expect(approvalRequest({ ...block, title: "Read", preview: { kind: "read", path: "/work/src/x.ts" } }, "r", "/work")?.command).toBeUndefined();
});

it("finds the last matching run behind a steer without visiting older turns", () => {
  let olderReads = 0;
  const value = session("running", "running");
  const user = { ...value.session.blocks![0], turnModel: { harness: "codex", id: "codex:model", name: "Codex" } };
  const history = Array.from({ length: 400 }, (_, index) => ({
    id: `older-${index}`, get role() { olderReads++; return "assistant" as const; }, text: "Earlier output",
  }));
  value.session.blocks = [...history, user, { id: "steer", role: "user", text: "Keep going" }];
  expect(activeRun(value)).toBe("r1");
  expect(runningTurnHarness(value)).toBe("codex");
  expect(olderReads).toBe(0);
  value.session.blocks.push(session("running", "settled").session.blocks![0]!);
  expect(activeRun(value)).toBeUndefined();
  expect(runningTurnHarness(value)).toBeUndefined();
});

// Plan 2026-10-26-minibot-polish, task 2.2. Defects: Stop cancels a settled run id (the raw
// `runId` is the running or last turn's), Stop all loses `agents`, or idle background work can't be stopped.
describe("planCancel", () => {
  it.each<[string, HostSession, boolean, unknown]>([
    ["Stop all", session("running", "running"), true, { sessionId: "s", agents: true }],
    ["a running turn", session("running", "running"), false, { sessionId: "s", runId: "r1" }],
    ["a submitted turn", session("running", "submitted"), false, { sessionId: "s", runId: "r1" }],
    ["a settled turn", session("idle", "settled"), false, undefined],
    ["a settled turn with background commands", session("idle", "settled", ["pnpm dev"]), false, { sessionId: "s" }],
    ["an idle session", session("idle"), false, undefined],
  ])("%s", (_case, value, all, expected) => {
    expect(planCancel(value, all)).toEqual(expected);
  });
});
