import type { Compaction } from "@minicode/protocol";
import { isCompactionTurn } from "./compact";

/** The block fields the edit rule reads; desktop transcript blocks and protocol blocks both fit. */
export type TurnBlock = { role: string; draft?: boolean; noteCard?: unknown; providerTurnId?: string | null; wake?: unknown; compaction?: Compaction | null };

/** The session fields the edit rule reads. */
export type EditableSession = {
  harness: string;
  busy?: boolean;
  inboxAsk?: unknown;
  pendingQuestion?: unknown;
  handoff?: unknown;
  editingQueuedMessageId?: string | null;
  queuedMessages?: readonly unknown[];
};

/** Harnesses that can rewind provider state before resending an edited prompt. */
export function harnessSupportsEditLastTurn(harness: string): boolean {
  return (
    harness === "pi" ||
    harness === "codex" ||
    harness === "opencode"
  );
}

/** Index of the user block that starts the latest turn. */
export function lastUserTurnStartIndex(blocks: readonly TurnBlock[]): number {
  for (let index = blocks.length - 1; index >= 0; index -= 1) {
    const block = blocks[index];
    if (block.role === "user" && !block.draft) return index;
  }
  return -1;
}

export function lastUserTurnBlock<B extends TurnBlock>(blocks: readonly B[]): B | undefined {
  const index = lastUserTurnStartIndex(blocks);
  return index >= 0 ? blocks[index] : undefined;
}

/** Whether the last sent prompt can be edited and resent with `sessions.editLastTurn`. */
export function canEditLastTurn(session: EditableSession, blocks: readonly TurnBlock[]): boolean {
  if (session.inboxAsk || session.busy || session.pendingQuestion || session.handoff) return false;
  if (session.editingQueuedMessageId) return false;
  if ((session.queuedMessages?.length ?? 0) > 0) return false;
  if (!harnessSupportsEditLastTurn(session.harness)) return false;
  const block = lastUserTurnBlock(blocks);
  if (!block || block.draft) return false;
  if (session.harness === "codex" && !block.providerTurnId) return false;
  if (block.noteCard) return false;
  // The daemon refuses a turn nobody typed (`wake_not_editable`, backend W16).
  if (block.wake) return false;
  // A compaction shows as a line, not a prompt to edit.
  if (isCompactionTurn(block)) return false;
  return true;
}
