import { isKnownBlock, type Compaction, type HostSession, type TurnState } from "@minicode/protocol";
import type { AppCommand } from "./skills";

export const COMPACT_COMMAND: AppCommand = {
  kind: "app",
  name: "compact",
  invocation: "compact",
  description: "Summarize older conversation context to free space.",
  source: "monocode",
};

/** Match the standalone composer command without consuming ordinary prompt text. */
export function isCompactCommand(text: string): boolean {
  return /^\s*\/compact\s*$/i.test(text);
}

type CompactionBlock = {
  text: string;
  draft?: boolean | null;
  attachments?: readonly unknown[] | null;
  noteCard?: unknown;
  compaction?: Compaction | null;
  turn?: { state: TurnState } | null;
};

/** The block of a turn the harness ran as a compaction, as the daemon marks it. */
export function isCompactionTurn(block: Pick<CompactionBlock, "draft" | "compaction">): boolean {
  return !block.draft && !!block.compaction;
}

export function isCompactingSession(value: HostSession): boolean {
  if (value.status !== "running" || !value.runId) return false;
  const blocks = value.session.blocks ?? [];
  for (let index = blocks.length - 1; index >= 0; index--) {
    const block = blocks[index]!;
    if (isKnownBlock(block) && block.role === "user" && block.turn?.runId === value.runId) return isCompactionTurn(block);
  }
  return false;
}

/**
 * Whether run `runId` is the daemon's automatic compaction of an idle conversation. Session lists
 * keep such a session idle, as the daemon's own summaries do; a user's `/compact` and real turns
 * still count as work.
 */
export function isAutomaticCompactionRun(
  blocks: readonly (Pick<CompactionBlock, "draft" | "compaction"> & { role: string; turn?: { runId: string } | null })[],
  runId: string | null | undefined,
): boolean {
  return !!runId && blocks.some((block) =>
    block.role === "user" && block.turn?.runId === runId && isCompactionTurn(block) && block.compaction?.origin === "automatic");
}

/** A compaction's block that carries more than the bare command keeps its message. */
export function compactionHasMessage(block: CompactionBlock): boolean {
  return !isCompactCommand(block.text) || !!block.attachments?.length || !!block.noteCard;
}

export function isAutomaticCompactionFailure(block: Pick<CompactionBlock, "draft" | "compaction" | "turn">): boolean {
  return isCompactionTurn(block) && block.compaction?.origin === "automatic" && block.turn?.state === "failed";
}

export function compactionLine(block: CompactionBlock, live: boolean): string | undefined {
  switch (block.turn?.state) {
    case "submitted":
    case "running":
      return undefined;
    case "settled":
      return "Conversation compacted";
    case "failed":
      return "Compaction failed";
    case "stopped":
    case "interrupted":
      return "Compaction stopped";
    default:
      return live ? undefined : "Compaction not confirmed";
  }
}
