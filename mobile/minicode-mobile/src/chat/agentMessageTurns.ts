import { agentEnvelope, isAgentReport, isAgentSteer, localDay, talkPreview, talkTone } from '@minicode/core';
import type { AgentMessage, HostSession, QueuedMessage } from '@minicode/protocol';
import { stickyNoteId } from './stickyDelivery';
import type { AgentTurnView, Turn, UserMessageBlock, UserTurnView } from './turns';

export type PendingAgentStatus = 'uncertain' | 'paused' | 'passive' | 'queued' | 'awaiting';
export type AgentQueueControl = { ids: readonly string[]; count: number };
export type AgentTalkMessage = Pick<AgentMessage, 'to' | 'body'> & Partial<Omit<AgentMessage, 'to' | 'body'>>;
export type AgentTalkPart = { message: AgentTalkMessage; block: Pick<UserMessageBlock, 'id' | 'text' | 'attachments' | 'noteCard'> };
export type AgentTalkHeading = { paused?: boolean; discard?: AgentQueueControl };
export type AgentTalkPacket = {
  talks: readonly AgentTalkPart[];
  pending: boolean;
  status?: PendingAgentStatus;
  discard?: AgentQueueControl;
  heading?: AgentTalkHeading;
};
export type FeedUserTurn = UserTurnView & { packet?: AgentTalkPacket };
type PacketTurn = UserTurnView & { packet: AgentTalkPacket };
export type FeedTurn = FeedUserTurn | AgentTurnView;
export type PendingAgentQueue = { message: QueuedMessage; envelopes: AgentMessage[]; steer: boolean; uncertain: boolean; discard?: AgentQueueControl };
export type AgentSenders = ReadonlySet<string>;

const NO_SENDERS: AgentSenders = new Set();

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
  const deliveryId = turn.kind === 'user' ? turn.packet?.talks[0]?.message.deliveryId : undefined;
  return deliveryId ? `delivery:${deliveryId}` : turn.id;
}

function isCoordinated(message: AgentMessage): boolean {
  return message.coordination != null && message.coordination !== 'unknown';
}

function isTalk(message: AgentMessage): boolean {
  return !message.automation && (!isAgentReport(message) || message.kind === 'outcome' || isCoordinated(message));
}

function onAgentRow(message: AgentMessage, rowed: AgentSenders): boolean {
  return isAgentReport(message) && !message.automation && !isCoordinated(message) && rowed.has(message.from);
}

function isAcknowledged(block: UserMessageBlock): boolean {
  return block.acceptedAt != null || block.turn?.acceptedAt != null;
}

function isTurnActive(state: string | undefined): boolean {
  return state === 'submitted' || state === 'running';
}

const acceptedParts = new WeakMap<UserTurnView, { uncertain: boolean; rowed: AgentSenders; parts: readonly FeedUserTurn[] }>();

function splitAgentTurn(turn: UserTurnView, messages: AgentMessage[], uncertain: boolean, rowed: AgentSenders): readonly FeedUserTurn[] {
  const intact = messages.length === turn.block.agentMessages?.length;
  const cached = intact ? acceptedParts.get(turn) : undefined;
  if (cached && cached.uncertain === uncertain && cached.rowed === rowed) return cached.parts;
  const talks = messages.filter(message => isTalk(message) && !onAgentRow(message, rowed));
  if (intact && !talks.length) return [turn];

  const parts: FeedUserTurn[] = [];
  const others = messages.filter(message => !isTalk(message));
  if (others.length) {
    const block = { ...turn.block, agentMessages: others, handoff: talks.length ? undefined : turn.block.handoff };
    const envelope = agentEnvelope(block);
    parts.push({ ...turn, block, envelope, copyText: envelope?.body ?? block.text });
  }
  const acknowledged = isAcknowledged(turn.block);
  const starting = isTurnActive(turn.block.turn?.state);
  const status: PendingAgentStatus = uncertain ? 'uncertain' : 'awaiting';
  const othersHaveBody = others.some(message => !isAgentReport(message));
  for (const [at, message] of talks.entries()) {
    const id = others.length || at ? `${turn.id}:packet:${at}` : turn.id;
    const block = { ...turn.block, agentMessages: [message], handoff: at ? undefined : turn.block.handoff,
      ...(at || othersHaveBody ? { attachments: undefined, noteCard: undefined } : {}) };
    const pending = !acknowledged && (!!message.deliveryId || starting);
    parts.push({
      ...turn,
      id,
      block,
      copyText: talkPreview(message.body),
      packet: { talks: [{ message, block }], pending, ...(pending ? { status } : {}) },
    });
  }
  if (intact) acceptedParts.set(turn, { uncertain, rowed, parts });
  return parts;
}

const joinedTurns = new WeakMap<PacketTurn, { members: readonly PacketTurn[]; joined: PacketTurn }>();

function joinSender(members: readonly PacketTurn[]): PacketTurn {
  const first = members[0]!, newest = members.at(-1)!;
  if (members.length === 1) return first;
  const cached = joinedTurns.get(first);
  if (cached?.members.length === members.length && cached.members.every((turn, at) => turn === members[at])) return cached.joined;
  const discard = members.find(turn => turn.packet.discard)?.packet.discard;
  const joined = { ...first, copyText: newest.copyText, packet: { ...newest.packet, discard, talks: members.flatMap(turn => turn.packet.talks) } };
  joinedTurns.set(first, { members, joined });
  return joined;
}

const isPacketTurn = (turn: FeedTurn): turn is PacketTurn => turn.kind === 'user' && !!turn.packet;
const sentDay = ({ block }: UserTurnView) => {
  const at = block.startedAt ?? block.acceptedAt ?? block.dispatchedAt;
  return at == null ? undefined : localDay(at);
};

function drawsNothing(turn: FeedTurn, rowed: AgentSenders): boolean {
  if (turn.kind === 'agent') return !!turn.continues && !!turn.continuation && !turn.blocks.length;
  return !!turn.block.agentMessages?.length && turn.block.agentMessages.every(message => onAgentRow(message, rowed));
}

function joinTalks(turns: readonly FeedTurn[], rowed: AgentSenders): FeedTurn[] {
  const places: (FeedTurn | PacketTurn[])[] = [];
  const run = new Map<string, PacketTurn[]>();
  let day: number | undefined;
  for (const turn of turns) {
    if (!isPacketTurn(turn)) {
      if (!drawsNothing(turn, rowed)) run.clear();
      places.push(turn);
      continue;
    }
    const sent = sentDay(turn);
    if (turn.block.handoff || (day !== undefined && sent !== undefined && sent !== day)) run.clear();
    day = sent ?? day;
    const sender = turn.packet.talks[0]!.message.from;
    const members = sender === undefined ? undefined : run.get(sender);
    const newest = members?.at(-1);
    if (members && newest && newest.packet.status === turn.packet.status && (turn.packet.status !== 'uncertain' || newest.block.id === turn.block.id)) {
      members.push(turn);
      continue;
    }
    const alone = [turn];
    if (sender !== undefined) run.set(sender, alone);
    places.push(alone);
  }
  return places.map(place => Array.isArray(place) ? joinSender(place) : place);
}

const isAwaiting = (turn: FeedTurn | undefined) => turn?.kind === 'user' && turn.packet?.status === 'awaiting';

function headAwaiting(turns: FeedTurn[]): FeedTurn[] {
  return turns.map((turn, at) => isPacketTurn(turn) && isAwaiting(turn) && !isAwaiting(turns[at - 1])
    ? { ...turn, packet: { ...turn.packet, heading: {} } } : turn);
}

const urgency = ({ packet }: PacketTurn) => packet.status === 'uncertain' ? 0 : talkTone(packet.talks.at(-1)!.message) === 'failed' ? 1 : 2;

function groupWaiting(waiting: readonly PacketTurn[]): PacketTurn[] {
  const groups = new Map<string, PacketTurn[]>();
  for (const turn of waiting) {
    const alone = turn.packet.status === 'uncertain' ? turn.block.id.slice(0, turn.block.id.lastIndexOf(':')) : '';
    const key = `${turn.packet.talks[0]!.message.from}\n${alone}`;
    const members = groups.get(key);
    if (members) members.push(turn);
    else groups.set(key, [turn]);
  }
  return [...groups.values()].map(joinSender).sort((a, b) => urgency(a) - urgency(b));
}

export function agentMessageTurns(turns: readonly Turn[], value: HostSession, rowed: AgentSenders = NO_SENDERS) {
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
    const parts = splitAgentTurn(turn, kept, uncertain, rowed);
    changed ||= parts.length !== 1 || parts[0] !== turn;
    shown.push(...parts);
  }
  const feed = changed ? headAwaiting(joinTalks(shown, rowed)) : turns;
  const pending: PacketTurn[] = [];
  const queue: PendingAgentQueue[] = [];
  const paused = value.session.queueStatus === 'paused';
  const addPending = (message: AgentMessage, id: string, status: PendingAgentStatus, source?: QueuedMessage, discard?: AgentQueueControl) => {
    const block = { role: 'user' as const, id, text: message.body, attachments: source?.attachments, noteCard: source?.noteCard };
    pending.push({ kind: 'user', id: `user:${id}`, block, copyText: talkPreview(message.body), noteBlockId: id,
      packet: { talks: [{ message, block }], pending: true, status, ...(discard ? { discard } : {}) } });
  };
  const held: AgentQueueControl[] = [];
  let own = false, queued = false;
  for (const entry of value.session.queuedMessages ?? []) {
    own ||= !entry.agentMessages?.length;
    const messages = (entry.agentMessages ?? []).filter(fresh);
    if (!messages.length) continue;
    queued = true;
    const uncertain = !!value.session.uncertainQueueIds?.includes(entry.id);
    const steer = !uncertain && isAgentSteer(entry, running);
    const stopped = uncertain || (paused && !steer);
    const visible = messages.filter(message => !stickyNoteId(message) && (stopped || !onAgentRow(message, rowed)));
    const envelopes = visible.filter(message => !isTalk(message));
    const talks = visible.filter(isTalk);
    const baseStatus: PendingAgentStatus = uncertain ? 'uncertain' : steer ? 'awaiting' : paused ? 'paused' : 'queued';
    const control = { ids: [entry.id], count: entry.agentMessages?.length ?? 0 };
    const discard = uncertain && !value.archived ? control : undefined;
    if (!uncertain && !value.archived && !running && paused) held.push(control);
    for (const [at, message] of talks.entries()) {
      const status: PendingAgentStatus = baseStatus === 'queued' && message.policy === 'passive' ? 'passive' : baseStatus;
      addPending(message, `queue:${entry.id}:${at}`, status, at === 0 && !envelopes.length ? entry : undefined, at === 0 ? discard : undefined);
    }
    const alone = talks.length ? undefined : discard;
    if (envelopes.length || alone) queue.push({ message: entry, envelopes, steer, uncertain, discard: alone });
  }
  const reports: AgentMessage[] = [];
  for (const [at, message] of (value.session.pendingAgentMessages ?? []).entries()) {
    if (!fresh(message) || stickyNoteId(message) || onAgentRow(message, rowed)) continue;
    if (isTalk(message)) {
      const status: PendingAgentStatus = message.policy === 'passive' ? 'passive' : paused ? 'paused' : running ? 'awaiting' : 'queued';
      addPending(message, `deferred:${message.deliveryId ?? at}`, status);
    } else reports.push(message);
  }
  const waiting = groupWaiting(pending);
  const discard = held.length ? { ids: held.flatMap(control => control.ids), count: held.reduce((sum, control) => sum + control.count, 0) } : undefined;
  const stopped = paused && !running && !own && queued;
  const unread = waiting.findIndex(turn => turn.packet.status !== 'uncertain');
  const head = (at: number, heading: AgentTalkHeading) => { waiting[at] = { ...waiting[at]!, packet: { ...waiting[at]!.packet, heading } }; };
  if (stopped && unread !== 0 && waiting.length) head(0, { paused: true });
  if (unread >= 0 && (stopped || discard || !isAwaiting(feed.at(-1)))) head(unread, { paused: stopped && unread === 0, discard });
  const pausedBelow = stopped && !waiting.length;
  const heading: AgentTalkHeading | undefined = pausedBelow || (discard && unread < 0) ? { paused: pausedBelow, discard } : undefined;
  return { turns: feed, waiting, queue, reports, heading };
}
