import { groupTurns, type Turn } from '@minicode/core';
import type { Session } from '@minicode/protocol';
import { isStickyDelivery } from './stickyDelivery';

export {
  groupTurns, sentTurn, sentReply, turnCopyText, turnNoteBlockId, openRequest, turnStatus, heldMessages, heldPlace,
  type UserMessageBlock, type TurnRequest, type ReplyPart, type UserTurnView, type AgentEnvelope, type AgentTurnView, type Turn, type TurnNotice,
} from '@minicode/core';

const sessionTurns = new WeakMap<Session, readonly Turn[]>();

export function turnsOfSession(session: Session, previous?: readonly Turn[]): readonly Turn[] {
  const cached = sessionTurns.get(session);
  if (cached) return cached;
  const turns = groupTurns(session.blocks ?? [], session, previous, isStickyDelivery);
  sessionTurns.set(session, turns);
  return turns;
}
