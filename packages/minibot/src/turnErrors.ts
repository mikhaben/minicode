import type { AgentTurnView } from '@minicode/core';
import { isKnownBlock, type HostSession } from '@minicode/protocol';

export function distinctErrorDetail(error: NonNullable<AgentTurnView['error']>): string | undefined {
  return error.detail && error.detail !== error.message ? error.detail : undefined;
}

/** Minicode iOS FailedCard's latest-message rule, with the caller's live read state. */
export function retryableTurnId(value: HostSession | undefined, ready: boolean): string | undefined {
  if (!ready || !value || value.status === 'running' || value.session.busy) return undefined;
  return (value.session.blocks ?? []).filter(isKnownBlock).reverse().find(block => block.role === 'user' && !!block.turn)?.id;
}

export function canRetryTurn(turn: AgentTurnView, retryableId: string | undefined): boolean {
  return !!turn.user && !turn.user.wake && retryableId === turn.user.id;
}
