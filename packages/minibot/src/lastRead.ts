import type { Turn } from '@minicode/core';

/**
 * Where a feed opens: the first turn that reached this conversation since it was last shown. Own messages never count, a
 * report shows as its sender's pill above the reply it wakes, and a turn the reader saw start and still runs stays followed at the end.
 * A session never shown opens on its last reply, so history from before the first mark isn't all unread. No such turn: the feed's end.
 */
export function firstUnreadTurn(turns: readonly Turn[], seenAt: number | null | undefined): Turn | undefined {
  if (seenAt == null) return [...turns].reverse().find(turn => turn.kind === 'agent');
  return turns.find(turn => turn.kind === 'user'
    ? turn.envelope?.kind === 'message' && (turn.block.startedAt ?? turn.block.acceptedAt ?? turn.block.dispatchedAt ?? 0) > seenAt
    : (turn.startedAt ?? 0) + (turn.durationMs ?? 0) > seenAt);
}
