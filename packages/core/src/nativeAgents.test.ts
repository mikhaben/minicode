import { describe, expect, it } from "vitest";
import type { NativeAgent } from "@minicode/protocol";
import { nativeAgentsForCall, nativeAgentStatus, nativeControls, nativeRunActions, nativeInteractionLabel } from "./index";

const agent: NativeAgent = { id: "native", name: "Reviewer", profile: "stop_only", availability: "addressable", execution: { id: "exec", state: "running" } };

it("shows an approval's literal command without cutting it or treating a question as a command", () => {
  const command = "find /work -name '*.md' -delete\n".repeat(20);
  const interaction = { kind: "approval" as const, requestId: "a", executionId: "e", title: "Find *.md", command };
  expect(nativeInteractionLabel(interaction)).toBe(command);
  expect(nativeInteractionLabel({ ...interaction, command: undefined, title: "Shell" })).toBe("Shell");
  expect(nativeInteractionLabel({ ...interaction, kind: "question" })).toBe("Find *.md");
});

it("does not target a similarly named subagent without its authoritative source-call link", () => {
  const first = { ...agent, id: "first", sourceCallIds: ["call-a"] };
  const second = { ...agent, id: "second", sourceCallIds: ["call-b", "call-resume"] };
  expect(nativeAgentsForCall([first, second], "call-resume")).toEqual([second]);
  expect(nativeAgentsForCall([first, second], "Reviewer")).toEqual([]);
  expect(nativeAgentsForCall(undefined, "call-a")).toEqual([]);
});

// Defects: one call's second native child goes missing, or a child is matched by its name.
it("lists every native subagent one call started, in their order, by source-call link only", () => {
  const first = { ...agent, id: "first", sourceCallIds: ["call-a"] };
  const second = { ...agent, id: "second", sourceCallIds: ["call-b", "call-a"] };
  const other = { ...agent, id: "other", sourceCallIds: ["call-c"] };
  expect(nativeAgentsForCall([first, other, second], "call-a")).toEqual([first, second]);
  expect(nativeAgentsForCall([first, second], "Reviewer")).toEqual([]);
  expect(nativeAgentsForCall(undefined, "call-a")).toEqual([]);
});

// Defects: Stop shows for a profile that can't stop, or a message field for one that can't take
// messages; a direct conversation offers a message before its execution is known (Minicode's
// SubagentTabView and NativeRunComposer rules).
describe("nativeRunActions", () => {
  it.each([
    ["stop_only", "running", { live: true, stop: true, message: false }],
    ["running_steer", "starting", { live: true, stop: true, message: true }],
    ["direct_conversation", "waiting", { live: true, stop: true, message: true }],
    ["read_only", "running", { live: true, stop: false, message: false }],
    ["unknown", "running", { live: true, stop: false, message: false }],
    ["stop_only", "settled", { live: false, stop: false, message: false }],
    ["running_steer", "failed", { live: false, stop: false, message: false }],
    ["direct_conversation", "settled", { live: false, stop: false, message: true }],
    ["direct_conversation", "unknown", { live: false, stop: false, message: false }],
  ] as const)("a %s run that is %s", (profile, state, expected) => {
    expect(nativeRunActions({ ...agent, profile, execution: { id: "exec", state } })).toEqual(expected);
  });
  it("offers nothing before the harness reports an execution", () => {
    expect(nativeRunActions({ ...agent, profile: "direct_conversation", execution: null })).toEqual({ live: false, stop: false, message: false });
  });
});

describe("nativeAgentStatus", () => {
  const operation = { operationId: "operation", action: "steer" as const, actor: { kind: "user" as const }, at: 1, executionId: "exec", admission: "accepted" as const, reportedBy: "harness" as const };
  it("labels accepted native input as the user's message without replacing the live ticker with admission words", () => {
    expect(nativeAgentStatus({ ...agent, lastOperation: operation })).toEqual({ kind: "running", tag: "Messaged by you", failed: false });
    expect(nativeAgentStatus({ ...agent, lastOperation: { ...operation, action: "start" } })).toEqual({ kind: "running", tag: "Messaged by you", failed: false });
    expect(nativeAgentStatus({ ...agent, lastOperation: { ...operation, actor: { kind: "unknown" } } })).toEqual({ kind: "running", failed: false });
  });
  it.each(["approve", "answer"] as const)("does not add a %s tag after the user resolves a request", action => {
    expect(nativeAgentStatus({ ...agent, lastOperation: { ...operation, action } })).toEqual({ kind: "running", failed: false });
  });
  it.each([["approval", "Waiting for approval…"], ["question", "Asking a question…"]] as const)("uses the %s request's words instead of an intervention tag", (kind, label) => {
    expect(nativeAgentStatus({ ...agent, lastOperation: operation, interactions: [{ kind, requestId: "request", title: "Choose", executionId: "exec" }] })).toEqual({ kind: "waiting", label, failed: false });
  });
  it.each(["requested", "accepted", "refused", "uncertain"] as const)("does not call a Stop %s admission a stopped execution", admission => {
    expect(nativeAgentStatus({ ...agent, lastOperation: { ...operation, action: "stop", admission } })).toEqual({ kind: "running", tag: `Stop ${admission}`, failed: admission === "refused" });
  });
  it("keeps failure, actual user Stop and unavailable outcomes authoritative", () => {
    expect(nativeAgentStatus({ ...agent, lastOperation: operation, execution: { id: "exec", state: "failed" } })).toEqual({ kind: "ended", label: "Failed", failed: true });
    expect(nativeAgentStatus({ ...agent, lastOperation: { ...operation, action: "stop" }, execution: { id: "exec", state: "stopped", stoppedBy: { kind: "user" } } })).toEqual({ kind: "ended", label: "Stopped by you", failed: false });
    expect(nativeAgentStatus({ ...agent, availability: "process_gone" })).toEqual({ kind: "unavailable", label: "Process ended", failed: false });
  });
});

describe("nativeControls", () => {
  it.each(["read_only", "unknown"] as const)("does not expose Stop or messaging for a %s profile", profile => {
    expect(nativeControls({ ...agent, profile })).toEqual({ interactions: [] });
  });
  it.each(["starting", "running", "waiting"] as const)("targets the %s execution, not the parent, with only its profile's controls", state => {
    const live = { ...agent, execution: { id: "exec", state } };
    expect(nativeControls(live)).toEqual({ stop: { executionId: "exec" }, interactions: [] });
    for (const profile of ["running_steer", "direct_conversation"] as const) {
      expect(nativeControls({ ...live, profile })).toEqual({ stop: { executionId: "exec" }, steer: { executionId: "exec" }, interactions: [] });
    }
  });
  it.each(["settled", "stopped", "failed", "interrupted"] as const)("does not turn a steer into a start after %s", state => {
    const ended = { ...agent, execution: { id: "exec", state } };
    expect(nativeControls({ ...ended, profile: "running_steer" })).toEqual({ interactions: [] });
    expect(nativeControls({ ...ended, profile: "direct_conversation" })).toEqual({ start: { executionId: "exec" }, interactions: [] });
  });
  it("does not guess that a missing or unknown execution has ended", () => {
    expect(nativeControls({ ...agent, profile: "direct_conversation", execution: null })).toEqual({ interactions: [] });
    expect(nativeControls({ ...agent, profile: "direct_conversation", execution: { id: "exec", state: "unknown" } })).toEqual({ interactions: [] });
  });
  it.each(["unaddressable", "process_gone", "unknown"] as const)("does not send any control or answer while %s", availability => {
    expect(nativeControls({ ...agent, availability, interactions: [{ executionId: "exec", requestId: "q", kind: "question", title: "Choose" }] })).toEqual({ interactions: [], blocked: availability });
  });
  it("does not repeat a requested operation but does not block a newer execution", () => {
    const admission = "requested" as const;
    const lastOperation = { operationId: "operation", action: "stop" as const, actor: { kind: "user" as const }, at: 1, executionId: "exec", admission, reportedBy: "harness" as const };
    expect(nativeControls({ ...agent, lastOperation })).toEqual({ interactions: [], blocked: "pending" });
    expect(nativeControls({ ...agent, lastOperation, execution: { id: "new-exec", state: "running" } })).toEqual({ stop: { executionId: "new-exec" }, interactions: [] });
    expect(nativeControls({ ...agent, lastOperation: { ...lastOperation, admission: "refused" } }).stop).toEqual({ executionId: "exec" });
  });
  it("does not freeze a native execution after uncertainty or hide its independent requests while another operation is pending", () => {
    const interaction = { executionId: "exec", requestId: "approval", kind: "approval" as const, title: "Allow?" };
    const lastOperation = { operationId: "operation", action: "stop" as const, actor: { kind: "user" as const }, at: 1, executionId: "exec", admission: "uncertain" as const, reportedBy: "harness" as const };
    expect(nativeControls({ ...agent, interactions: [interaction], lastOperation })).toEqual({ stop: { executionId: "exec" }, interactions: [interaction] });
    expect(nativeControls({ ...agent, interactions: [interaction], lastOperation: { ...lastOperation, admission: "requested" } })).toEqual({ interactions: [interaction], blocked: "pending" });
  });
  it("keeps native interactions answerable with an idle owner, independent of the Stop/message profile", () => {
    const approval = { executionId: "exec", requestId: "a", kind: "approval" as const, title: "Run command?" };
    const question = { executionId: "exec", requestId: "q", kind: "question" as const, title: "Choose" };
    expect(nativeControls({ ...agent, profile: "read_only", interactions: [approval, question, { ...question, requestId: "future", kind: "unknown" }] })).toEqual({ interactions: [approval, question] });
  });
});
