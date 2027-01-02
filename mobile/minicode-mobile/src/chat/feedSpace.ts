import { isKnownBlock, type AgentMessage } from '@minicode/protocol';
import type { AgentSenders, FeedTurn } from './agentMessageTurns';
import { deliveredAnswers } from './stickyDelivery';

export const FEED_GAP = { label: 6, related: 10, speaker: 24 } as const;

export function shownReports(turn: FeedTurn, rowed?: AgentSenders): readonly AgentMessage[] | undefined {
  if (turn.kind !== 'user' || turn.packet || turn.envelope?.kind !== 'report') return undefined;
  return rowed ? turn.block.agentMessages?.filter(message => !rowed.has(message.from)) : turn.block.agentMessages;
}

export function turnDraws(turn: FeedTurn, rowed?: AgentSenders): boolean {
  if (turn.kind === 'user') return shownReports(turn, rowed)?.length !== 0;
  return !turn.continues || turn.parts.length > 0 || (!turn.continuation && !!(turn.compact || turn.wake))
    || turn.blocks.some(block => isKnownBlock(block) && (block.role === 'system' ? !!block.questionAnswer : block.role === 'user' && deliveredAnswers(block).length > 0));
}

function sideOf(turn: FeedTurn): 'reply' | 'incoming' | 'own' {
  if (turn.kind === 'agent') return 'reply';
  const actor = turn.block.actor ?? turn.block.turn?.provenance?.initiatedBy;
  return turn.packet || turn.envelope || actor?.kind === 'agent' ? 'incoming' : 'own';
}

export function relatedTurns(turns: readonly FeedTurn[], rowed?: AgentSenders): ReadonlySet<string> {
  const related = new Set<string>();
  let above: ReturnType<typeof sideOf> | undefined;
  for (const turn of turns) {
    if (!turnDraws(turn, rowed)) continue;
    const side = sideOf(turn);
    if (side !== 'reply' && side === above && turn.kind === 'user' && !turn.block.handoff) related.add(turn.id);
    above = side;
  }
  return related;
}
