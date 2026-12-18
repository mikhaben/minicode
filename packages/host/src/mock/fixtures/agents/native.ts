import type { KnownBlock, NativeAgent } from "@minicode/protocol";
import { wire } from "../../wire";

export const nativeAgents: NativeAgent[] = ([
  { id: "native-stop", name: "Background reviewer", model: "claude-opus-5-5", effort: "high", profile: "stop_only", availability: "addressable", execution: { id: "exec-stop", state: "running" } },
  { id: "native-read", name: "Read-only reviewer", profile: "read_only", availability: "addressable", execution: { id: "exec-read", state: "running" } },
  { id: "native-wait", name: "Waiting reviewer", profile: "stop_only", availability: "addressable", execution: { id: "exec-wait", state: "waiting" }, interactions: [
    { executionId: "exec-wait", requestId: "native-approval", kind: "approval", title: "Run the focused checks?" },
    { executionId: "exec-wait", requestId: "native-question", kind: "question", title: "Review scope", questions: [{ id: "scope", prompt: "Which scope?", multiSelect: false, allowCustom: true, options: [{ id: "focused", label: "Focused" }] }] },
  ] },
  { id: "native-gone", name: "Disconnected reviewer", profile: "stop_only", availability: "process_gone", execution: { id: "exec-gone", state: "interrupted" } },
  { id: "native-uncertain", name: "Uncertain reviewer", profile: "stop_only", availability: "addressable", execution: { id: "exec-uncertain", state: "running" }, lastOperation: { operationId: "uncertain-stop", action: "stop", actor: { kind: "user" }, at: 0, executionId: "exec-uncertain", admission: "uncertain", reportedBy: "harness", reason: "The process disconnected before confirming the write." } },
  { id: "native-steer", name: "Steerable reviewer", profile: "running_steer", availability: "addressable", execution: { id: "exec-steer", state: "running" } },
  { id: "native-conversation", name: "Conversational reviewer", profile: "direct_conversation", availability: "addressable", execution: { id: "exec-conversation", state: "settled" } },
] satisfies NativeAgent[]).map(agent => wire("NativeAgent", { ...agent, sourceCallIds: [`call-${agent.id}`] }));

/** Synthetic profiles exercise the client contract, not a claim about a live harness version. */
export const nativeBlocks: KnownBlock[] = nativeAgents.map(agent => ({
  id: agent.id, role: "tool", title: agent.name, kind: "agent", callId: agent.sourceCallIds![0],
  status: agent.execution?.state === "settled" || agent.execution?.state === "interrupted" ? "completed" : "in_progress",
  agentRun: { name: agent.name, agentIds: [agent.id], steps: [{ id: `step-${agent.id}`, kind: "message", text: "Reviewing the focused change." }] },
}));
