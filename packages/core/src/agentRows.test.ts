import { describe, expect, it } from "vitest";
import type { HostSessionSummary } from "@minicode/protocol";
import { agentRowStatus, agentRowTime, isAgentReport, reportStatus } from "./index";

type Row = Parameters<typeof agentRowTime>[0];
const row: Row = { createdAt: 1_000, status: "idle" };

describe("agentRowTime", () => {
  it.each([
    { name: "waiting", fields: { status: "running", needsInput: true } },
  ] as const)("a $name child uses the recorded turn's start instead of its creation time", ({ fields }) => {
    const child = { ...row, ...fields };
    expect(agentRowTime(child)).toEqual({ at: 1_000 });
    expect(agentRowTime({ ...child, latestTurn: { runId: "r", state: "running", startedAt: 3_000 } })).toEqual({ at: 3_000 });
  });

  it("does not date an idle child's Undo hold from its previous turn or creation", () => {
    const held: Row = { createdAt: 1_000, status: "idle", sending: true,
      latestTurn: { runId: "previous", state: "settled", startedAt: 3_000, endedAt: 5_000 } };
    expect(agentRowStatus(held)).toEqual({ kind: "sending", label: "Sending…" });
    expect(agentRowTime(held)).toEqual({});
    expect(agentRowTime({ ...held, latestTurn: undefined })).toEqual({});
  });

  it.each([{ status: "running" }, { backgroundTasks: 1 }, { backgroundTasks: 1, backgroundAgents: 1 }] as const)("does not invent a running/background turn's start from session creation", fields => {
    const child: Row = { ...row, ...fields, latestTurn: { runId: "r", state: "running", startedAt: 3_000 } };
    expect(agentRowTime(child)).toEqual({ at: 3_000 });
    expect(agentRowTime({ ...child, latestTurn: { runId: "r", state: "running" } })).toEqual({});
  });

  it("does not mistake session age for the latest turn's duration or fill in unrecorded boundaries", () => {
    const child: Row = { ...row, latestTurn: { runId: "r", state: "settled", startedAt: 4_000, endedAt: 6_000 } };
    expect(agentRowTime(child)).toEqual({ at: 6_000, workedMs: 2_000 });
    expect(agentRowTime({ ...child, latestTurn: { runId: "r", state: "settled" } })).toEqual({});
    expect(agentRowTime(row)).toEqual({});
  });
});

describe("intervention-aware agent rows", () => {
  const userTurn = { runId: "user", state: "running" as const, startedAt: 4_000, lastUserInputAt: 4_500, provenance: { initiatedBy: { kind: "user" as const }, exchangeId: "user" } };
  it("does not report the user's child turn as completion of the parent's task", () => {
    expect(agentRowStatus({ status: "running", latestTurn: userTurn })).toEqual({ kind: "running", tag: "Messaged by you" });
    expect(agentRowTime({ status: "running", latestTurn: userTurn })).toEqual({ at: 4_500 });
    expect(agentRowTime({ status: "running", latestTurn: { ...userTurn, lastUserInputAt: undefined } })).toEqual({});
    expect(agentRowStatus({ backgroundTasks: 1, latestTurn: { ...userTurn, state: "settled" } })).toMatchObject({ kind: "background", tag: "Messaged by you" });
    expect(agentRowTime({ backgroundTasks: 1, latestTurn: { ...userTurn, state: "settled" } })).toEqual({ at: 4_000 });
    expect(agentRowStatus({ latestTurn: { ...userTurn, state: "settled" } })).toMatchObject({ kind: "ended", outcome: "answered", label: "Answered you" });
    expect(agentRowStatus({ latestTurn: { ...userTurn, state: "stopped", stoppedBy: { kind: "user" } } })).toMatchObject({ outcome: "stopped", label: "Stopped by you" });
    expect(agentRowStatus({ latestTurn: { ...userTurn, state: "interrupted", stoppedBy: { kind: "daemon" } } })).toMatchObject({ label: "Stopped" });
  });
  it("does not let settings or archive hide a failure, or an intervention tag hide a request", () => {
    const changed: Row = { latestTurn: userTurn, lastUserChange: { at: 5_000, changes: [{ kind: "model", to: "m" }] }, archived: true };
    expect(agentRowStatus({ ...changed, needsInput: true, attention: { kind: "question", title: "Choose" } })).toEqual({ kind: "waiting", label: "Asking a question…" });
    expect(agentRowStatus({ ...changed, latestTurn: { ...userTurn, state: "failed" } })).toMatchObject({ label: "Failed", failed: true });
    expect(agentRowStatus(changed)).toMatchObject({ label: "Archived by you" });
    expect(agentRowTime(changed)).toEqual({});
  });
  // Plan 2026-10-30-auto-archive, Label. Defect: a job's or an agent's archive reads as the user's.
  it.each([
    [undefined, "Archived by you"],
    [null, "Archived by you"],
    [{ kind: "user" }, "Archived by you"],
    [{ kind: "daemon" }, "Archived automatically"],
    [{ kind: "agent", sessionId: "parent" }, "Archived by an agent"],
    [{ kind: "automation" }, "Archived"],
  ] as const)("archivedBy %j reads %s", (archivedBy, label) => {
    expect(agentRowStatus({ archived: true, archivedBy })).toMatchObject({ outcome: "archived", label });
  });
  it.each([
    [[{ kind: "model", to: "m" }], "Model changed by you"],
    [[{ kind: "modelSetting", key: "reasoningEffort", to: "high" }], "Effort changed by you"],
    [[{ kind: "runtimeMode", to: "full-access" }], "Access changed by you"],
    [[{ kind: "harness", from: "claude", to: "pi" }, { kind: "model", from: "claude:opus-5-5", to: "pi:default" }, { kind: "modelSetting", key: "effort", from: "high" }], "Switched to Pi by you"],
    [[{ kind: "model", to: "m" }, { kind: "runtimeMode", to: "auto" }], "Settings changed by you"],
  ] as const)("does not lose the configure action's words or clock for %j", (changes, label) => {
    const changed: Row = { status: "running", latestTurn: userTurn, lastUserChange: { at: 5_000, changes: [...changes] } };
    expect(agentRowStatus(changed)).toEqual({ kind: "running", tag: label });
    expect(agentRowTime(changed)).toEqual({ at: 5_000 });
    expect(agentRowStatus({ ...changed, status: "idle", latestTurn: { ...userTurn, state: "settled", endedAt: 4_500 } })).toMatchObject({ outcome: "changed", label });
    expect(agentRowStatus({ status: "running", latestTurn: { ...userTurn, lastUserInputAt: undefined, provenance: { initiatedBy: { kind: "agent", sessionId: "parent" }, exchangeId: "parent" } } })).toEqual({ kind: "running" });
  });
  it("does not invent a deleted child's action time or imply a live turn", () => {
    const tombstone = { title: "Deleted", deletedAt: 9_000, deletedBy: { kind: "user" as const }, affected: 0 };
    expect(agentRowStatus({ tombstone })).toMatchObject({ outcome: "deleted", label: "Deleted by you" });
    expect(agentRowTime({ tombstone })).toEqual({ at: 9_000 });
  });
  it("dates a user steer from its accepted-input clock without changing the task's initiator", () => {
    const child: Row = { status: "running", latestTurn: { ...userTurn, lastUserInputAt: 6_000, provenance: { initiatedBy: { kind: "agent", sessionId: "parent" }, exchangeId: "task" } }, lastUserChange: { at: 5_000, changes: [{ kind: "model" }] } };
    expect(agentRowStatus(child)).toEqual({ kind: "running", tag: "Messaged by you" });
    expect(agentRowTime(child)).toEqual({ at: 6_000 });
    expect(agentRowTime({ ...child, needsInput: true })).toEqual({ at: 4_000 });
    expect(agentRowStatus({ ...child, status: "idle", lastUserChange: undefined, latestTurn: { ...child.latestTurn!, state: "settled", endedAt: 7_000 } })).toMatchObject({ outcome: "done", label: "Done" });
  });
  it("dates archive from its own action clock, not a later running turn or settings save", () => {
    expect(agentRowTime({ status: "running", latestTurn: userTurn, archived: true, archivedAt: 8_000, lastUserChange: { at: 9_000, changes: [{ kind: "model" }] } })).toEqual({ at: 8_000 });
  });
});

it("does not render a user notice as a conversational bubble or mislabel a user-directed outcome", () => {
  expect(isAgentReport({ kind: "notice" })).toBe(true);
  expect(reportStatus({ kind: "notice", action: "configure", change: { kind: "modelSetting", key: "effort", to: "high" } })).toEqual({ label: "Effort changed by you", failed: false });
  expect(reportStatus({ kind: "outcome", status: "settled", origin: { kind: "user" } })).toEqual({ label: "Answered you", failed: false });
  expect(reportStatus({ kind: "outcome", status: "stopped", stoppedBy: { kind: "user" } })).toEqual({ label: "Stopped by you", failed: false });
  expect(reportStatus({ kind: "outcome", status: "stopped", stoppedBy: { kind: "unknown" } })).toEqual({ label: "Stopped", failed: false });
  expect(reportStatus({ kind: "notice", action: "unknown" })).toBeUndefined();
});

it.each([
  ["settled", "done"],
  ["failed", "failed"],
  ["stopped", "stopped"],
  ["interrupted", "stopped"],
] as const)("a %s turn has a typed %s outcome so status does not depend on its label", (state, outcome) => {
  const child: Pick<HostSessionSummary, "latestTurn"> = { latestTurn: { runId: "r", state } };
  expect(agentRowStatus(child)).toMatchObject({ kind: "ended", outcome });
});
