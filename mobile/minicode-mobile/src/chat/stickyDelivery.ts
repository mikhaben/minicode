import type { AgentMessage } from '@minicode/protocol';

export function stickyNoteId(message: AgentMessage): string | undefined {
  if (message.kind !== 'notice' || message.from !== message.to || message.automation || !message.deliveryId?.startsWith('sticky:')) return undefined;
  return message.deliveryId.slice('sticky:'.length) || undefined;
}

export function isStickyDelivery(block: { agentMessages?: readonly AgentMessage[] }): boolean {
  return !!block.agentMessages?.length && block.agentMessages.every(message => stickyNoteId(message) !== undefined);
}
