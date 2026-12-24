import { agentEnvelope, isAgentReport, isAgentSteer } from '@minicode/core';
import type { AgentMessage, HostSession, QueuedMessage } from '@minicode/protocol';
import { stickyNoteId } from './stickyDelivery';
import type { AgentTurnView, Turn, UserTurnView } from './turns';

export type AgentQueueControl = { id: string; uncertain: boolean };
type AgentPacket = { message: AgentMessage; pending: boolean; discard?: AgentQueueControl };
export type FeedUserTurn = UserTurnView & { packet?: AgentPacket };
export type FeedTurn = FeedUserTurn | AgentTurnView;
export type PendingAgentQueue = { message: QueuedMessage; reports: AgentMessage[]; steer: boolean; uncertain: boolean; discardOnPacket?: boolean };

export function feedTurnKey(turn: FeedTurn): string {
  const deliveryId = turn.kind === 'user' ? turn.packet?.message.deliveryId : undefined;
  return deliveryId ? `delivery:${deliveryId}` : turn.id;
}

function isConversation(message: AgentMessage): boolean {
  return !message.automation && (!isAgentReport(message) || (message.coordination != null && message.coordination !== 'unknown'));
}

const acceptedParts = new WeakMap<UserTurnView, readonly FeedUserTurn[]>();

function splitAgentTurn(turn: UserTurnView, messages: AgentMessage[]): readonly FeedUserTurn[] {
  const intact = messages.length === turn.block.agentMessages?.length;
  const cached = intact ? acceptedParts.get(turn) : undefined;
  if (cached) return cached;
  const packets = messages.filter(isConversation);
  if (intact && !packets.length) return [turn];

  const parts: FeedUserTurn[] = [];
  const others = messages.filter(message => !isConversation(message));
  if (others.length) {
    const block = { ...turn.block, agentMessages: others, handoff: packets.length ? undefined : turn.block.handoff };
    const envelope = agentEnvelope(block);
    parts.push({ ...turn, block, envelope, copyText: envelope?.body ?? block.text });
  }
  const acknowledged = turn.block.acceptedAt != null || turn.block.turn?.acceptedAt != null;
  const starting = turn.block.turn?.state === 'submitted' || turn.block.turn?.state === 'running';
  const othersHaveBody = others.some(message => !isAgentReport(message));
  for (const [at, message] of packets.entries()) {
    const id = others.length || at ? `${turn.id}:packet:${at}` : turn.id;
    const block = { ...turn.block, agentMessages: [message], handoff: at ? undefined : turn.block.handoff,
      ...(at || othersHaveBody ? { attachments: undefined, noteCard: undefined } : {}) };
    const pending = !acknowledged && (!!message.deliveryId || starting);
    parts.push({ ...turn, id, block, copyText: message.body, packet: { message, pending } });
  }
  if (intact) acceptedParts.set(turn, parts);
  return parts;
}

export function agentMessageTurns(turns: readonly Turn[], value: HostSession) {
  const seen = new Set<string>();
  const fresh = (message: AgentMessage) => {
    const id = message.deliveryId;
    if (!id) return true;
    if (seen.has(id)) return false;
    seen.add(id);
    return true;
  };
  const shown: FeedTurn[] = [];
  let changed = false;
  for (const turn of turns) {
    if (turn.kind !== 'user' || !turn.block.agentMessages?.length) {
      shown.push(turn);
      continue;
    }
    const parts = splitAgentTurn(turn, turn.block.agentMessages.filter(message => fresh(message) && !stickyNoteId(message)));
    changed ||= parts.length !== 1 || parts[0] !== turn;
    shown.push(...parts);
  }
  const waiting: FeedUserTurn[] = [];
  const queue: PendingAgentQueue[] = [];
  const running = value.status === 'running' || !!value.session.busy;
  const addPending = (message: AgentMessage, id: string, source?: QueuedMessage, discard?: AgentQueueControl) => {
    const block = { role: 'user' as const, id, text: message.body, attachments: source?.attachments, noteCard: source?.noteCard };
    waiting.push({ kind: 'user', id: `user:${id}`, block, copyText: message.body, noteBlockId: id, packet: { message, pending: true, discard } });
  };
  for (const entry of value.session.queuedMessages ?? []) {
    const messages = (entry.agentMessages ?? []).filter(fresh);
    if (!messages.length) continue;
    const uncertain = !!value.session.uncertainQueueIds?.includes(entry.id);
    const steer = !uncertain && isAgentSteer(entry, running);
    const visible = messages.filter(message => !stickyNoteId(message));
    const reports = visible.filter(message => !isConversation(message));
    const packets = visible.filter(isConversation);
    const discard = !value.archived && (uncertain || (!running && value.session.queueStatus === 'paused')) ? { id: entry.id, uncertain } : undefined;
    for (const [at, message] of packets.entries()) {
      addPending(message, `queue:${entry.id}:${at}`, at === 0 && !reports.length ? entry : undefined, at === packets.length - 1 ? discard : undefined);
    }
    queue.push({ message: entry, reports, steer, uncertain, ...(packets.length ? { discardOnPacket: true } : {}) });
  }
  const reports: AgentMessage[] = [];
  for (const [at, message] of (value.session.pendingAgentMessages ?? []).entries()) {
    if (!fresh(message) || stickyNoteId(message)) continue;
    if (isConversation(message)) addPending(message, `deferred:${message.deliveryId ?? at}`);
    else reports.push(message);
  }
  return { turns: changed ? shown : turns, waiting, queue, reports };
}
