import type { AgentMessage, Block, CommandReceipt, HostSession, SessionSync, WatchedSessions } from '@minicode/protocol';
import { applySessionSync } from '@minicode/core';

type Forwarded = { close(): void; restart(): void; input(bytes: Uint8Array, frame: { seq: number } | { reply: true }): void };

type SnapshotHandlers<T> = { snapshot(data: T, cursor: string): void; event(data: T, cursor: string): void };

export const AGENT_REPORT_SAMPLES = ['done', 'failed', 'stopped', 'question', 'approval', 'messaged', 'queued'] as const;
export type AgentReportSample = typeof AGENT_REPORT_SAMPLES[number];

const TITLE = 'Check orca and superset licenses';
const REPLY = 'I checked both licenses.\n\n1. **orca** uses AGPL-3.0. Keeping a local copy for reference is fine.\n2. **superset** uses Apache-2.0. Keeping a local copy is fine too.\n\nNeither license restricts reading the source locally. Distribution and running a modified service have their own obligations.';

/** Round-7 report states over synthetic protocol sessions only; no harness or daemon is involved. */
export function createAgentReportSample(kind: AgentReportSample, homeId: string, projectId: string, at: number) {
  const sender = 'sample-licenses';
  let queued = kind === 'queued', discarded = false;
  const attention = kind === 'question' || kind === 'approval';
  const title = kind === 'question' ? 'Should I check the dependency licenses too?' : 'Read the license files outside this folder?';
  const body = kind === 'failed' ? 'I couldn’t read **superset/LICENSE**: permission denied. The orca license is AGPL-3.0, but I haven’t verified superset.' : REPLY;
  const message: AgentMessage = { version: 1, from: sender, to: homeId, kind: attention ? 'attention' : 'outcome', status: attention ? kind : kind === 'failed' ? 'failed' : kind === 'stopped' ? 'stopped' : 'settled',
    body: attention ? `Waiting for the user in session ${sender}: ${title}. Only the user can answer it, in Minicode.` : kind === 'stopped' ? `The user stopped session ${sender}.` : body,
    ...(kind === 'stopped' ? { stoppedBy: { kind: 'user' as const } } : {}), ...(kind === 'messaged' ? { origin: { kind: 'user' as const } } : {}) };
  const messages: AgentMessage[] = kind === 'messaged' ? [{ version: 1, from: sender, to: homeId, kind: 'notice', action: 'message', body: `The user sent session ${sender} a message.` }, message] : [message];
  const receipt = { id: 'sample-agent-receipt', text: `<minicode kind="${message.kind}" from="${sender}">${message.body}</minicode>`, agentMessages: messages };
  const child: HostSession = { app: 'minibot', projectId, revision: 1, status: attention ? 'running' : 'idle', ...(attention ? { runId: 'license-run' } : {}), createdAt: at + 1000, updatedAt: at + 2000,
    session: { id: sender, parentSessionId: homeId, cwd: '/synthetic/minibot', title: TITLE, harness: 'codex', model: 'codex:gpt-6-luna', modelSettings: { effort: 'high' }, runtimeMode: 'supervised', busy: attention,
      blocks: [
        { id: 'license-ask', role: 'user', text: 'Check orca and superset licenses.', startedAt: at + 1000, turn: { runId: 'license-run', state: attention ? 'running' : message.status === 'failed' ? 'failed' : message.status === 'stopped' ? 'stopped' : 'settled' } },
        { id: 'license-read', role: 'tool', kind: 'read', title: 'Read orca/LICENSE and superset/LICENSE', status: 'completed' },
        ...(kind === 'approval' ? [{ id: 'license-approval', role: 'approval' as const, requestId: 'license-approval', text: title }] : []),
        ...(attention ? [] : [{ id: 'license-reply', role: 'assistant', text: body } as Block]),
      ],
      ...(kind === 'question' ? { pendingQuestion: { requestId: 'license-question', title, questions: [{ id: 'dependencies', prompt: title, multiSelect: false, allowCustom: false, options: [{ id: 'yes', label: 'Check them too' }, { id: 'no', label: 'Just these two' }] }] } } : {}),
    } };
  const watching: WatchedSessions = { sessions: [{ sessionId: sender, relation: 'child', reports: true, row: { projectId, title: TITLE, harness: 'codex', status: child.status, needsInput: attention, createdAt: at + 1000, modelSettings: { effort: 'high' },
    latestTurn: { runId: 'license-run', state: attention ? 'running' : message.status === 'failed' ? 'failed' : message.status === 'stopped' ? 'stopped' : 'settled', ...(kind === 'stopped' ? { stoppedBy: { kind: 'user' as const } } : {}) },
    ...(attention ? { attention: { kind: kind === 'question' ? 'question' as const : 'approval' as const, title } } : {}) } }] };
  function project(value: HostSession): HostSession {
    return { ...value, status: 'idle', session: { ...value.session, busy: false, blocks: [
      { id: 'sample-task', role: 'user', text: 'which of them aren’t in MAP.md? and are the harness repos behind upstream?', startedAt: at, turn: { runId: 'sample-main', state: 'settled' } },
      { id: 'sample-plan', role: 'assistant', text: 'I’ll split this into checks that run side by side.' },
      { id: 'sample-work', role: 'tool', kind: 'read', title: 'Read MAP.md', status: 'completed' },
      { id: 'sample-summary', role: 'assistant', text: 'Two repos aren’t in `MAP.md`, both in **ade**: `orca` and `superset`. I added a line for each. The license check is separate.' },
      ...(!queued && !discarded ? [{ ...receipt, role: 'user' as const, startedAt: at + 3000, turn: { runId: 'sample-report', state: 'settled' as const } }, { id: 'sample-report-reply', role: 'assistant' as const, text: attention ? 'The license check needs you. Open its run to continue.' : kind === 'failed' ? 'The license check couldn’t finish. Open its run to see what failed.' : 'The license check is back. Both repos are fine to keep as local references.' }] : []),
    ], queuedMessages: queued && !discarded ? [receipt] : [], queueStatus: queued ? 'paused' : 'active' } };
  }
  function call(method: string, params: unknown, commandId: string): CommandReceipt | undefined {
    const value = params as { sessionId?: string; queueId?: string };
    if (value.sessionId !== homeId) return undefined;
    if (method === 'sessions.queue.remove' && value.queueId === receipt.id) discarded = true;
    else if (method === 'sessions.queue.resume') queued = false;
    else return undefined;
    return { commandId, sessionId: homeId, revision: 1 };
  }
  return { sender, project, child, watching, call };
}

/** The shared protocol-shaped report preview for the desktop host mock and phone dev links. */
export function agentReportOverlay(kind: AgentReportSample, homeId: string, projectId: string, at: number) {
  const sample = createAgentReportSample(kind, homeId, projectId, at), listeners = new Set<() => void>();
  function subscribe(topic: string, params: unknown, handlers: SnapshotHandlers<SessionSync> | SnapshotHandlers<WatchedSessions>, forward: (handlers: SnapshotHandlers<SessionSync>) => Forwarded) {
    const sessionId = (params as { sessionId?: string }).sessionId;
    if (topic === 'agents.watching' && sessionId === homeId) {
      const sink = handlers as SnapshotHandlers<WatchedSessions>;
      let closed = false;
      void Promise.resolve().then(() => { if (!closed) sink.snapshot(sample.watching, 'report-sample'); });
      return { close() { closed = true; }, restart() {}, input() {} };
    }
    if (topic === 'session' && sessionId === sample.sender) {
      const sink = handlers as SnapshotHandlers<SessionSync>;
      let closed = false;
      void Promise.resolve().then(() => { if (!closed) sink.snapshot({ kind: 'snapshot', value: sample.child }, 'report-child'); });
      return { close() { closed = true; }, restart() {}, input() {} };
    }
    if (topic !== 'session' || sessionId !== homeId) return undefined;
    const sink = handlers as SnapshotHandlers<SessionSync>;
    let known: HostSession | undefined, cursor = '';
    const send = () => { if (known) sink.snapshot({ kind: 'snapshot', value: sample.project(known) }, cursor); };
    const receive = (sync: Parameters<typeof sink.snapshot>[0], nextCursor: string) => {
      const result = applySessionSync(known, sync);
      if (result.kind === 'resubscribe') { known = undefined; inner.restart(); return; }
      known = result.next; cursor = nextCursor; send();
    };
    const inner = forward({ ...sink, snapshot: receive, event: receive });
    listeners.add(send);
    return { close() { listeners.delete(send); inner.close(); }, restart() { known = undefined; inner.restart(); }, input(...frame: Parameters<Forwarded['input']>) { inner.input(...frame); } };
  }
  function call(method: string, params: unknown, commandId = 'sample-command') {
    const receipt = sample.call(method, params, commandId);
    if (receipt) for (const listener of [...listeners]) listener();
    return receipt;
  }
  return { subscribe, call };
}
