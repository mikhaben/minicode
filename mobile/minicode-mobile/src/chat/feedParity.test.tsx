import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import { host, type HostDataSource, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { AgentMessage, Block, HostSession, SessionNote } from '@minicode/protocol';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { readTranscript, saveTranscript } from '../data/transcriptCache';
import { DEMO } from '../testing/chat';
import { launchChat } from '../testing/chatWorld';
import { settle, showWholeTranscript } from '../testing/home';
import { serveDemo } from '../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); });

function session(blocks: Block[], fields: Partial<HostSession['session']> = {}): HostSession {
  return {
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0,
    status: fields.busy ? 'running' : 'idle',
    session: { id: 'parity', cwd: '/synthetic/workspace', harness: 'codex', model: 'codex:default',
      modelSettings: {}, runtimeMode: 'supervised', title: 'Feed parity', blocks, ...fields },
  };
}

function prompt(id: string, text: string, startedAt: number, state: 'running' | 'settled' = 'settled'): Block {
  return { id, role: 'user', text, startedAt, ...(state === 'settled' ? { durationMs: 2000 } : {}), turn: { runId: `run-${id}`, state } };
}

const reply = (id: string, text: string): Block => ({ id, role: 'assistant', text });

test('a sticky answer follows its response time and survives deferred, queued and accepted delivery as one read-only row', async () => {
  const originalSubscribe = host.subscribe;
  let notes: SubscriptionHandlers<'sessionNotes.changed'> | undefined;
  jest.spyOn(host, 'subscribe').mockImplementation(((topic, params, handlers, options) => {
    if (topic !== 'sessionNotes.changed') return originalSubscribe(topic, params, handlers, options);
    notes = handlers as SubscriptionHandlers<'sessionNotes.changed'>;
    return { close() { notes = undefined; }, restart() {}, input() {} };
  }) as HostDataSource['subscribe']);
  const open: SessionNote = { id: 'exports', sessionId: 'parity', kind: 'question', state: 'open', createdAt: 10,
    text: 'Which files should we export?', choices: ['CSV', 'PDF', 'JSON'], multiSelect: true };
  const answered: SessionNote = { ...open, state: 'answered', resolvedBy: 'user', resolvedAt: 30, response: 'CSV\nPDF\nInclude the totals.' };
  const skipped: SessionNote = { ...open, id: 'skipped', text: 'Discard the exports?', state: 'dismissed', resolvedAt: 32 };
  const changed: SessionNote = { ...open, id: 'change', kind: 'question', text: 'Keep original filenames?', state: 'answered',
    response: 'Use dates instead.', resolvedAt: 35 };
  const packet: AgentMessage = { version: 1, kind: 'notice', from: 'parity', to: 'parity', deliveryId: 'sticky:exports',
    origin: { kind: 'user' }, body: 'Async ask exports answered:\nCSV\nPDF\nInclude the totals.' };
  const blocks: Block[] = [
    prompt('ask', 'Check the exports.', 15),
    reply('progress', 'I can export several formats.'),
    { role: 'system', id: 'native-answer', text: '', questionAnswer: { answeredAt: 40, title: 'Native review',
      agentName: 'Export reviewer', items: [{ prompt: 'Which report format?', selected: ['Detailed'], files: ['example.csv'] }] } },
    prompt('later', 'Check the totals.', 45),
    reply('response', 'The totals match.'),
  ];
  const state = (stage: 'deferred' | 'queued' | 'accepted') => session(
    stage === 'accepted' ? [...blocks, { id: 'delivery', role: 'user', text: packet.body, acceptedAt: 50,
      actor: { kind: 'agent', sessionId: 'parity' }, agentMessages: [packet] }, reply('echo', 'I will export CSV and PDF.')] : blocks,
    stage === 'queued' ? { queuedMessages: [{ id: 'sticky-delivery', text: packet.body, agentMessages: [packet] }] } :
      stage === 'deferred' ? { pendingAgentMessages: [packet] } : {},
  );
  const world = await launchChat({ parity: () => state('deferred') });
  await world.openChat('parity');
  await act(async () => notes?.snapshot({ sessionId: 'parity', notes: [open] }, 'n1'));
  expect(screen.queryByTestId('agent-reports')).toBeNull();
  expect(screen.queryByRole('button', { name: /Answered question.*Which files/ })).toBeNull();
  await act(async () => notes?.event({ sessionId: 'parity', notes: [changed, answered, skipped] }, 'n2'));
  const row = () => screen.getByRole('button', { name: /Answered question.*Which files/ });
  const native = () => screen.getByRole('button', { name: /Answered question.*Which report format/ });
  expect(row().props.accessibilityState.expanded).toBe(false);
  expect(screen.queryByText('Include the totals.', { exact: true })).toBeNull();
  expect(screen.queryByText(/Discard the exports/)).toBeNull();
  const ordered = within(screen.getByTestId('transcript')).getAllByRole('button');
  expect(ordered.indexOf(row())).toBeLessThan(ordered.indexOf(native()));
  await fireEvent.press(row());
  expect(screen.getByText('Include the totals.', { exact: true })).toBeOnTheScreen();
  await fireEvent.press(native());
  expect(screen.getByText('example.csv')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: /Answered question.*Keep original filenames/ }));
  expect(screen.getByText('Use dates instead.', { exact: true })).toBeOnTheScreen();

  for (const [index, stage] of (['queued', 'accepted'] as const).entries()) {
    await act(async () => world.resnapshot({ ...state(stage), revision: index + 2 }, `c${index + 2}`));
    await settle(world.scheduler);
    expect(row().props.accessibilityState.expanded).toBe(true);
    expect(screen.queryByText(/Async ask exports answered/)).toBeNull();
    expect(screen.queryByTestId('agent-reports')).toBeNull();
  }
  expect(screen.getByText('I will export CSV and PDF.')).toBeOnTheScreen();
});

test('a settled snapshot shows the final prose and keeps earlier live updates in expandable history', async () => {
  const progress = reply('progress', 'I am checking the exported rows.');
  const reading: Block = { id: 'read', role: 'tool', callId: 'read', kind: 'read', title: 'Read report.csv', status: 'in_progress' };
  const live = session([prompt('run', 'Verify totals.', 20, 'running'), progress, reading], { busy: true });
  const world = await launchChat({ parity: () => live });
  await world.openChat('parity');
  expect(screen.getByText('I am checking the exported rows.')).toBeOnTheScreen();
  expect(screen.getByTestId('work-row')).toBeOnTheScreen();

  const final = [
    prompt('run', 'Verify totals.', 20),
    progress, reading, reply('result', 'The totals match.'), reply('follow-on', 'The export is ready.'),
  ];
  await act(async () => world.resnapshot({ ...session(final), revision: 2 }, 'c2'));
  await settle(world.scheduler);
  expect(screen.getByText('The totals match.')).toBeOnTheScreen();
  expect(screen.getByText('The export is ready.')).toBeOnTheScreen();
  expect(screen.queryByTestId('work-row')).toBeNull();
  expect(screen.queryByText('I am checking the exported rows.')).toBeNull();
  const history = screen.getByRole('button', { name: 'Show earlier updates' });
  expect(within(screen.getByTestId('turn:agent:run')).getByTestId('turn-footer')).toContainElement(history);
  await fireEvent.press(history);
  expect(screen.getByText('I am checking the exported rows.')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Hide earlier updates' }));
  expect(screen.queryByText('I am checking the exported rows.')).toBeNull();
  const footer = within(screen.getByTestId('turn:agent:run')).getByTestId('turn-footer');
  await fireEvent.press(within(footer).getByRole('button', { name: 'Copy' }));
  expect(Clipboard.setStringAsync).toHaveBeenLastCalledWith('The totals match.\n\nThe export is ready.');
  await fireEvent.press(within(footer).getByRole('button', { name: 'Add to notes' }));
  await settle(world.scheduler);
  expect(world.called('notes.upsert')).toContainEqual({ method: 'notes.upsert', params: { note: expect.objectContaining({
    sourceBlockId: 'follow-on', body: 'The totals match.\n\nThe export is ready.',
  }) } });
});

test('a saved turn excludes newer agents until the live snapshot places them', async () => {
  const first = 1791460501000;
  const older = [prompt('first', 'Start.', first), reply('first-reply', 'Started.')];
  const saved = { ...session(older, { id: 'agent-parent' }), updatedAt: first + 1000, projectId: 'project-atlas' };
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  let parent: SubscriptionHandlers<'session'> | undefined;
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session' || (params as { sessionId?: string }).sessionId !== 'agent-parent') return source.subscribe(topic, params, handlers, options);
      parent = handlers as SubscriptionHandlers<'session'>;
      return { close() { parent = undefined; }, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  }));
  saveTranscript(DEMO, { session: saved }, Date.now());
  expect(readTranscript(DEMO, 'agent-parent')?.session.updatedAt).toBe(saved.updatedAt);
  await render(<App />);
  await settle(scheduler);
  await act(async () => navigationRef.navigate('Chat', { machine: DEMO, sessionId: 'agent-parent', projectId: 'project-atlas' }));
  await settle(scheduler);
  await showWholeTranscript();
  const firstTurn = within(screen.getByTestId('turn:agent:first'));
  expect(firstTurn.getByRole('button', { name: /Token fixer/ })).toBeOnTheScreen();
  expect(firstTurn.queryAllByRole('button', { name: /Docs updater|Test writer/ })).toHaveLength(0);
  const blocks = [...older, prompt('next', 'Update docs.', first + 2000), reply('next-reply', 'Updated.')];
  await act(async () => parent?.snapshot({ kind: 'snapshot', value: { ...saved, revision: 2, updatedAt: first + 31000,
    session: { ...saved.session, blocks } } }, 'current'));
  await settle(scheduler);
  await showWholeTranscript();
  expect(within(screen.getByTestId('turn:agent:next')).getByRole('button', { name: /Docs updater/ })).toBeOnTheScreen();
});

test('opening a partial history window places children only under loaded turns that could have started them', async () => {
  const first = 1791460530000;
  const report: AgentMessage = { version: 1, kind: 'outcome', status: 'settled', from: 'agent-token-fixer', to: 'agent-parent', body: 'Fixed the retry.' };
  const recent: Block[] = [prompt('agent-parent-test', 'Check the regression.', first), reply('last-reply', 'The regression is covered.'),
    { id: 'late', role: 'user', text: 'raw', startedAt: first + 3000, turn: { runId: 'late-run', state: 'settled' }, agentMessages: [report] },
    reply('thanks', 'Received.')];
  const older = [prompt('agent-parent-ask', 'Start the review.', first - 29000), reply('older', 'Started the review.')];
  const value = { ...session(recent, { id: 'agent-parent' }), projectId: 'project-atlas' };
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  let parent: SubscriptionHandlers<'session'> | undefined;
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session' || (params as { sessionId?: string }).sessionId !== 'agent-parent') return source.subscribe(topic, params, handlers, options);
      parent = handlers as SubscriptionHandlers<'session'>;
      queueMicrotask(() => parent?.snapshot({ kind: 'snapshot', value, window: { hasOlder: true, firstBlockId: 'agent-parent-test' } }, 'partial'));
      return { close() { parent = undefined; }, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  }));
  await render(<App />);
  await settle(scheduler);
  await act(async () => navigationRef.navigate('Chat', { machine: DEMO, sessionId: 'agent-parent', projectId: 'project-atlas' }));
  await settle(scheduler);
  await showWholeTranscript();
  expect(screen.getByText('The regression is covered.')).toBeOnTheScreen();
  const latest = () => within(screen.getByTestId('turn:agent:agent-parent-test'));
  expect(latest().getByRole('button', { name: /Test writer/ })).toBeOnTheScreen();
  expect(latest().queryByRole('button', { name: /Token fixer|Docs updater/ })).toBeNull();
  expect(screen.getByRole('button', { name: /Message from Token fixer/ })).toBeOnTheScreen();
  await act(async () => parent?.snapshot({ kind: 'snapshot', value: { ...value, revision: 2,
    session: { ...value.session, blocks: [...older, ...recent] } }, window: { hasOlder: false, firstBlockId: 'agent-parent-ask' } }, 'complete'));
  await settle(scheduler);
  await showWholeTranscript();
  const previous = within(screen.getByTestId('turn:agent:agent-parent-ask'));
  expect(previous.getByRole('button', { name: /Token fixer/ })).toBeOnTheScreen();
  expect(previous.getByRole('button', { name: /Docs updater/ })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /Message from Token fixer/ })).toBeNull();
  expect(latest().getByRole('button', { name: /Test writer/ })).toBeOnTheScreen();
});
