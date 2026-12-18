import { act, fireEvent, render } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { MachineAccess } from '@minicode/client';
import type { SubscriptionHandlers } from '@minicode/host';
import type { PendingQuestion, SessionSync } from '@minicode/protocol';
import { createLiveRuntime } from '../app/source';
import { colors } from '../theme/tokens';
import { LiveApp } from './LiveApp';

beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());

async function conversation(change?: (question: PendingQuestion) => void) {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', environmentId: 'a', scheduler, app: 'minibot' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_id, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => {
    if (!change || topic !== 'session') return host.subscribe(topic, params, handlers, { ...options, env });
    const sink = handlers as SubscriptionHandlers<'session'>;
    const fix = (sync: SessionSync): SessionSync => (sync.kind === 'snapshot' || sync.kind === 'delta') && sync.value.session.pendingQuestion
      ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, pendingQuestion: (() => { const copy = structuredClone(sync.value.session.pendingQuestion); change(copy); return copy; })() } } } as SessionSync : sync;
    return host.subscribe('session', params as { sessionId: string }, { ...sink, snapshot: (sync, cursor) => sink.snapshot(fix(sync), cursor), event: (sync, cursor) => sink.event(fix(sync), cursor) }, { ...options, env });
  } };
  const calls = jest.spyOn(host, 'call');
  const machineList = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
  const runtime = createLiveRuntime({ host, machines, preference: { read: async () => 'a', write: async () => {} }, machineList: { getSnapshot: () => machineList, subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  const view = await render(<LiveApp runtime={runtime} />);
  const flush = async (ms = 0) => { await act(async () => { scheduler.advance(ms); await Promise.resolve(); scheduler.advance(0); }); };
  await flush(); await flush();
  await act(async () => { await host.call('sessions.send', { sessionId: home.sessionId, text: 'question' }); });
  await flush(360);
  const allow = async () => {
    await fireEvent.press(view.getByRole('button', { name: 'Allow' }));
    await flush(120); await flush();
    calls.mockClear();
  };
  return { view, calls, flush, allow };
}
async function asking() {
  const opened = await conversation();
  await opened.allow();
  return opened;
}
const ONLY_WRITTEN = (question: PendingQuestion) => {
  question.questions = [{ id: 'free', prompt: 'Anything else?', multiSelect: false, allowCustom: true, options: [] }];
};
const answerReplies = (calls: jest.SpyInstance) => calls.mock.calls.filter(([method]) => method === 'sessions.answer').map(([, params]) => (params as { reply: unknown }).reply);
const messageCalls = (calls: jest.SpyInstance) => calls.mock.calls.filter(([method]) => ['sessions.send', 'sessions.queue', 'sessions.steer'].includes(method as string));

test.each(['the answer sent', 'another option', 'Skip'] as const)('Other is answered in the conversation composer, not the card, and %s brings back the untouched draft without sending it', async ending => {
  const { view, calls, flush } = await asking();
  await fireEvent.changeText(view.getByTestId('live-composer'), 'My follow-up');
  await fireEvent.press(view.getByRole('button', { name: 'Other' }));
  const field = view.getByTestId('live-composer');
  expect(field.props.accessibilityLabel).toBe('Other answer: Which approach?');
  expect(field).toHaveDisplayValue('');
  expect(view.getByRole('button', { name: 'Attach' })).toBeDisabled();
  await fireEvent.changeText(field, 'Only the parser');
  if (ending === 'the answer sent') await fireEvent.press(view.getAllByRole('button', { name: 'Continue' }).at(-1)!);
  else if (ending === 'another option') await fireEvent.press(view.getByRole('button', { name: 'Small change' }));
  else await fireEvent.press(view.getByRole('button', { name: 'Skip' }));
  await flush();
  expect(view.getByTestId('live-composer').props.accessibilityLabel).not.toMatch(/^Other answer/);
  expect(view.getByTestId('live-composer')).toHaveDisplayValue('My follow-up');
  expect(messageCalls(calls)).toEqual([]);
  if (ending === 'the answer sent') expect(calls.mock.calls.filter(([method]) => method === 'sessions.answer').map(([, params]) => (params as { reply: unknown }).reply))
    .toEqual([{ kind: 'answered', answers: { next: ['__custom__'] }, custom: { next: 'Only the parser' } }]);
  await view.unmount();
});

test('the composer wears the question card colour only while it is the answer field, so it never passes for the message field', async () => {
  const { view } = await asking();
  const outlined = (node: ReturnType<typeof view.getByTestId> | null): boolean => !!node && (JSON.stringify(node.props.style ?? '').includes(colors.ask) || outlined(node.parent));
  expect(outlined(view.getByTestId('live-composer'))).toBe(false);
  await fireEvent.press(view.getByRole('button', { name: 'Other' }));
  expect(outlined(view.getByTestId('live-composer'))).toBe(true);
  await view.unmount();
});

test('a question taking only typed text that arrives while the composer holds a message leaves the message there and offers Other, whose answer goes from the composer before the message returns', async () => {
  const { view, calls, flush, allow } = await conversation(ONLY_WRITTEN);
  await fireEvent.changeText(view.getByTestId('live-composer'), 'My follow-up');
  await allow();
  expect(view.getByText('Anything else?')).toBeOnTheScreen();
  expect(view.getByTestId('live-composer')).toHaveDisplayValue('My follow-up');
  expect(view.getByTestId('live-composer').props.accessibilityLabel).not.toMatch(/^Other answer/);
  expect(view.getByRole('button', { name: 'Other' }).props.accessibilityState).toMatchObject({ selected: false });
  await fireEvent.changeText(view.getByTestId('live-composer'), '');
  await flush();
  expect(view.getByTestId('live-composer').props.accessibilityLabel).not.toMatch(/^Other answer/);
  await fireEvent.changeText(view.getByTestId('live-composer'), 'My follow-up');
  await fireEvent.press(view.getByRole('button', { name: 'Other' }));
  expect(view.getByTestId('live-composer').props.accessibilityLabel).toBe('Other answer: Anything else?');
  await fireEvent.changeText(view.getByTestId('live-composer'), 'Keep it small');
  await fireEvent.press(view.getAllByRole('button', { name: 'Continue' }).at(-1)!);
  await flush();
  expect(answerReplies(calls)).toEqual([{ kind: 'answered', answers: { free: ['__custom__'] }, custom: { free: 'Keep it small' } }]);
  expect(view.getByTestId('live-composer')).toHaveDisplayValue('My follow-up');
  expect(messageCalls(calls)).toEqual([]);
  await view.unmount();
});

test('a question taking only typed text binds an idle, empty composer at once', async () => {
  const { view, allow } = await conversation(ONLY_WRITTEN);
  await allow();
  expect(view.getByTestId('live-composer').props.accessibilityLabel).toBe('Other answer: Anything else?');
  expect(view.getByRole('button', { name: 'Other' }).props.accessibilityState).toMatchObject({ selected: true });
  await view.unmount();
});
