import { AGENT_STATUS_SAMPLES } from '@minicode/minibot/demo';
import type { Subscription, SubscriptionHandlers } from '@minicode/host';
import type { Block, HostSession, HostSessionSummary, WatchedSessions } from '@minicode/protocol';

export const AGENT_STATUS_STATES = ['working', 'thinking', 'sending', 'approval', 'question', 'background', 'done', 'failed', 'stopped'] as const;
export type AgentStatusState = typeof AGENT_STATUS_STATES[number];

export function createAgentStatusSample(state: AgentStatusState, homeId: string, projectId: string, at = Date.now() - 120_000) {
  const sample = AGENT_STATUS_SAMPLES.find(item => item.id === (state === 'working' ? 'reading' : state === 'thinking' ? 'starting' : state))!;
  const live = state === 'working' || state === 'thinking' || state === 'approval' || state === 'question';
  const turnState = live ? 'running' : state === 'failed' ? 'failed' : state === 'stopped' ? 'stopped' : 'settled';
  const latestTurn = { runId: 'status-run', state: turnState, startedAt: at, ...(!live ? { endedAt: at + 120_000 } : {}), ...(state === 'stopped' ? { stoppedBy: { kind: 'user' as const } } : {}) } as const;
  function session(id: string, title: string, kind: string, parentSessionId?: string): HostSession {
    const work: Block[] = state === 'thinking' || state === 'sending' ? [] : state === 'done'
      ? AGENT_STATUS_SAMPLES.find(item => item.id === 'finished-turn')!.turn!.blocks.map(block => ({ ...block }))
      : [{ id: `${id}-work`, role: 'tool', kind, title: kind === 'read' ? 'Read README.md' : kind === 'edit' ? 'Edit README.md' : 'pnpm test', status: live ? 'in_progress' : state === 'failed' ? 'failed' : 'completed', ...(kind === 'read' ? { preview: { kind: 'read' as const, path: '/synthetic/README.md' } } : kind === 'edit' ? { preview: { kind: 'write' as const, path: '/synthetic/README.md' } } : {}) }];
    return { app: 'minibot', projectId, revision: 1, createdAt: at + (parentSessionId ? 1000 : 0), updatedAt: at + 2000, status: live ? 'running' : 'idle', ...(live ? { runId: 'status-run' } : {}),
      session: { id, title, cwd: '/synthetic/minibot', harness: 'claude', model: 'claude-opus-5-5', modelSettings: { effort: 'high' }, runtimeMode: 'supervised', busy: live, ...(parentSessionId ? { parentSessionId } : {}),
        ...(sample.session?.backgroundTasks ? { backgroundTasks: sample.session.backgroundTasks } : {}),
        blocks: [
          { id: `${id}-ask`, role: 'user', text: parentSessionId ? 'Read the project and check the licenses.' : 'Check the project, its licenses and the side chat.', startedAt: at, ...(!live ? { durationMs: 120_000 } : {}), turn: latestTurn },
          { id: `${id}-reply`, role: 'assistant', text: live ? 'I’ll split this into checks that run side by side.' : 'The recorded work stays here with its result.' }, ...work,
          ...(state === 'approval' ? [{ id: `${id}-approval`, role: 'approval' as const, requestId: `${id}-approval`, text: 'Read files outside this folder?' }] : []),
        ],
        ...(state === 'question' ? { pendingQuestion: { requestId: `${id}-question`, title: 'Which project should I check?', questions: [{ id: 'project', prompt: 'Which project should I check?', multiSelect: false, allowCustom: false, options: [{ id: 'mini', label: 'MiniBot' }, { id: 'code', label: 'Minicode' }] }] } } : {}),
      } };
  }
  const child = session('status-child', 'Check project licenses', 'read', homeId);
  child.session.blocks![0] = { ...child.session.blocks![0]!, agentMessages: [{ version: 1, from: homeId, to: child.session.id, kind: 'task', body: 'Read the project and check the licenses.' }] } as Block;
  const side = session('status-side', 'Update the project notes', 'edit');
  const fields = { ...sample.row, status: live ? 'running' as const : 'idle' as const, latestTurn };
  const summary = (value: HostSession): HostSessionSummary => ({ ...fields, needsInput: !!fields.needsInput, id: value.session.id, title: value.session.title, cwd: value.session.cwd, projectId, harness: value.session.harness, model: value.session.model, modelSettings: {}, runtimeMode: 'supervised', revision: 1, archived: false, createdAt: value.createdAt, updatedAt: value.updatedAt, ...(value.session.parentSessionId ? { parentSessionId: value.session.parentSessionId } : {}) });
  // The earlier check is archived: it has left the watch, the list rows name it, and its report keeps a receipt.
  const earlier = { ...summary(child), id: 'status-earlier', title: 'Earlier license check', status: 'idle' as const, needsInput: false, archived: true, createdAt: at - 2000 };
  const watching: WatchedSessions = { sessions: [{ sessionId: child.session.id, relation: 'child', reports: true, row: { ...summary(child), needsInput: !!fields.needsInput, createdAt: at + 1000 } }] };
  const home = session(homeId, 'Mini', 'execute');
  const report = AGENT_STATUS_SAMPLES.find(item => item.id === 'receipt')!.messages!.map(message => ({ ...message, from: earlier.id, to: homeId, body: 'The earlier license check is complete. **Both files were read.**' }));
  home.session.blocks = [
    { id: 'status-report', role: 'user', text: 'Synthetic recorded child report', agentMessages: report, startedAt: at - 1000, turn: { runId: 'status-report-run', state: 'settled' } },
    home.session.blocks![0]!,
    { id: 'status-helper', role: 'tool', kind: 'task', title: 'Task: Check README links', callId: 'status-helper-call', status: 'completed', agentRun: { name: 'Check README links', model: 'claude:haiku-4-5', steps: [{ id: 'helper-result', kind: 'message', text: 'The README links are valid.' }] } },
    ...home.session.blocks!.slice(1),
  ];
  return { home, child, side, watching, rows: [summary(home), summary(child), earlier, summary(side)] };
}

export function agentStatusOverlay(state: AgentStatusState, homeId: string, projectId: string) {
  const sample = createAgentStatusSample(state, homeId, projectId);
  function subscribe(topic: string, params: unknown, handlers: unknown, forward: (handlers: SubscriptionHandlers<'session'>) => Subscription) {
    const input = params as { sessionId?: string; projectId?: string };
    const snapshot = topic === 'agents.watching' && input.sessionId === homeId ? sample.watching
      : topic === 'session' ? [sample.home, sample.child, sample.side].find(value => value.session.id === input.sessionId)
      : undefined;
    if (snapshot) {
      const sink = handlers as { snapshot(value: unknown, cursor: string): void };
      let closed = false;
      const send = () => { if (!closed) sink.snapshot(topic === 'session' ? { kind: 'snapshot', value: snapshot } : snapshot, 'agent-status'); };
      queueMicrotask(send);
      return { close() { closed = true; }, restart: send, input() {} };
    }
    if (topic === 'sessions.list' && input.projectId === projectId) {
      const sink = handlers as SubscriptionHandlers<'sessions.list'>;
      let closed = false;
      const send = () => { if (!closed) sink.snapshot(sample.rows, 'agent-status-list'); };
      queueMicrotask(send);
      return { close() { closed = true; }, restart: send, input() {} };
    }
    void forward;
    return undefined;
  }
  return { subscribe, call: (_method: string, _params: unknown, _commandId?: string) => undefined };
}
