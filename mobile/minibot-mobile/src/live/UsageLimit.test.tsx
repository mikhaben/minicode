import { act, fireEvent, render, within } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { HostError, type HostStatus } from '@minicode/host';
import type { HostSession, MinibotProfile, SessionSync, UsageLimit } from '@minicode/protocol';
import { createLiveRuntime, refKey } from '../app/source';
import { LiveApp } from './LiveApp';

const ref = { environmentId: 'a', sessionId: 'home' };
const machines = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: ref.sessionId, projectId: 'project', cwd: '/synthetic' } };
const paused = (revision: number, harness: string, usageLimit?: UsageLimit): HostSession => ({ app: 'minibot', projectId: 'project', createdAt: 1, updatedAt: revision, revision, status: 'idle', session: {
  id: ref.sessionId, cwd: '/synthetic', title: 'Mini', harness, model: `${harness}:synthetic`, modelSettings: {}, runtimeMode: 'supervised', busy: false, ...(usageLimit ? { usageLimit } : {}),
  blocks: [{ id: 'u1', role: 'user', text: 'Tidy the notes', turn: { runId: 'r1', state: 'settled' } }, { id: 'a1', role: 'assistant', text: 'Started on it.' }],
} });

async function app(harness: string, limit: UsageLimit, failures: Error[]) {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const call = jest.spyOn(host, 'call').mockImplementation((async (method: string) => {
    if (method === 'sessions.usageLimit.update' && failures.length) throw failures.shift();
    return { sessionId: 'home', revision: 2 };
  }) as never);
  const status = { kind: 'open', welcome: {} } as unknown as HostStatus;
  const runtime = createLiveRuntime({ host, preference: { read: async () => ref.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      if (topic === 'session') feed = handlers.snapshot as typeof feed;
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  await act(async () => {});
  await act(async () => feed!({ kind: 'snapshot', value: paused(1, harness, limit) }, '1'));
  const updates = () => call.mock.calls.filter(([method]) => method === 'sessions.usageLimit.update').map(([, params, options]) => ({ params, commandId: (options as { commandId?: string } | undefined)?.commandId }));
  return { view, runtime, updates, show: (revision: number, next?: UsageLimit) => act(async () => feed!({ kind: 'snapshot', value: paused(revision, harness, next) }, String(revision))) };
}
const lost = () => new HostError('Synthetic lost usage-limit receipt', { kind: 'disconnected', uncertain: true });

test.each([
  ['pi', { resumeAtReset: false }],
  ['opencode', { resumeAtReset: false }],
  ['claude', { resetsAt: Date.now() + 3_600_000, resumeAtReset: false, accountBlock: 'creditsExhausted' as const }],
])('a %s usage-limit Dismiss shows a refusal, then retries an unknown outcome with the same command in its conversation', async (harness, limit) => {
  const f = await app(harness, limit, [new Error('Synthetic refusal'), lost()]);
  try {
    const card = within(f.view.getByLabelText('Usage limit'));
    await fireEvent.press(card.getByRole('button', { name: 'Dismiss' }));
    expect(card.getByRole('alert')).toHaveTextContent('Synthetic refusal');
    expect(card.getByRole('button', { name: 'Dismiss' })).toBeEnabled();
    await fireEvent.press(card.getByRole('button', { name: 'Dismiss' }));
    expect(card.getByText('Outcome unknown. Retry uses the same command.')).toBeOnTheScreen();
    expect(card.getByRole('button', { name: 'Dismiss' })).toBeDisabled();
    await f.show(2);
    expect(f.view.queryByLabelText('Usage limit')).toBeNull();
    await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' }));
    const [, uncertain, retried] = f.updates();
    expect(retried).toEqual(uncertain); expect(uncertain.commandId).toEqual(expect.any(String));
    expect(uncertain.params).toEqual({ sessionId: 'home', dismiss: true });
    expect(f.view.queryByText('Outcome unknown. Retry uses the same command.')).toBeNull();
  } finally { await f.view.unmount(); f.runtime.dispose(); }
});

test('a refused retry after dismissal reports the failure without blaming a later limit', async () => {
  const f = await app('pi', {}, [lost(), new Error('Dismiss refused')]);
  try {
    await fireEvent.press(f.view.getByRole('button', { name: 'Dismiss' }));
    await f.show(2);
    await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' }));
    expect(f.view.getByText(/Dismiss refused/)).toBeOnTheScreen();
    await f.show(3, { accountBlock: 'accountRestricted' });
    expect(within(f.view.getByLabelText('Usage limit')).queryByText(/Dismiss refused/)).toBeNull();
    expect(f.updates()[1]).toEqual(f.updates()[0]);
  } finally { await f.view.unmount(); f.runtime.dispose(); }
});

test('a refused retry from another conversation identifies the affected machine', async () => {
  const f = await app('claude', {}, [lost(), new Error('Limit update refused')]);
  try {
    const side = { environmentId: 'a', sessionId: 'side' };
    await act(async () => { await f.runtime.source.client.commands.execute(`${refKey(side)}:usageLimit`, 'a', 'sessions.usageLimit.update', { sessionId: 'side', dismiss: true }); });
    await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' }));
    expect(f.view.getByText(/Synthetic.*Limit update refused/)).toBeOnTheScreen();
    expect(f.updates()[1]).toEqual(f.updates()[0]);
  } finally { await f.view.unmount(); f.runtime.dispose(); }
});

test('an unknown Resume at reset outcome offers its same-command retry on the card', async () => {
  const f = await app('claude', { resetsAt: Date.now() + 3_600_000, resumeAtReset: false }, [lost()]);
  try {
    const card = within(f.view.getByLabelText('Usage limit'));
    await fireEvent.press(card.getByRole('switch', { name: 'Resume at reset' }));
    expect(card.getByText('Outcome unknown. Retry uses the same command.')).toBeOnTheScreen();
    expect(f.view.getAllByRole('button', { name: 'Retry same command' })).toHaveLength(1);
    await fireEvent.press(card.getByRole('button', { name: 'Retry same command' }));
    const [uncertain, retried] = f.updates();
    expect(uncertain.params).toEqual({ sessionId: 'home', resumeAtReset: true });
    expect(retried).toEqual(uncertain); expect(uncertain.commandId).toEqual(expect.any(String));
  } finally { await f.view.unmount(); f.runtime.dispose(); }
});

test("another conversation's unknown usage-limit outcome stays reachable under Unconfirmed actions", async () => {
  const f = await app('claude', { resetsAt: Date.now() + 3_600_000, resumeAtReset: false }, [lost()]);
  try {
    const side = { environmentId: 'a', sessionId: 'side' };
    await act(async () => { await f.runtime.source.client.commands.execute(`${refKey(side)}:usageLimit`, 'a', 'sessions.usageLimit.update', { sessionId: 'side', dismiss: true }); });
    const unconfirmed = within(f.view.getByLabelText('Unconfirmed actions'));
    expect(unconfirmed.getByText('Synthetic · Usage limit')).toBeOnTheScreen();
    await fireEvent.press(unconfirmed.getByRole('button', { name: 'Retry same command' }));
    const [uncertain, retried] = f.updates();
    expect(uncertain.params).toEqual({ sessionId: 'side', dismiss: true });
    expect(retried).toEqual(uncertain); expect(uncertain.commandId).toEqual(expect.any(String));
    expect(f.view.queryByLabelText('Unconfirmed actions')).toBeNull();
  } finally { await f.view.unmount(); f.runtime.dispose(); }
});
