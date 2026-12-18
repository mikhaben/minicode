import { activityGroups, callState, isAgentTool, nativeAgentsForCall, type ActivityStep } from "@minicode/core";
import { isKnownBlock, type Block, type HostSession, type NativeAgent } from "@minicode/protocol";
import { toolAgentStatus, type AgentStatusView } from "./agentStatus";

export type BackgroundCommandRow = Readonly<{ id: string; title: string; state: ReturnType<typeof callState>; view: AgentStatusView }>;
export type BackgroundOutput = ActivityStep & { hasOutput: boolean; output?: string; context: readonly string[] };

/** Native linkage is supplied by an already-owned session, never guessed from command titles. */
export function backgroundCommandRows(blocks: readonly Block[], nativeAgents?: readonly NativeAgent[]): readonly BackgroundCommandRow[] {
  const agents = nativeAgents ? [...nativeAgents] : undefined;
  return blocks.flatMap(block => {
    if (!isKnownBlock(block) || block.role !== "tool" || !block.background || block.agentRun || isAgentTool(block.kind ?? undefined, block.title)
      || (block.callId && nativeAgentsForCall(agents, block.callId).length)) return [];
    const step = activityGroups([block], false)[0]!.steps[0]!;
    const state = callState(block);
    return [{ id: block.id, title: step.title, state, view: toolAgentStatus(state, step) }];
  });
}

/** Only the selected marked block is projected; raw recorded content is not a live-log promise. */
export function backgroundOutput(value: HostSession, blockId: string): BackgroundOutput | undefined {
  const block = value.session.blocks?.find(item => item.id === blockId);
  if (!block || !isKnownBlock(block) || block.role !== "tool" || !backgroundCommandRows([block], value.session.nativeAgents).length) return undefined;
  const step = activityGroups([block], false)[0]!.steps[0]!;
  const unique = (values: readonly (string | null | undefined)[]) => values.filter((item): item is string => item != null && item.length > 0).filter((item, index, all) => all.indexOf(item) === index);
  const context = unique([block.preview?.path, block.preview?.fileName, step.kind === "run" && step.title !== block.title ? block.title : undefined]);
  const recorded = unique([block.preview?.output, block.detail]);
  const detail = unique([...context, ...recorded]).join("\n\n") || undefined;
  return { ...step, detail, context, hasOutput: recorded.length > 0, ...(recorded.length ? { output: recorded.join("\n\n") } : {}) };
}
