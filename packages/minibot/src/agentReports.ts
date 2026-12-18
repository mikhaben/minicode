import { agentEnvelope, agentSender, isAgentSteer, type AgentTurnView, type Turn } from '@minicode/core';
import { isKnownBlock, type AgentMessage, type HostSession, type QueuedMessage } from '@minicode/protocol';
import { agentMascot, type Mascot, type SubagentAgentRow, type SubagentPanel } from './subagents';
import { reportAgentStatus, type AgentStatusView } from './agentStatus';

export type AgentReceipt = {
  /** The session that reported, or the automation when one sent it: every automation's `from` is the session it fired into. */
  sessionId: string;
  rowId?: string;
  title: string;
  mascot: Mascot;
  view: AgentStatusView;
  body?: string;
  copyText: string;
};

/** Round-7 Receipt: one line per sender, with a reply only for a complete outcome of Mini's own task. */
export function agentReceipts(block: { agentMessages?: readonly AgentMessage[] }, panel?: SubagentPanel): readonly AgentReceipt[] | undefined {
  if (agentEnvelope(block)?.kind !== 'report') return undefined;
  const groups = new Map<string, AgentMessage[]>();
  for (const message of block.agentMessages ?? []) {
    const sender = message.automation?.id ?? message.from;
    const group = groups.get(sender);
    if (group) group.push(message); else groups.set(sender, [message]);
  }
  const rows = panel?.children ?? [];
  return [...groups].map(([sessionId, messages]) => {
    const row = rows.find(item => item.kind === 'agent' && item.sessionId === sessionId);
    const view = reportAgentStatus(messages);
    const bodies = messages.filter(message => message.kind === 'outcome' && (message.status === 'settled' || message.status === 'failed') && message.origin?.kind !== 'user' && !message.interim && !message.truncated && !message.historical);
    const body = bodies.map(message => message.body).join('\n\n');
    const title = agentSender(messages[0]!, row, 'Another session').name;
    const status = view.work.label;
    return {
      sessionId, ...(!row?.deleted ? { rowId: `agent:${sessionId}` } : {}), title, mascot: row?.face.kind === 'session' ? row.face.mascot : agentMascot(sessionId), view,
      ...(body ? { body } : {}), copyText: body || `${title} · ${status}`,
    };
  });
}

/**
 * A queued message an automation sent, as both apps draw it: read-only under the automation's name.
 * While a running turn is taking it in it has no note. One the harness may already have, or one a
 * paused queue holds, is the user's to discard (backend D298).
 */
export function queuedAutomation(message: QueuedMessage, session: Pick<HostSession['session'], 'busy' | 'queueStatus' | 'uncertainQueueIds'>): { name: string; body: string; note?: string; discardable: boolean } | undefined {
  const envelope = agentEnvelope(message);
  if (!envelope?.automation) return undefined;
  const uncertain = !!session.uncertainQueueIds?.includes(message.id);
  const steering = isAgentSteer(message, !!session.busy) && !uncertain;
  const paused = session.queueStatus === 'paused';
  const note = uncertain ? 'Delivery uncertain' : steering ? undefined : paused ? 'Queued · Paused' : 'Queued';
  return { name: envelope.automation.name, body: envelope.body, ...(note ? { note } : {}), discardable: uncertain || (paused && !steering) };
}

/** The sub-agents with a row. Minicode's rule: a row stands for its agent's reports, however far the feed has moved on since. */
function rowedAgents(panel: SubagentPanel | undefined): readonly SubagentAgentRow[] {
  return panel ? [...panel.agents, ...panel.earlier].filter((row): row is SubagentAgentRow => row.kind === 'agent') : [];
}

/** The turn segment whose pill holds the row a merged `report` stands under, where "Reported to Mini" lands. */
export function reportPill(turns: readonly Turn[], report: Turn, panel: SubagentPanel | undefined): AgentTurnView | undefined {
  const senders = new Set(report.kind === 'user' ? report.block.agentMessages?.map(message => message.from) : []);
  const turnId = rowedAgents(panel).find(row => senders.has(row.sessionId))?.turnId;
  return turnId === undefined ? undefined : turns.find((turn): turn is AgentTurnView => turn.kind === 'agent' && !turn.continues && turn.user?.id === turnId);
}

/**
 * Each report turn's receipts, without the senders whose pill stands for them; an empty list draws nothing. Unchanged receipt
 * arrays survive transcript deltas so the apps' memoized turn rows stay still.
 */
export function receiptsByTurn(turns: readonly Turn[], panel: SubagentPanel | undefined, previous: ReadonlyMap<string, readonly AgentReceipt[]>): Map<string, readonly AgentReceipt[]> {
  const rowed = new Set(rowedAgents(panel).map(row => row.sessionId));
  return new Map(turns.flatMap(turn => {
    const all = turn.kind === 'user' ? agentReceipts(turn.block, panel) : undefined;
    if (!all) return [];
    const reports = all.filter(receipt => !rowed.has(receipt.sessionId));
    const kept = previous.get(turn.id);
    const unchanged = kept?.length === reports.length && reports.every((receipt, index) => {
      const before = kept[index]!;
      const keys = Object.keys(receipt) as (keyof AgentReceipt)[];
      return keys.length === Object.keys(before).length && keys.every(key => key === 'view'
        ? receipt.view.kind === before.view.kind && receipt.view.tone === before.view.tone && receipt.view.outcome === before.view.outcome && receipt.view.work.label === before.view.work.label
        : receipt[key] === before[key]);
    });
    return [[turn.id, unchanged ? kept : reports] as const];
  }));
}

/** The last delivered outcome's user block, for the run's return link to Mini's receipt. Queues are not delivery. */
export function reportedReceipt(home: HostSession, sender: string): string | undefined {
  let id: string | undefined;
  for (const block of home.session.blocks ?? []) {
    if (isKnownBlock(block) && block.role === 'user' && block.agentMessages?.some(message => message.from === sender && message.kind === 'outcome')) id = block.id;
  }
  return id;
}
