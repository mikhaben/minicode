import { fireEvent, render, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import type { SessionNote } from '@minicode/protocol';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { retained } from '../app/types';
import { getSessionIndex } from '../data/sessionIndex';
import { sessionState } from '../data/sessionStore';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { AgentRequests } from './AgentRequests';

type Mock = ReturnType<typeof createMockHost>;
type Calls = { method: string; params: { sessionId?: string; runId?: string } }[];
/**
 * The agents world, recording calls. `answer` replaces how `sessions.answer` reaches the mock;
 * `frozen` drops every list and session event after the first snapshot, as when the screen has
 * not heard of a change yet.
 */
function world({ answer, frozen = false, asks = [] }: { asks?: SessionNote[]; answer?: (source: Mock, params: unknown) => Promise<unknown>; frozen?: boolean } = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  const calls: Calls = [];
  let notes = asks;
  const asking = <T extends { id: string }>(row: T) => notes.some(note => note.sessionId === row.id) ? { ...row, openAsk: { kind: 'question' as const, title: 'Question' } } : row;
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => {
      calls.push({ method, params: params as Calls[number]['params'] });
      if (asks.length && method === 'sessionNotes.list') return Promise.resolve({ sessionId: (params as { sessionId: string }).sessionId, notes });
      if (asks.length && (method === 'sessionNotes.respond' || method === 'sessionNotes.dismiss')) {
        const { noteId } = params as { noteId: string };
        notes = notes.filter(note => note.id !== noteId);
        return Promise.resolve({});
      }
      return method === 'sessions.answer' && answer ? answer(source, params) : source.call(method, params, options);
    }) as HostDataSource['call'],
    subscribe: ((topic, params, handlers, options) => {
      if (asks.length && topic === 'sessionNotes.changed') {
        const { sessionId } = params as { sessionId: string };
        queueMicrotask(() => (handlers as SubscriptionHandlers<'sessionNotes.changed'>).snapshot({ sessionId, notes: notes.filter(note => note.sessionId === sessionId) }, '1'));
        return { close() {}, restart() {}, input() {} };
      }
      if (asks.length && topic === 'sessions.list') {
        const list = handlers as SubscriptionHandlers<'sessions.list'>;
        return source.subscribe('sessions.list', params as TopicParams<'sessions.list'>, { ...list, snapshot: (rows, cursor) => list.snapshot(Array.isArray(rows) ? rows.map(asking) : rows, cursor) }, options);
      }
      return source.subscribe(topic, params, frozen && (topic === 'session' || topic === 'sessions.list')
      ? { ...(handlers as SubscriptionHandlers<'session'>), event() {} } as never : handlers, options);
    }) as HostDataSource['subscribe'],
  }));
  return { scheduler, source, calls };
}
const Requests = ({ shown = true }: { shown?: boolean }) => <ChatHarness sessionId="agent-parent" projectId="project-atlas">{shown ? <AgentRequests rootId="agent-parent" /> : null}</ChatHarness>;
async function answerFormat() {
  await fireEvent.press(screen.getByRole('radio', { name: 'JSON files' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// R6, "everything rerouting to me". Defects: an agent's request has no card in the parent, the
// answer carries the parent's ids, or the card stays after the grandchild got its answer.
test("the parent answers its grandchild's question with the grandchild's ids, and the card leaves both places", async () => {
  const { scheduler, calls } = world();
  await render(<Requests />);
  await settle(scheduler);
  expect(screen.getByText('Docs updater')).toBeTruthy();
  expect(screen.getByText('Token fixer › Fixture builder')).toBeTruthy();
  expect(screen.getByText('Fixture format')).toBeTruthy();
  await answerFormat();
  await settle(scheduler);
  expect(calls.find(call => call.method === 'sessions.answer')?.params).toMatchObject({ sessionId: 'agent-fixture-builder', runId: 'run-agent-fixture-builder', requestId: 'agent-fixture-builder/question' });
  expect(screen.queryByText('Fixture format')).toBeNull();
  expect(screen.queryByText('Token fixer › Fixture builder')).toBeNull();
  expect(getSessionIndex(DEMO).getSummary('agent-fixture-builder')?.needsInput).toBeFalsy();
  // The approval of the other agent still waits, and Allow decides it in that agent's session.
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(scheduler);
  expect(calls.find(call => call.method === 'sessions.approve')?.params).toMatchObject({ sessionId: 'agent-docs-updater', runId: 'run-agent-docs-updater' });
  expect(screen.queryByText('Docs updater')).toBeNull();
});

// D237: a request answered elsewhere leaves quietly. Defect: the parent shows the refusal as an error.
test('a request already answered elsewhere leaves without an error', async () => {
  const { scheduler } = world({
    frozen: true,
    answer: async (source, params) => {
      await source.call('sessions.answer', params as never);
      return source.call('sessions.answer', params as never);
    },
  });
  await render(<Requests />);
  await settle(scheduler);
  await answerFormat();
  await settle(scheduler);
  expect(screen.queryByText('Fixture format')).toBeNull();
  expect(screen.queryByText(/is not open/)).toBeNull();
  expect(retained(sessionState(DEMO, 'agent-fixture-builder'))?.session.pendingQuestion).toBeTruthy();
});

// D237: an answer whose delivery is uncertain recovers in the view that sent it. Defect: once its
// card is gone, the parent chat opened again loses the retry.
test('an unconfirmed answer sent from the parent keeps its retry there after the chat opens again', async () => {
  const { scheduler } = world({
    answer: async (source, params) => {
      await source.call('sessions.answer', params as never);
      throw new HostError('The connection dropped', { uncertain: true });
    },
  });
  await render(<Requests />);
  await settle(scheduler);
  await answerFormat();
  await settle(scheduler);
  expect(screen.queryByText('Fixture format')).toBeNull();
  expect(screen.getByText(/^Answer delivery not confirmed/)).toBeTruthy();
  await screen.rerender(<Requests shown={false} />);
  expect(screen.queryByText(/^Answer delivery not confirmed/)).toBeNull();
  await screen.rerender(<Requests />);
  await settle(scheduler);
  expect(screen.getByText(/^Answer delivery not confirmed/)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Retry original command' })).toBeTruthy();
});

// D237 Operator cards. Defects: a driven session's request has no card in the Operator chat, the
// card lacks its project, or the answer goes to the Operator.
test("an Operator's chat answers a driven session in another project, labelled by that project", async () => {
  const { scheduler, source, calls } = world();
  const created = await source.call('sessions.create', { projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await source.call('sessions.send', { sessionId: created.sessionId, text: 'question' }); scheduler.advance(360);
  await render(<ChatHarness sessionId="agent-operator" projectId="project-notes"><AgentRequests rootId="agent-operator" extra={[created.sessionId]} /></ChatHarness>);
  await settle(scheduler);
  expect(screen.getByText('minicode · question')).toBeTruthy();
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(scheduler, 120);
  expect(calls.find(call => call.method === 'sessions.approve')?.params).toMatchObject({ sessionId: created.sessionId });
  await settle(scheduler);
  expect(screen.getByText('minicode · question')).toBeTruthy();
  await fireEvent.press(screen.getByRole('radio', { name: 'Small change' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(calls.find(call => call.method === 'sessions.answer')?.params).toMatchObject({ sessionId: created.sessionId });
  expect(screen.queryByText('minicode · question')).toBeNull();
});

test("a grandchild's async question is answered or skipped from the parent, and its card leaves", async () => {
  const asker = 'agent-fixture-builder';
  const { scheduler, calls } = world({ asks: [
    { id: 'n1', sessionId: asker, kind: 'question', text: 'Which exports stay?', choices: ['CSV', 'PDF', 'JSON'], multiSelect: true, state: 'open', createdAt: 1 },
    { id: 'n2', sessionId: asker, kind: 'question', text: 'Keep the old fixtures?', choices: ['Keep', 'Drop'], state: 'open', createdAt: 2 },
  ] });
  await render(<Requests />);
  await settle(scheduler);
  const card = (prompt: string) => within(screen.getAllByLabelText('Question').find(item => within(item).queryByText(prompt))!);
  expect(card('Which exports stay?').getByText('Token fixer › Fixture builder')).toBeOnTheScreen();
  await fireEvent.press(card('Which exports stay?').getByRole('checkbox', { name: 'CSV' }));
  await fireEvent.press(card('Which exports stay?').getByRole('checkbox', { name: 'JSON' }));
  await fireEvent.press(card('Which exports stay?').getByRole('button', { name: 'Continue' }));
  await settle(scheduler);
  expect(calls.find(call => call.method === 'sessionNotes.respond')?.params).toEqual({ noteId: 'n1', action: 'answer', choices: ['CSV', 'JSON'] });
  expect(screen.queryByText('Which exports stay?')).toBeNull();
  await fireEvent.press(card('Keep the old fixtures?').getByRole('button', { name: 'Skip' }));
  await settle(scheduler);
  expect(calls.find(call => call.method === 'sessionNotes.dismiss')?.params).toEqual({ noteId: 'n2' });
  expect(screen.queryByText('Keep the old fixtures?')).toBeNull();
});
