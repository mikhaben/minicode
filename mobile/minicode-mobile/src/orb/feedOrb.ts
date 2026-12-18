import { isAgentTool, isEditTool, isExecuteTool, isReadTool, isSearchTool, type AgentTurnView, type WorkStatus } from '@minicode/core';
import { isKnownBlock, type Block } from '@minicode/protocol';
import type { OrbState } from './orbModel';

const IMAGE_KINDS = ['image', 'view_image', 'open_image'];
const WEB_KIND = /^(web|web_search|websearch|webfetch|fetch|browse)$/i;

export const SENDING_STATUS: WorkStatus = { key: 'sending', label: 'Sending…', live: true, wave: true };
export const RECONNECTING_STATUS: WorkStatus = { key: 'reconnecting', label: 'Reconnecting…', live: true, wave: false };

function blockOrb(block: Block | undefined): OrbState {
  if (!block || !isKnownBlock(block)) return 'thinking';
  if (block.role === 'assistant') return 'writing';
  if (block.role !== 'tool') return 'thinking';
  const kind = block.kind ?? undefined, preview = block.preview ?? undefined;
  if (block.background) return 'backgroundCommand';
  if (IMAGE_KINDS.includes(kind ?? '')) return 'reading';
  if (kind?.toLowerCase() === 'tasks') return 'tool';
  if (isAgentTool(kind, block.title) || block.agentRun) return 'agents';
  if (WEB_KIND.test(kind ?? '')) return 'web';
  if (isExecuteTool(kind, block.title) || preview?.kind === 'shell') return 'running';
  if (isEditTool(kind, block.title, preview)) return 'editing';
  if (isReadTool(kind, block.title, preview)) return 'reading';
  if (isSearchTool(kind, block.title, preview)) return 'exploring';
  return 'tool';
}

export function sendingTurn(turn: AgentTurnView): boolean {
  return turn.state === 'running' && !turn.compact && (turn.workBlocks ?? turn.blocks).length === 0 && turn.user?.turn?.state === 'submitted';
}

export function interruptedTurn(turn: AgentTurnView): boolean {
  return turn.blocks.some(block => isKnownBlock(block) && block.role === 'system' && block.notice === 'interrupt');
}

export function feedOrbState(turn: AgentTurnView, status: WorkStatus, reconnecting = false): OrbState {
  if (reconnecting && turn.state === 'running') return 'reconnect';
  if (sendingTurn(turn)) return 'sending';
  if (turn.state === 'running') {
    if (status.key.startsWith('approval:')) return 'attention';
    if (status.key === 'question') return 'question';
    if (status.key.startsWith('compacting')) return 'compacting';
    if (status.key.startsWith('retry')) return 'retry';
    if (status.key.startsWith('limit')) return 'limit';
    if (status.key.startsWith('error:')) return 'error';
    if (status.key.startsWith('image:')) return 'reading';
    if (status.key.startsWith('tasks:')) return 'tool';
    if (turn.retry) return 'retry';
    if (turn.limit) return 'limit';
    if (turn.compact) return 'compacting';
    if (status.key === 'background-agents') return 'agents';
    if (status.key.startsWith('background')) return 'backgroundCommand';
    return blockOrb((turn.workBlocks ?? turn.blocks).find(block => block.id === status.key));
  }
  if (turn.background) return status.key === 'background-agents' ? 'agents' : 'backgroundCommand';
  if (turn.limit) return 'limit';
  if (turn.state === 'failed') return 'error';
  if (turn.state === 'stopped') return interruptedTurn(turn) ? 'interrupted' : 'stopped';
  return 'done';
}
