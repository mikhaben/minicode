import type { NativeAgent, NativeInteraction, NativeOperation } from "@minicode/protocol";
import { AGENT_DONE } from "./agentRows";

export function nativeInteractionLabel(interaction: NativeInteraction): string {
  return interaction.kind === "approval" ? interaction.command ?? interaction.title : interaction.title;
}

export type NativeControls = {
  stop?: { executionId: string };
  steer?: { executionId: string };
  start?: { executionId: string };
  interactions: NativeInteraction[];
  blocked?: "unaddressable" | "process_gone" | "unknown" | "pending";
};

/** Every native subagent the call started or resumed, in the session's order; one call can start several. */
export function nativeAgentsForCall(agents: readonly NativeAgent[] | undefined, callId: string): NativeAgent[] {
  return agents?.filter(agent => agent.sourceCallIds?.includes(callId)) ?? [];
}

/**
 * Which controls a native run's view shows, from its profile and execution alone: Stop while it
 * runs unless the profile is read only, and a message field while a steerable run runs or once a
 * direct conversation's run ended. Whether a shown control can act now is `nativeControls`.
 */
export function nativeRunActions(agent: NativeAgent): { live: boolean; stop: boolean; message: boolean } {
  const state = agent.execution?.state;
  const live = state === "starting" || state === "running" || state === "waiting";
  const controllable = agent.profile !== "read_only" && agent.profile !== "unknown";
  const message = live ? agent.profile === "running_steer" || agent.profile === "direct_conversation"
    : agent.profile === "direct_conversation" && state !== undefined && state !== "unknown";
  return { live, stop: controllable && live, message };
}

/**
 * Starting/running/waiting are live (backend NativeExecutionState::live). Only a requested
 * operation blocks another control; uncertainty permits a fresh operation, not replay of the old
 * write. User interactions are independent first-answer-wins requests, as native admission is.
 */
export function nativeControls(agent: NativeAgent): NativeControls {
  if (agent.availability !== "addressable") return { interactions: [], blocked: agent.availability };
  const execution = agent.execution;
  const operation = agent.lastOperation;
  const controls: NativeControls = { interactions: agent.interactions?.filter(interaction => interaction.kind === "approval" || interaction.kind === "question") ?? [] };
  if (operation?.admission === "requested" &&
      (!operation.executionId || operation.executionId === execution?.id)) return { ...controls, blocked: "pending" };
  if (!execution || agent.profile === "read_only" || agent.profile === "unknown") return controls;
  const target = { executionId: execution.id };
  if (execution.state === "starting" || execution.state === "running" || execution.state === "waiting") {
    controls.stop = target;
    if (agent.profile === "running_steer" || agent.profile === "direct_conversation") controls.steer = target;
  } else if (agent.profile === "direct_conversation" && execution.state !== "unknown") {
    controls.start = target;
  }
  return controls;
}

/** Running rows combine this tag with their renderer's live step ticker, never a static label. */
export type NativeAgentStatus =
  | { kind: "running"; tag?: string; failed: boolean }
  | { kind: "waiting" | "ended" | "unavailable" | "unknown"; label: string; failed: boolean };

function operationWords(operation: NativeOperation | null | undefined): string | undefined {
  if (!operation) return undefined;
  if (operation.admission === "accepted") {
    if (operation.action === "approve" || operation.action === "answer") return undefined;
    if (operation.action === "steer" || operation.action === "start") return operation.actor.kind === "user" ? "Messaged by you" : undefined;
  }
  const action = { stop: "Stop", steer: "Message", start: "Start", approve: "Approval", answer: "Answer", unknown: "Operation" }[operation.action];
  const outcome = { requested: "requested", accepted: "accepted", refused: "refused", uncertain: "uncertain", unknown: "outcome unknown" }[operation.admission];
  return [`${action} ${outcome}`, operation.admission === "refused" || operation.admission === "uncertain" ? operation.reason : undefined].filter(Boolean).join(" · ");
}

/** Shared native row vocabulary; execution observations, not admission, establish completion. */
export function nativeAgentStatus(agent: NativeAgent): NativeAgentStatus {
  const operation = operationWords(agent.lastOperation);
  const failed = agent.lastOperation?.admission === "refused";
  if (agent.availability !== "addressable") {
    const availability = { unaddressable: "Not addressable", process_gone: "Process ended", unknown: "Availability unknown" }[agent.availability];
    return { kind: "unavailable", label: [availability, operation].filter(Boolean).join(" · "), failed };
  }
  const interactions = agent.interactions ?? [];
  if (interactions.some(interaction => interaction.kind === "approval")) return { kind: "waiting", label: "Waiting for approval…", failed: false };
  if (interactions.some(interaction => interaction.kind === "question")) return { kind: "waiting", label: "Asking a question…", failed: false };
  const execution = agent.execution;
  if (execution?.state === "waiting") return { kind: "waiting", label: "Waiting…", failed: false };
  if (execution?.state === "failed") return { kind: "ended", label: "Failed", failed: true };
  if (execution?.state === "running" || execution?.state === "starting") return { kind: "running", ...(operation ? { tag: operation } : {}), failed };
  if (!execution || execution.state === "unknown") return { kind: "unknown", label: "State unknown", failed };
  const label = execution.state === "settled" ? AGENT_DONE : execution.stoppedBy?.kind === "user" ? "Stopped by you" : "Stopped";
  const pending = agent.lastOperation?.admission !== "accepted" ? operation : undefined;
  return { kind: "ended", label: [pending, label].filter(Boolean).join(" · "), failed };
}
