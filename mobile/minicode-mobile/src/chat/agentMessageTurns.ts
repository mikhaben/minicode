import { agentEnvelope, isAgentReport, isAgentSteer } from '@minicode/core';
import type { AgentMessage, HostSession, QueuedMessage } from '@minicode/protocol';
import { stickyNoteId } from './stickyDelivery';
import type { AgentTurnView, Turn, UserMessageBlock, UserTurnView } from './turns';

export type PendingAgentStatus = 'uncertain' | 'paused' | 'passive' | 'queued' | 'awaiting';
export type AgentQueueControl = { id: string; uncertain: boolean; count?: number };
type AgentPacket = {
  message: AgentMessage;
  pending: boolean;
  status?: PendingAgentStatus;
  discard?: AgentQueueControl;
};
export type FeedUserTurn = UserTurnView & { packet?: AgentPacket };
export type FeedTurn = FeedUserTurn | AgentTurnView;
export type PendingAgentQueue = { message: QueuedMessage; reports: AgentMessage[]; steer: boolean; uncertain: boolean; discardOnPacket?: boolean };

export function pendingAgentStatusLabel(status: PendingAgentStatus): string {
  switch (status) {
    case 'uncertain': return 'Delivery uncertain';
    case 'paused': return 'Paused';
    case 'passive': return 'Passive · next turn';
    case 'queued': return 'Queued for next turn';
    case 'awaiting': return 'Awaiting acceptance';
  }
}

export function feedTurnKey(turn: FeedTurn): string {
  const deliveryId = turn.kind === 'user' ? turn.packet?.message.deliveryId : undefined;
  return deliveryId ? `delivery:${deliveryId}` : turn.id;
}

function isConversation(message: AgentMessage): boolean {
  return !message.automation && (!isAgentReport(message) || (message.coordination != null && message.coordination !== 'unknown'));
}

function isAcknowledged(block: UserMessageBlock): boolean {
  return block.acceptedAt != null || block.turn?.acceptedAt != null;
}

function isTurnActive(state: string | undefined): boolean {
  return state === 'submitted' || state === 'running';
}

const acceptedParts = new WeakMap<UserTurnView, { uncertain: boolean; parts: readonly FeedUserTurn[] }>();

function splitAgentTurn(turn: UserTurnView, messages: AgentMessage[], uncertain: boolean): readonly FeedUserTurn[] {
  const intact = messages.length === turn.block.agentMessages?.length;
  const cached = intact ? acceptedParts.get(turn) : undefined;
  if (cached && cached.uncertain === uncertain) return cached.parts;
  const packets = messages.filter(isConversation);
  if (intact && !packets.length) return [turn];

  const parts: FeedUserTurn[] = [];
  const others = messages.filter(message => !isConversation(message));
  if (others.length) {
    const block = { ...turn.block, agentMessages: others, handoff: packets.length ? undefined : turn.block.handoff };
    const envelope = agentEnvelope(block);
    parts.push({ ...turn, block, envelope, copyText: envelope?.body ?? block.text });
  }
  const acknowledged = isAcknowledged(turn.block);
  const starting = isTurnActive(turn.block.turn?.state);
  const status: PendingAgentStatus = uncertain ? 'uncertain' : 'awaiting';
  const othersHaveBody = others.some(message => !isAgentReport(message));
  for (const [at, message] of packets.entries()) {
    const id = others.length || at ? `${turn.id}:packet:${at}` : turn.id;
    const block = { ...turn.block, agentMessages: [message], handoff: at ? undefined : turn.block.handoff,
      ...(at || othersHaveBody ? { attachments: undefined, noteCard: undefined } : {}) };
    const pending = !acknowledged && (!!message.deliveryId || starting);
    parts.push({
      ...turn,
      id,
      block,
      copyText: message.body,
      packet: { message, pending, ...(pending ? { status } : {}) },
    });
  }
  if (intact) acceptedParts.set(turn, { uncertain, parts });
  return parts;
}

export function agentMessageTurns(turns: readonly Turn[], value: HostSession) {
  const queuedDeliveries = new Set<string>();
  for (const entry of value.session.queuedMessages ?? []) {
    for (const message of entry.agentMessages ?? []) {
      if (message.deliveryId && !stickyNoteId(message)) queuedDeliveries.add(message.deliveryId);
    }
  }
  const blockOwners = new Map<string, { turnId: string; accepted: boolean }>();
  for (const turn of turns) {
    if (turn.kind !== 'user' || !turn.block.agentMessages?.length) continue;
    const accepted = isAcknowledged(turn.block);
    for (const message of turn.block.agentMessages) {
      if (!message.deliveryId || stickyNoteId(message)) continue;
      const prior = blockOwners.get(message.deliveryId);
      if (!prior || (accepted && !prior.accepted)) {
        blockOwners.set(message.deliveryId, { turnId: turn.id, accepted });
      }
    }
  }
  const seen = new Set<string>();
  const fresh = (message: AgentMessage) => {
    const id = message.deliveryId;
    if (!id) return true;
    if (seen.has(id)) return false;
    seen.add(id);
    return true;
  };
  const running = value.status === 'running' || !!value.session.busy;
  let owningTurnTerminal = !running;
  const shown: FeedTurn[] = [];
  let changed = false;
  for (const turn of turns) {
    if (turn.kind !== 'user') {
      shown.push(turn);
      continue;
    }
    if (turn.block.turn != null) {
      owningTurnTerminal = !isTurnActive(turn.block.turn.state);
    } else if (turn.block.startedAt != null) {
      owningTurnTerminal = !running;
    }
    if (!turn.block.agentMessages?.length) {
      shown.push(turn);
      continue;
    }
    const kept = turn.block.agentMessages.filter(message => {
      if (stickyNoteId(message)) return false;
      const id = message.deliveryId;
      if (!id) return true;
      const owner = blockOwners.get(id);
      if (!owner || owner.turnId !== turn.id) return false;
      if (!owner.accepted && queuedDeliveries.has(id)) return false;
      return fresh(message);
    });
    const uncertain = turn.block.turn != null
      ? !isTurnActive(turn.block.turn.state)
      : turn.block.id.endsWith(':context') || owningTurnTerminal;
    const parts = splitAgentTurn(turn, kept, uncertain);
    changed ||= parts.length !== 1 || parts[0] !== turn;
    shown.push(...parts);
  }
  const waiting: FeedUserTurn[] = [];
  const queue: PendingAgentQueue[] = [];
  const paused = value.session.queueStatus === 'paused';
  const addPending = (
    message: AgentMessage,
    id: string,
    status: PendingAgentStatus,
    source?: QueuedMessage,
    discard?: AgentQueueControl,
  ) => {
    const block = { role: 'user' as const, id, text: message.body, attachments: source?.attachments, noteCard: source?.noteCard };
    waiting.push({ kind: 'user', id: `user:${id}`, block, copyText: message.body, noteBlockId: id, packet: { message, pending: true, status, discard } });
  };
  for (const entry of value.session.queuedMessages ?? []) {
    const messages = (entry.agentMessages ?? []).filter(fresh);
    if (!messages.length) continue;
    const uncertain = !!value.session.uncertainQueueIds?.includes(entry.id);
    const steer = !uncertain && isAgentSteer(entry, running);
    const visible = messages.filter(message => !stickyNoteId(message));
    const reports = visible.filter(message => !isConversation(message));
    const packets = visible.filter(isConversation);
    const baseStatus: PendingAgentStatus = uncertain ? 'uncertain' : paused && !steer ? 'paused' : !steer ? 'queued' : 'awaiting';
    const discard = !value.archived && (uncertain || (!running && paused)) ? { id: entry.id, uncertain, count: entry.agentMessages?.length ?? 0 } : undefined;
    for (const [at, message] of packets.entries()) {
      const status: PendingAgentStatus = baseStatus === 'queued' && message.policy === 'passive' ? 'passive' : baseStatus;
      addPending(message, `queue:${entry.id}:${at}`, status, at === 0 && !reports.length ? entry : undefined, at === packets.length - 1 ? discard : undefined);
    }
    queue.push({ message: entry, reports, steer, uncertain, ...(packets.length ? { discardOnPacket: true } : {}) });
  }
  const reports: AgentMessage[] = [];
  for (const [at, message] of (value.session.pendingAgentMessages ?? []).entries()) {
    if (!fresh(message) || stickyNoteId(message)) continue;
    if (isConversation(message)) {
      const status: PendingAgentStatus = message.policy === 'passive' ? 'passive' : paused ? 'paused' : running ? 'awaiting' : 'queued';
      addPending(message, `deferred:${message.deliveryId ?? at}`, status);
    } else reports.push(message);
  }
  return { turns: changed ? shown : turns, waiting, queue, reports };
}
