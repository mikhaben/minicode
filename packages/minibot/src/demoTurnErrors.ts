import type { Block, HostSession } from '@minicode/protocol';

export const SUBSCRIPTION_ERROR = 'Your organization has disabled Claude subscription access for Claude Code · Use an Anthropic API key instead, or ask your admin to enable access';

/** A failed turn after authoritative compaction, over synthetic protocol data only. */
export function turnErrorSample(value: HostSession, detail = SUBSCRIPTION_ERROR): HostSession {
  const blocks: Block[] = [
    { id: 'error-compact', role: 'user', text: '/compact', compaction: { origin: 'automatic' }, turn: { runId: 'compact-run', state: 'settled' } },
    { id: 'error-user', role: 'user', text: 'ok im testing again can u call haiku subagent to say smt', turn: { runId: 'failed-run', state: 'failed', error: SUBSCRIPTION_ERROR } },
    { id: 'error-notice', role: 'system', notice: 'error', text: detail },
  ];
  return { ...value, status: 'idle', runId: undefined, session: { ...value.session, busy: false, blocks } };
}
