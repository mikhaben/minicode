import { agentEnvelope, compactionHasMessage, isCompactionTurn } from '@minicode/core';
import { isKnownBlock, type Block } from '@minicode/protocol';
import type { UserMessageBlock } from './turns';

export const MIN_PROMPTS = 2;
export const EMPTY_MESSAGE = 'Empty message';

export type Prompt = { id: string; label: string };

export function promptLabel(block: Pick<UserMessageBlock, 'text' | 'attachments' | 'noteCard'>): string {
  const line = block.text.split('\n').map(part => part.trim()).find(Boolean);
  if (line) return line.split(/\s+/).join(' ');
  if (block.noteCard?.title) return block.noteCard.title;
  const [first, ...rest] = block.attachments ?? [];
  if (!first) return EMPTY_MESSAGE;
  return rest.length ? `${first.name} +${rest.length}` : first.name;
}

function isPrompt(block: Block): block is UserMessageBlock {
  if (!isKnownBlock(block) || block.role !== 'user') return false;
  const actor = block.actor ?? block.turn?.provenance?.initiatedBy;
  return !block.draft && !block.wake && !agentEnvelope(block) && actor?.kind !== 'agent' && !(isCompactionTurn(block) && !compactionHasMessage(block));
}

export function promptsOf(blocks: readonly Block[]): Prompt[] {
  return blocks.filter(isPrompt).map(block => ({ id: `user:${block.id}`, label: promptLabel(block) }));
}

const promptCounts = new WeakMap<readonly Block[], number>();

export function promptCount(blocks: readonly Block[]): number {
  const cached = promptCounts.get(blocks);
  if (cached !== undefined) return cached;
  let count = 0;
  for (const block of blocks) if (isPrompt(block)) count++;
  promptCounts.set(blocks, count);
  return count;
}
