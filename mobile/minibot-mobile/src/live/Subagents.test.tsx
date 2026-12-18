import { act, fireEvent, render, within } from '@testing-library/react-native';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import { settleSheets } from '@minicode/modals/testing';
import type { MachineAccess } from '@minicode/client';
import type { Block, HostSessionSummary, NativeAgent, SessionSync, WatchedSessions } from '@minicode/protocol';
import type { SubscriptionHandlers } from '@minicode/host';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';
import { liveModals } from '../modals/modals';
import * as Clipboard from 'expo-clipboard';

const ask = (id: string, startedAt: number): Block => ({ id, role: 'user', text: id, startedAt, turn: { runId: id, state: 'settled' } });
const spawn = (id: string, title: string, status = 'completed'): Block => ({ id, role: 'tool', title: `Task: ${title}`, kind: 'task', callId: id, status,
  agentRun: { name: title, steps: [{ id: `${id}-step`, kind: 'tool', toolKind: 'read', text: 'Read src/auth.ts', status: 'completed' }, { id: `${id}-result`, kind: 'message', text: 'The checks passed.' }] } });
const native: NativeAgent = { id: 'native-review', name: 'Review permissions', sourceCallIds: ['review'], profile: 'stop_only', availability: 'addressable', model: 'claude-opus-5-5', effort: 'high',
  execution: { id: 'execution-review', state: 'running' }, interactions: [{ kind: 'approval', requestId: 'permission', executionId: 'execution-review', title: 'Run pnpm test in /synthetic?' }] };
const blocks: Block[] = [ask('older-turn', 100), spawn('older', 'Earlier helper'), ask('current-turn', 200), spawn('done', 'Finished helper'), spawn('review', 'Review permissions', 'in_progress')];
const watching: WatchedSessions = { sessions: [{ sessionId: 'agent-token-fixer', relation: 'child', reports: true, row: { title: 'Token fixer', projectId: 'project-atlas', createdAt: 210, status: 'idle', needsInput: false, harness: 'codex', modelSettings: {}, latestTurn: { runId: 'child-turn', state: 'settled' } } }] };

async function fixture({ fail = false, empty = false, question = false, offline = false, many = false, nativeAgent = native, busy = true, steered = false, report = false, queued = false, userQueued = false, attentionReport = false, archived = false, asked = false, reply = false, childError }: { fail?: boolean; empty?: boolean; question?: boolean; offline?: boolean; many?: boolean; nativeAgent?: NativeAgent; busy?: boolean; steered?: boolean; report?: boolean; queued?: boolean; userQueued?: boolean; attentionReport?: boolean; archived?: boolean; asked?: boolean; reply?: boolean; childError?: string } = {}) {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', environmentId: 'a', scheduler, app: 'minibot' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const receipt = { id: 'child-receipt', role: 'user' as const, text: '<minicode kind="outcome" from="agent-token-fixer">raw envelope</minicode>', startedAt: 300,
    agentMessages: [{ version: 1, from: 'agent-token-fixer', to: home.sessionId, kind: attentionReport ? 'attention' as const : 'outcome' as const, status: attentionReport ? 'question' as const : 'settled' as const, body: '**A synthetic child reply.**' }] };
  const agent: NativeAgent = question ? { ...native, interactions: [{ kind: 'question', requestId: 'choice', executionId: 'execution-review', title: 'Which checks?', questions: [{ id: 'checks', prompt: 'Choose the checks', options: [{ id: 'unit', label: 'Unit tests' }], multiSelect: false, allowCustom: false }] }] } : nativeAgent;
  const project = (sync: SessionSync): SessionSync => sync.kind === 'snapshot' || sync.kind === 'delta' ? { ...sync, value: { ...sync.value, status: busy ? 'running' : 'idle', session: { ...sync.value.session, busy, blocks: empty ? [] : [...blocks, ...(many ? Array.from({ length: 24 }, (_, index) => spawn(`extra-${index}`, `Helper ${index}`)) : []), ...(steered ? [{ id: 'steer', role: 'user' as const, text: 'Use the small variant', acceptedAt: 300 }, { id: 'after-steer', role: 'assistant' as const, text: 'Switched to the small variant.' }] : []), ...(reply ? [{ id: 'final-reply', role: 'assistant' as const, text: 'Both helpers reported back.' }] : []), ...(report && !queued ? [ask('later-turn', 250), receipt] : [])], ...(report && queued ? { queueStatus: 'paused' as const, queuedMessages: [receipt] } : userQueued ? { queueStatus: 'active' as const, queuedMessages: [{ id: 'user-queued', text: 'Check this after the current turn', followUp: 'queue' as const }] } : {}), nativeAgents: empty ? [] : [agent] } } } : sync;
  const unavailable = { kind: 'failed' as const, reason: 'disconnected' as const, message: 'Offline' };
  const machines: MachineAccess = { status: () => offline ? unavailable : host.status, subscribeStatus: (_id, fn) => host.onStatus(fn), subscribe(topic, params, handlers, env, options) {
    if (topic === 'agents.watching' && (params as { sessionId: string }).sessionId === home.sessionId) {
      const sink = handlers as SubscriptionHandlers<'agents.watching'>;
      const child = watching.sessions[0]!, watched = childError ? { sessions: [{ ...child, row: { ...child.row!, latestTurn: { runId: 'child-turn', state: 'failed' as const, error: childError } } }] } : watching;
      queueMicrotask(() => sink.snapshot(empty || archived ? { sessions: [] } : watched, 'synthetic-agents'));
      return { close() {}, restart() {}, input() {} };
    }
    if (archived && topic === 'sessions.list') {
      const sink = handlers as SubscriptionHandlers<'sessions.list'>;
      const child = (row: HostSessionSummary): HostSessionSummary => row.id === 'agent-token-fixer' ? { ...row, parentSessionId: home.sessionId, archived: true } : row;
      return host.subscribe('sessions.list', params as { projectId: string }, { ...sink, snapshot: (rows, cursor) => sink.snapshot(Array.isArray(rows) ? rows.map(child) : rows, cursor), event: (change, cursor) => sink.event(change.kind === 'upsert' ? { ...change, session: child(change.session) } : change, cursor) }, { ...options, env });
    }
    if (asked && topic === 'session' && (params as { sessionId: string }).sessionId === 'agent-token-fixer') {
      const sink = handlers as SubscriptionHandlers<'session'>, task: Block = { id: 'mini-task', role: 'user', text: '<minicode kind="task">raw envelope</minicode>', startedAt: 1, turn: { runId: 'mini-task', state: 'settled' }, agentMessages: [{ version: 1, from: home.sessionId, to: 'agent-token-fixer', kind: 'task', body: 'Fix the token refresh race.' }] };
      const asked = (sync: SessionSync): SessionSync => sync.kind === 'snapshot' || sync.kind === 'delta' ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, blocks: [task, ...sync.value.session.blocks ?? []] } } } : sync;
      return host.subscribe('session', params as { sessionId: string }, { ...sink, snapshot: (sync, cursor) => sink.snapshot(asked(sync), cursor), event: (sync, cursor) => sink.event(asked(sync), cursor) }, { ...options, env });
    }
    if (topic === 'session' && (params as { sessionId: string }).sessionId === home.sessionId) {
      const sink = handlers as SubscriptionHandlers<'session'>;
      return host.subscribe('session', params as { sessionId: string }, { ...sink, snapshot: (sync, cursor) => sink.snapshot(project(sync), cursor), event: (sync, cursor) => sink.event(project(sync), cursor) }, { ...options, env });
    }
    return host.subscribe(topic, params, handlers, { ...options, env });
  } };
  const actual = host.call.bind(host), calls = jest.spyOn(host, 'call').mockImplementation((async (method, params, options) => {
    if (method.startsWith('sessions.nativeAgents.')) { if (fail) throw new Error('Synthetic native action refused'); return { operationId: options?.commandId, admission: 'requested' }; }
    return actual(method, params, options);
  }) as typeof host.call);
  const machineList = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
  const runtime = createLiveRuntime({ host, machines, preference: { read: async () => 'a', write: async () => {} }, machineList: { getSnapshot: () => machineList, subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  const view = await render(<LiveApp runtime={runtime} />);
  const flush = async () => { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); };
  await flush(); await flush();
  return { view, home, calls, flush };
}
async function open(view: Awaited<ReturnType<typeof fixture>>['view']) {
  await fireEvent.press(view.getAllByRole('button', { name: /^Sub-agents,/ }).at(-1)!);
  await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
}
/** Presses a sheet row and waits for its page to finish opening. */
async function openRow(view: Awaited<ReturnType<typeof fixture>>['view'], name: RegExp) {
  await fireEvent.press(view.getByRole('button', { name }));
  await act(async () => settleSheets()); await act(async () => jest.advanceTimersByTime(1000));
  expect(view.queryByTestId('subagents-sheet')).not.toBeOnTheScreen();
}
/** The conversation page on top of the stack; Mini's home stays mounted under it. */
const topConversation = (view: Awaited<ReturnType<typeof fixture>>['view']) => within(view.getAllByTestId('conversation').at(-1)!);
beforeEach(() => jest.useFakeTimers());
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

test('a native approval draws its complete literal command', async () => {
  const command = "find /work -name '*.md' -delete";
  const f = await fixture({ nativeAgent: { ...native, interactions: [{ kind: 'approval', executionId: 'execution-review', requestId: 'permission', title: 'Find *.md', command }] } });
  await open(f.view); await openRow(f.view, /^Review permissions,/);
  expect(f.view.getByText(command)).toBeOnTheScreen();
  await f.view.unmount();
});

test('an archived agent’s report is a receipt with an expandable reply and opens its sender’s page, which returns to Mini', async () => {
  const f = await fixture({ report: true, archived: true, busy: false });
  await act(async () => jest.advanceTimersByTime(40)); await f.flush();
  const receipt = f.view.getByRole('button', { name: 'Report from Token fixer, Done' });
  expect(f.view.queryByText(/<minicode|From agent-token-fixer/)).not.toBeOnTheScreen();
  expect(f.view.queryByText('A synthetic child reply.')).not.toBeOnTheScreen();
  await fireEvent.press(receipt);
  expect(f.view.getByText('A synthetic child reply.')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Open conversation' }));
  await act(async () => jest.advanceTimersByTime(1000)); await f.flush();
  expect(topConversation(f.view).getByText('Token refresh now retries once on a 401; the race is fixed.')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Back to Mini' }));
  await act(async () => jest.advanceTimersByTime(1000));
  expect(f.view.getAllByTestId('conversation')).toHaveLength(1);
  expect(f.view.getByRole('button', { name: 'Report from Token fixer, Done' })).toBeOnTheScreen();
  await fireEvent(f.view.getByRole('button', { name: 'Report from Token fixer, Done' }), 'longPress');
  await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
  await fireEvent.press(f.view.getByRole('button', { name: 'Copy' }));
  await act(async () => settleSheets());
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith('**A synthetic child reply.**');
  await f.view.unmount();
});

// Owner, 2026-10-29 (Minicode's rowed rule). Defects: a report two turns after the one that started its agent repeats the
// pill as a receipt, or the task Mini sent reads as the user's own bubble under a raw session id in the child's opened run.
test('a report from an agent with a row merges into its pill however late it lands, and the opened child shows what Mini asked', async () => {
  const f = await fixture({ report: true, asked: true, busy: false });
  await act(async () => jest.advanceTimersByTime(40)); await f.flush();
  expect(f.view.queryByRole('button', { name: /^Report from Token fixer/ })).not.toBeOnTheScreen();
  await open(f.view);
  await openRow(f.view, /^Token fixer,/); await f.flush();
  const page = topConversation(f.view);
  expect(page.getByText('Mini asked')).toBeOnTheScreen();
  expect(page.getByText('Fix the token refresh race.')).toBeOnTheScreen();
  expect(page.queryByText(/^From |<minicode/)).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('queued reports use a receipt, never raw envelope text', async () => {
  const f = await fixture({ report: true, queued: true, busy: false });
  await act(async () => jest.advanceTimersByTime(40)); await f.flush();
  expect(f.view.getByRole('button', { name: 'Report from Token fixer, Done, Queued' })).toBeOnTheScreen();
  expect(f.view.queryByText(/<minicode/)).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('the user’s queued message remains visibly marked as queued while Mini works', async () => {
  const f = await fixture({ userQueued: true });
  expect(f.view.getByText('Check this after the current turn')).toBeOnTheScreen();
  expect(f.view.getByText('Queued')).toBeOnTheScreen();
  await f.view.unmount();
});

test('long-press on a status-only receipt copies its visible sender and status, not hidden instructions', async () => {
  const f = await fixture({ report: true, archived: true, attentionReport: true, busy: false });
  await act(async () => jest.advanceTimersByTime(40)); await f.flush();
  await fireEvent(f.view.getByRole('button', { name: 'Report from Token fixer, Has a question' }), 'longPress');
  await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
  await fireEvent.press(f.view.getByRole('button', { name: 'Copy' }));
  await act(async () => settleSheets());
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith('Token fixer · Has a question');
  await f.view.unmount();
});

test('feed count uses the singular for one sub-agent and plural for several', async () => {
  const f = await fixture();
  expect(f.view.getByText('1 sub-agent')).toBeOnTheScreen();
  expect(f.view.getByText('2 sub-agents')).toBeOnTheScreen();
  expect(f.view.queryByText('1 sub-agents')).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('a turn places its sub-agents pill after its last batch of work, before its reply', async () => {
  const f = await fixture({ busy: false, reply: true });
  const ordered = within(f.view.getByTestId('live-transcript')).getAllByText(/^(2 sub-agents|Both helpers reported back\.)$/);
  expect(ordered).toHaveLength(2);
  expect(ordered[0]).toHaveTextContent('2 sub-agents');
  expect(ordered[1]).toHaveTextContent('Both helpers reported back.');
  await f.view.unmount();
});

test('a steered turn places its sub-agents pill only after the final reply segment', async () => {
  const f = await fixture({ steered: true });
  const transcript = within(f.view.getByTestId('live-transcript'));
  const ordered = transcript.getAllByText(/^(Use the small variant|Switched to the small variant\.|2 sub-agents)$/);
  expect(ordered).toHaveLength(3);
  expect(ordered[0]).toHaveTextContent('Use the small variant');
  expect(ordered[1]).toHaveTextContent('Switched to the small variant.');
  expect(ordered[2]).toHaveTextContent('2 sub-agents');
  expect(transcript.getAllByText('2 sub-agents')).toHaveLength(1);
  await f.view.unmount();
});

test.each([
  { label: 'Waiting for approval…', agent: native, busy: true },
  { label: 'Failed', agent: { ...native, interactions: [], execution: { id: 'execution-review', state: 'failed' as const } }, busy: true },
  { label: 'Thinking… · Messaged by you', agent: { ...native, interactions: [], lastOperation: { operationId: 'steer', action: 'steer' as const, actor: { kind: 'user' as const }, at: 1, executionId: 'execution-review', admission: 'accepted' as const, reportedBy: 'harness' as const } }, busy: false },
])('row accessibility includes $label', async ({ label, agent, busy }) => {
  const f = await fixture({ nativeAgent: agent, busy }); await open(f.view);
  expect(within(f.view.getByTestId('subagents-sheet')).getByRole('button', { name: `Review permissions, ${label}` })).toBeOnTheScreen();
  await f.view.unmount();
});

test('feed pill opens priority-ordered groups, keeps Earlier folded, and a built-in row opens its run page', async () => {
  const f = await fixture();
  expect(f.view.queryByRole('button', { name: /^Token fixer,/ })).not.toBeOnTheScreen();
  await open(f.view);
  const sheet = within(f.view.getByTestId('subagents-sheet'));
  expect(sheet.getAllByRole('button').map(row => row.props.accessibilityLabel.split(',')[0]).filter(label => ['Token fixer', 'Review permissions', 'Finished helper'].includes(label))).toEqual(['Token fixer', 'Review permissions', 'Finished helper']);
  expect(sheet.queryByRole('button', { name: /^Earlier helper,/ })).not.toBeOnTheScreen();
  await fireEvent.press(sheet.getByRole('button', { name: 'Earlier, 1' }));
  expect(sheet.getByRole('button', { name: /^Earlier helper,/ })).toBeOnTheScreen();
  await openRow(f.view, /^Finished helper,/);
  expect(within(f.view.getByTestId('subagent-run')).getByText('The checks passed.')).toBeOnTheScreen();
  expect(f.view.getByText('Done · 1 step')).toBeOnTheScreen();
  await f.view.unmount();
});

test('a failed child and a refused built-in run show their reason after the status, in full to assistive tech and on the run page', async () => {
  const refused: NativeAgent = { ...native, execution: { id: 'execution-review', state: 'failed' }, interactions: [],
    lastOperation: { operationId: 'op', action: 'steer', actor: { kind: 'user' }, at: 1, admission: 'refused', reportedBy: 'daemon', reason: 'The account is out of credits\nAdd credits to continue' } };
  const f = await fixture({ childError: 'Codex exited with code 1\nusage limit reached', nativeAgent: refused, busy: false });
  await open(f.view);
  const sheet = within(f.view.getByTestId('subagents-sheet'));
  expect(sheet.getByTestId('subagent-reason-agent:agent-token-fixer')).toHaveTextContent('Codex exited with code 1', { exact: true });
  expect(sheet.getByTestId('subagent-reason-agent:agent-token-fixer').props.numberOfLines).toBe(1);
  expect(sheet.getByRole('button', { name: /^Token fixer,.*Codex exited with code 1\s+usage limit reached$/ })).toBeOnTheScreen();
  expect(sheet.getByTestId('subagent-reason-builtin:native-review')).toHaveTextContent('The account is out of credits', { exact: true });
  expect(sheet.queryByTestId('subagent-reason-builtin:done')).not.toBeOnTheScreen();
  await openRow(f.view, /^Review permissions,/);
  expect(within(f.view.getByTestId('subagent-run')).getByRole('alert')).toHaveTextContent('The account is out of credits\nAdd credits to continue');
  await f.view.unmount();
});

test.each(['Allow', 'Deny', 'Stop'])('%s targets the native execution and exposes API failures', async action => {
  const f = await fixture({ fail: true }); await open(f.view);
  await openRow(f.view, /^Review permissions,/);
  await fireEvent.press(f.view.getAllByRole('button', { name: action }).at(-1)!); await f.flush();
  expect(f.calls).toHaveBeenCalledWith(action === 'Stop' ? 'sessions.nativeAgents.stop' : 'sessions.nativeAgents.approve', { sessionId: f.home.sessionId, agentId: 'native-review', executionId: 'execution-review', ...(action === 'Stop' ? {} : { requestId: 'permission', decision: action === 'Allow' ? 'allow' : 'deny' }) }, expect.objectContaining({ env: 'a' }));
  expect(f.view.getByText('Synthetic native action refused')).toBeOnTheScreen();
  await f.view.unmount();
});

test('question options answer the native request rather than the parent turn', async () => {
  const f = await fixture({ question: true }); await open(f.view);
  await openRow(f.view, /^Review permissions,/);
  await fireEvent.press(f.view.getByRole('button', { name: 'Unit tests' }));
  await fireEvent.press(f.view.getByRole('button', { name: 'Continue' })); await f.flush();
  expect(f.calls).toHaveBeenCalledWith('sessions.nativeAgents.answer', expect.objectContaining({ sessionId: f.home.sessionId, agentId: 'native-review', executionId: 'execution-review', requestId: 'choice', reply: { kind: 'answered', answers: { checks: ['unit'] } } }), expect.objectContaining({ env: 'a' }));
  await f.view.unmount();
});

test('a child opens as a read-only page with its runtime under the transcript', async () => {
  const f = await fixture(); await open(f.view);
  await openRow(f.view, /^Token fixer,/); await f.flush();
  const page = topConversation(f.view);
  expect(page.getByText('Token refresh now retries once on a 401; the race is fixed.')).toBeOnTheScreen();
  expect(page.getByText('Claude Code · Claude Opus 5.5 · High')).toBeOnTheScreen();
  // A finished child turn draws no status line under its reply, as Mini's turns don't.
  expect(page.queryByLabelText(/^Claude Opus 5.5, /)).toBeNull();
  expect(page.queryByTestId('live-composer')).not.toBeOnTheScreen();
  expect(page.queryByRole('button', { name: 'Conversation actions' })).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('none hides the feed signal and the registered sheet has an empty state', async () => {
  const f = await fixture({ empty: true });
  expect(f.view.queryByRole('button', { name: /^Sub-agents,/ })).not.toBeOnTheScreen();
  await act(async () => { void liveModals.openUntilClosed('subagents', { target: { environmentId: 'a', sessionId: f.home.sessionId } }); });
  await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
  expect(f.view.getByText('No sub-agents yet')).toBeOnTheScreen();
  await f.view.unmount();
});

test('many rows remain reachable inside the sheet without a cap', async () => {
  const f = await fixture({ many: true }); await open(f.view);
  const sheet = within(f.view.getByTestId('subagents-sheet'));
  expect(sheet.getByRole('button', { name: /^Helper 0,/ })).toBeOnTheScreen();
  expect(sheet.getByRole('button', { name: /^Helper 23,/ })).toBeOnTheScreen();
  expect(sheet.getAllByRole('button', { name: /^Helper / })).toHaveLength(24);
  await f.view.unmount();
});

test('an offline machine disables native actions even when the session is retained', async () => {
  const f = await fixture({ offline: true }); await open(f.view);
  await openRow(f.view, /^Review permissions,/);
  expect(f.view.getAllByRole('button', { name: 'Stop' }).at(-1)).toBeDisabled();
  expect(f.view.getByRole('button', { name: 'Allow' })).toBeDisabled();
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Stop' }).at(-1)!);
  expect(f.calls.mock.calls.filter(([method]) => method.startsWith('sessions.nativeAgents.'))).toEqual([]);
  await f.view.unmount();
});
