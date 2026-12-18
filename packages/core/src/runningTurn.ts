/** The block fields the running-turn rule reads; desktop transcript blocks and protocol blocks both fit. */
export type RunningTurnBlock = { role: string; draft?: boolean | null; turn?: { state: string } | null };

export function latestTurnStart(blocks: readonly RunningTurnBlock[]): number {
  let start = -1;
  blocks.forEach((block, index) => {
    if (block.role !== "user") return;
    const steer = !block.turn && !block.draft && start >= 0 && !!blocks[start]!.turn;
    if (!steer) start = index;
  });
  return start;
}

/**
 * Where the running turn starts in `blocks`: the last message that started a turn, while its turn
 * is submitted or running. A steer, a message without a turn of its own sent into a turn that has
 * one, belongs to the turn it steered. A message without a recorded turn, or no message at all,
 * runs while the session is `busy`. -1 when no turn runs; the clients pin only this turn's open
 * requests to the end of the chat.
 */
export function runningTurnStart(blocks: readonly RunningTurnBlock[], busy: boolean): number {
  const start = latestTurnStart(blocks);
  const state = start >= 0 ? blocks[start]!.turn?.state : undefined;
  const running = state ? state === "submitted" || state === "running" : busy;
  return running ? Math.max(start, 0) : -1;
}
