import type { NativeAgent, NativeOperation } from "@minicode/protocol";
import { nativeAgentsForCall, nativeAgentStatus } from "../../src/nativeAgents";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const NATIVE_AGENT: NativeAgent = { id: "native", name: "Reviewer", profile: "stop_only", availability: "addressable", execution: { id: "exec", state: "running" } };
const NATIVE_STEER: NativeOperation = { operationId: "operation", action: "steer", actor: { kind: "user" }, at: 1, executionId: "exec", admission: "accepted", reportedBy: "harness" };
const NATIVE_AGENTS: NativeAgent[] = [
  { ...NATIVE_AGENT, lastOperation: NATIVE_STEER },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "start" } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, actor: { kind: "agent", sessionId: "s1" } } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "approve" } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "stop", admission: "requested" } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "stop", admission: "refused", reason: "The harness is busy" } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "steer", admission: "uncertain", reason: "" } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "unknown", admission: "unknown" } },
  { ...NATIVE_AGENT, interactions: [{ kind: "approval", requestId: "a", title: "Shell", executionId: "exec" }] },
  { ...NATIVE_AGENT, interactions: [{ kind: "question", requestId: "q", title: "Choose", executionId: "exec" }] },
  { ...NATIVE_AGENT, execution: { id: "exec", state: "waiting" } },
  { ...NATIVE_AGENT, execution: { id: "exec", state: "starting" } },
  { ...NATIVE_AGENT, lastOperation: NATIVE_STEER, execution: { id: "exec", state: "failed" } },
  { ...NATIVE_AGENT, execution: { id: "exec", state: "settled" } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "stop" }, execution: { id: "exec", state: "stopped", stoppedBy: { kind: "user" } } },
  { ...NATIVE_AGENT, lastOperation: { ...NATIVE_STEER, action: "stop", admission: "requested" }, execution: { id: "exec", state: "interrupted" } },
  { ...NATIVE_AGENT, execution: { id: "exec", state: "unknown" } },
  { ...NATIVE_AGENT, execution: undefined },
  { ...NATIVE_AGENT, availability: "process_gone" },
  { ...NATIVE_AGENT, availability: "unaddressable", lastOperation: { ...NATIVE_STEER, action: "stop", admission: "refused", reason: "Gone" } },
  { ...NATIVE_AGENT, availability: "unknown" },
];
const NATIVE_CALLS = { agents: [
  { ...NATIVE_AGENT, id: "first", sourceCallIds: ["call-a"] },
  { ...NATIVE_AGENT, id: "other", sourceCallIds: ["call-b"] },
  { ...NATIVE_AGENT, id: "second", sourceCallIds: ["call-c", "call-a"] },
], calls: ["call-a", "call-c", "Reviewer", "call-z"] };

export const NATIVE_AGENT_VECTORS: Record<string, () => string> = {
  "native-agents/status": () => vectorFile(NATIVE_AGENTS.map((agent) => ({ input: { agent }, output: nativeAgentStatus(agent) }))),
  "native-agents/for-call": () => vectorFile(NATIVE_CALLS.calls.map((callId) => ({ input: { agents: NATIVE_CALLS.agents, callId }, output: nativeAgentsForCall(NATIVE_CALLS.agents, callId).map((agent) => agent.id) }))),
};
