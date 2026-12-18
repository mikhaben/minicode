import { isKnownBlock, type HostSession, type NativeAgent, type NativeOperationKind } from "@minicode/protocol";
import type { MockContext, MockDomain } from "./state";
import { getSession, saveSession } from "./turns";

function target(ctx: MockContext, sessionId: string, agentId: string): { session: HostSession; agent: NativeAgent } {
  const session = getSession(ctx, sessionId);
  const agent = session.session.nativeAgents?.find(value => value.id === agentId);
  if (!agent) ctx.fail("not_found", "native_agent_not_found", `The session has no native subagent ${agentId}`);
  return { session, agent };
}
function addressable(ctx: MockContext, agent: NativeAgent) {
  if (agent.availability !== "addressable") ctx.fail("unavailable", "native_unavailable", `No process of the session reaches native subagent ${agent.id}`);
}
const live = (agent: NativeAgent) => ["starting", "running", "waiting"].includes(agent.execution?.state ?? "");

function admit(ctx: MockContext, session: HostSession, agent: NativeAgent, executionId: string, action: NativeOperationKind, commandId: string, text?: string) {
  agent.lastOperation = { operationId: commandId, action, actor: { kind: "user" }, at: ctx.scheduler.now(), executionId, admission: "requested", reportedBy: "harness" };
  saveSession(ctx, session);
  ctx.scheduler.setTimeout(() => {
    const current = ctx.slice("sessions").get(session.session.id);
    if (!current) return;
    const next = structuredClone(current);
    const record = next.session.nativeAgents?.find(value => value.id === agent.id);
    if (!record || record.lastOperation?.operationId !== commandId) return;
    record.lastOperation.admission = "accepted";
    if (action === "stop" && record.execution?.id === executionId) {
      record.execution = { ...record.execution, state: "stopped", endedAt: ctx.scheduler.now(), stoppedBy: { kind: "user" } };
      record.interactions = [];
    } else if (action === "start") {
      record.execution = { id: `exec-${commandId}`, state: "running", startedAt: ctx.scheduler.now() };
    } else if ((action === "approve" || action === "answer") && !record.interactions?.length && record.execution) {
      record.execution.state = "running";
    }
    const block = next.session.blocks?.filter(isKnownBlock).find(value => value.role === "tool" && value.callId && record.sourceCallIds?.includes(value.callId));
    if (block?.role === "tool" && block.agentRun) {
      if (action === "stop") block.status = "cancelled";
      if (action === "start") block.status = "in_progress";
      if (text) block.agentRun.steps.push({ id: commandId, kind: "message", text });
    }
    saveSession(ctx, next);
  }, 0);
  return { commandId, sessionId: session.session.id, revision: session.revision };
}

function control(ctx: MockContext, sessionId: string, agentId: string, executionId: string, action: "stop" | "steer" | "start", commandId: string, text?: string) {
  const { session, agent } = target(ctx, sessionId, agentId);
  const offered = action === "stop" ? ["stop_only", "running_steer", "direct_conversation"].includes(agent.profile)
    : action === "steer" ? ["running_steer", "direct_conversation"].includes(agent.profile) : agent.profile === "direct_conversation";
  if (!offered) ctx.fail("unsupported", "native_unsupported", `Native subagent ${agentId} doesn't offer this`);
  addressable(ctx, agent);
  if (agent.execution?.id !== executionId || live(agent) !== (action !== "start")) ctx.fail("conflict", "native_stale", `Execution ${executionId} is not native subagent ${agentId}'s current target`);
  return admit(ctx, session, agent, executionId, action, commandId, text);
}

function reply(ctx: MockContext, sessionId: string, agentId: string, executionId: string, requestId: string, action: "approve" | "answer", commandId: string) {
  const { session, agent } = target(ctx, sessionId, agentId);
  addressable(ctx, agent);
  const interaction = agent.interactions?.find(value => value.requestId === requestId);
  if (!interaction) ctx.fail("conflict", "already_resolved", `Native request ${requestId} is no longer waiting`);
  if (interaction.executionId !== executionId) ctx.fail("conflict", "native_stale", `Request ${requestId} is not execution ${executionId}'s`);
  if (interaction.kind !== (action === "approve" ? "approval" : "question")) ctx.fail("bad_request", "invalid_params", `Wrong response kind for native request ${requestId}`);
  agent.interactions = agent.interactions!.filter(value => value.requestId !== requestId);
  return admit(ctx, session, agent, executionId, action, commandId);
}

export const nativeMethods = {
  "sessions.nativeAgents.stop": (ctx, params, call) => control(ctx, params.sessionId, params.agentId, params.executionId, "stop", call.commandId!),
  "sessions.nativeAgents.message": (ctx, params, call) => {
    if (params.intent === "steer" || params.intent === "start") return control(ctx, params.sessionId, params.agentId, params.executionId, params.intent, call.commandId!, params.text);
    return ctx.fail("bad_request", "invalid_params", "Unknown native message intent");
  },
  "sessions.nativeAgents.approve": (ctx, params, call) => reply(ctx, params.sessionId, params.agentId, params.executionId, params.requestId, "approve", call.commandId!),
  "sessions.nativeAgents.answer": (ctx, params, call) => reply(ctx, params.sessionId, params.agentId, params.executionId, params.requestId, "answer", call.commandId!),
} satisfies MockDomain["methods"];
