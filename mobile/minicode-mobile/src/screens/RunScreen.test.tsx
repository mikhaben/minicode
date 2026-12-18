import { render, screen, within } from '@testing-library/react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { HostDataSource, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Block } from '@minicode/protocol';
import type { Routes } from '../app/types';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { RunScreen } from './RunScreen';

const run = (status: string, detail?: string): Block => ({
  id: 'run-trace', role: 'tool', title: 'Task: Trace ticket refresh paths', kind: 'task', status, ...(detail ? { detail } : {}),
  agentRun: { name: 'Trace ticket refresh paths. Give file and line for each.', model: 'claude-haiku-4-5', steps: [{ id: 'step', kind: 'tool', text: 'Read src/auth.ts', toolKind: 'read', status: 'in_progress' }] },
});

/** `agent-parent` with `block` at the end of its transcript, working while `busy`. */
async function show(block: Block, busy: boolean) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot' && sync.value.session.id === 'agent-parent'
        ? { ...sync, value: { ...sync.value, status: busy ? 'running' : 'idle', session: { ...sync.value.session, busy, blocks: [...sync.value.session.blocks ?? [], block] } } } : sync, cursor) }, options);
    }) as HostDataSource['subscribe'],
  }));
  const props = { route: { key: 'run', name: 'Run', params: { machine: DEMO, sessionId: 'agent-parent', runId: 'run-trace' } }, navigation: {} } as unknown as NativeStackScreenProps<Routes, 'Run'>;
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><RunScreen {...props} /></ChatHarness>);
  await settle(scheduler);
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// Mockup 05 · Crew `threadPage` for a run. Defects: the page loses the brief, a working run shows
// no line with its model and words, or a finished one hides its report.
test("a working built-in run's page shows its brief, then its line with its model and what it does", async () => {
  await show(run('in_progress'), true);
  expect(screen.getByRole('header', { name: 'Trace ticket refresh paths.' })).toBeOnTheScreen();
  expect(screen.getByText('Trace ticket refresh paths. Give file and line for each.')).toBeOnTheScreen();
  // The mock's catalog has no Haiku, so the model reads as the id the harness reported.
  expect(within(screen.getByTestId('run-line')).getByText('Haiku 4.5')).toBeOnTheScreen();
  expect(screen.getByTestId('run-line').props.accessibilityLabel).toBe('Haiku 4.5, Reading file…');
});

test("a run's brief is an incoming message from its parent, not an outlined outgoing bubble", async () => {
  await show(run('in_progress'), true);
  const bubble = screen.getByTestId('incoming-bubble');
  expect(within(bubble).getByText('Trace ticket refresh paths. Give file and line for each.')).toBeOnTheScreen();
  expect(bubble).toHaveStyle({ borderTopLeftRadius: 4 });
  expect(screen.getByTestId('run-brief')).toHaveStyle({ alignSelf: 'flex-start' });
  expect(screen.queryByTestId('user-bubble')).toBeNull();
});

test("a run's bubble holds the prompt its parent sent, not its call's title", async () => {
  const asked = "Unify the phone's model controls into one button.\n\nKeep effort per model.";
  await show({ id: 'run-trace', role: 'tool', title: 'Mobile unified model picker', kind: 'agent', status: 'in_progress', agentRun: { name: 'Mobile unified model picker', prompt: asked, steps: [] } }, true);
  expect(screen.getByRole('header', { name: 'Mobile unified model picker' })).toBeOnTheScreen();
  expect(within(screen.getByTestId('incoming-bubble')).getByText(asked)).toBeOnTheScreen();
  expect(within(screen.getByTestId('run-brief')).queryByText('Mobile unified model picker')).toBeNull();
});

test("a finished run's page ends with its report", async () => {
  await show(run('completed', 'Three paths refresh the ticket.'), false);
  expect(screen.queryByTestId('run-line')).toBeNull();
  expect(within(screen.getByTestId('run-turn')).getByText('Three paths refresh the ticket.')).toBeOnTheScreen();
});

// Defect: a call an earlier turn left open keeps a live line on its page once the session stops.
test('a run left open while the session is idle reads as stopped', async () => {
  await show(run('in_progress'), false);
  expect(screen.queryByTestId('run-line')).toBeNull();
  expect(within(screen.getByTestId('run-turn')).getByText('Stopped')).toBeOnTheScreen();
});

// Owner 2026-10-23, as the desktop's run tab: where the composer would be, the harness logo and
// "{harness} · {model}", working or not. Defects: a run's page has no footer, it drops the logo,
// it hides once the run ends, or it borrows the parent session's effort.
test("a run's page ends with its harness logo, harness and model, also once it finished", async () => {
  await show(run('completed', 'Three paths refresh the ticket.'), false);
  const runtime = within(screen.getByTestId('agent-runtime'));
  expect(runtime.getByTestId('agent-harness:claude')).toBeOnTheScreen();
  expect(runtime.getByText('Claude Code · Haiku 4.5')).toBeOnTheScreen();
});
