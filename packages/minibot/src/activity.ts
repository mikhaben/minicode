import { activityGroups, workItemsOfBlocks, workSummaryLine, type ActivityGroup, type ActivityStep, type AgentTurnView, type ReplyPart } from "@minicode/core";
import { turnAgentStatus, type AgentStatusView } from "./agentStatus";
import { backgroundCommandRows, type BackgroundCommandRow } from "./backgroundTasks";
import type { NativeAgent } from "@minicode/protocol";

/** A settled batch of work: its steps folded under one line, Minicode's summary unless a step failed. */
export type ActivityBatch = { id: string; summary: string; failed: boolean; steps: readonly ActivityStep[] };
/** One thing an agent turn shows, in transcript order: a reply part or a batch of work between parts. */
export type TurnEntry = { kind: "part"; part: ReplyPart } | { kind: "batch"; batch: ActivityBatch } | { kind: "background"; row: BackgroundCommandRow };
/** The trailing work's expandable steps; its words come from the turn's status view. */
export type LiveActivity = { steps: readonly ActivityStep[] };

function batchOf(group: ActivityGroup, blocks: AgentTurnView["blocks"]): ActivityBatch {
  const ids = new Set(group.steps.map(step => step.id));
  const summary = group.failed ? group.summary : workSummaryLine(workItemsOfBlocks(blocks.filter(block => ids.has(block.id))));
  return { id: group.id, summary, failed: group.failed, steps: group.steps };
}

/**
 * An agent turn as the chat shows it: reply parts and settled work batches in the order the agent
 * produced them, then the live batch. A running turn shows its trailing work live unless its reply
 * is streaming (the text shows the work) or it waits on a request. A segment a steer or report
 * follows is settled: only the turn's last segment is live.
 */
export function turnActivity(turn: AgentTurnView, nativeAgents?: readonly NativeAgent[]): { entries: TurnEntry[]; status: AgentStatusView; live?: LiveActivity } {
  const status = turnAgentStatus(turn);
  const running = turn.state === "running" && !turn.continues;
  const at = new Map(turn.blocks.map((block, index) => [block.id, index]));
  const position = (id: string) => at.get(id) ?? turn.blocks.length;
  const rows = backgroundCommandRows(turn.blocks, nativeAgents);
  const ids = new Set(rows.map(row => row.id));
  const groups: ActivityGroup[] = [];
  let segment: AgentTurnView["blocks"][number][] = [];
  for (const block of turn.blocks) {
    if (ids.has(block.id)) { groups.push(...activityGroups(segment, running)); segment = []; }
    else segment.push(block);
  }
  groups.push(...activityGroups(segment, running));
  const entries: (TurnEntry & { at: number })[] = [
    ...turn.parts.map(part => ({ kind: "part" as const, part, at: position(part.id) })),
    ...groups.map(group => ({ kind: "batch" as const, batch: batchOf(group, turn.blocks), at: position(group.id) })),
    ...rows.map(row => ({ kind: "background" as const, row, at: position(row.id) })),
  ].sort((a, b) => a.at - b.at);
  const ordered = entries.map((entry): TurnEntry => entry.kind === "part" ? { kind: "part", part: entry.part } : entry.kind === "background" ? { kind: "background", row: entry.row } : { kind: "batch", batch: entry.batch });
  if (running && !turn.streaming && !turn.requestOpen) {
    const last = ordered[ordered.length - 1];
    if (last?.kind === "batch") ordered.pop();
    return { entries: ordered, status, live: { steps: last?.kind === "batch" ? last.batch.steps : [] } };
  }
  return { entries: ordered, status };
}
