import { configureHost } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession } from '@minicode/protocol';
import { retained } from '../app/types';
import { acquireSession, disposeSessionStore, sessionState } from '../data/sessionStore';
import { groupTurns, type AgentTurnView, type Turn } from './turns';

async function richSession(): Promise<HostSession> {
  const scheduler = createManualScheduler();
  configureHost(createMockHost({ scenario: 'demo', scheduler }));
  const release = acquireSession('mock-local', 'session-rich');
  for (let round = 0; round < 6; round++) { scheduler.advance(0); await Promise.resolve(); }
  const value = retained(sessionState('mock-local', 'session-rich'))!;
  release();
  disposeSessionStore();
  return value;
}
beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.runOnlyPendingTimers(); jest.useRealTimers(); });
const agents = (turns: readonly Turn[]) => turns.filter((turn): turn is AgentTurnView => turn.kind === 'agent');

// D78 on the mock's rich transcript (assistant, tools, tasks, plans). Defect: the phone anchors a
// turn note or copies text differently from the desktop, so neither recognises the other's notes.
test('agent turns carry the desktop note anchor and copy text', async () => {
  const value = await richSession();
  const turns = groupTurns(value.session.blocks!, value.session);
  expect(turns.map(turn => turn.id)).toEqual(['user:prompt', 'agent:prompt', 'user:failed', 'agent:failed', 'user:stopped', 'agent:stopped', 'user:interrupted', 'agent:interrupted']);
  const [first, failed, stopped, last] = agents(turns);
  expect(first.noteBlockId).toBe('answer');
  expect(first.copyText).toBe(['Sidebar tasks', 'The sidebar keeps every worktree’s sessions together. Pinned work stays at the top, and folders preserve your organization.'].join('\n\n'));
  expect(first).toMatchObject({ state: 'done', harness: 'claude', durationMs: 8400 });
  // D85: the reply keeps transcript order, prose with task lists and generated images.
  expect(first.parts.map(part => `${part.kind}:${part.id}`)).toEqual(['tasks:tasks', 'markdown:answer', 'image:image']);
  expect(first.parts[1]).toMatchObject({ text: expect.stringMatching(/^The sidebar keeps/) });
  expect(failed).toMatchObject({ state: 'failed', error: { message: 'Build failed', detail: 'The build failed: a required export is missing.' }, parts: [], copyText: '' });
  expect(failed.noteBlockId).toBeUndefined();
  expect(stopped.state).toBe('stopped');
  expect(last.request).toEqual({ kind: 'approval', requestId: 'approval-pending', runId: 'run-interrupted', title: 'Run pnpm check' });
  expect(last.limit).toEqual(value.session.usageLimit);
  const user = turns[0];
  expect(user).toMatchObject({ kind: 'user', noteBlockId: 'prompt', copyText: 'Polish the session sidebar and explain the changes.' });
});
