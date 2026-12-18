import { act, fireEvent, render, within } from '@testing-library/react-native';
import { settleSheets } from '@minicode/modals/testing';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { HostError, type SubscriptionHandlers } from '@minicode/host';
import type { MachineAccess } from '@minicode/client';
import type { CommandReceipt, HostSession, SessionSync } from '@minicode/protocol';
import { BACKGROUND_TASK_SAMPLES } from '@minicode/minibot/demo';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';

beforeEach(() => jest.useFakeTimers());
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });
const sample = (id: string) => BACKGROUND_TASK_SAMPLES.find(item => item.id === id)!.value;

async function fixture({ state = 'command-only', delivery = 'accepted', side = false, offline = false, output = 'ready' }: {
  state?: string; delivery?: 'accepted' | 'refused' | 'pending' | 'uncertain'; side?: boolean; offline?: boolean;
  output?: 'ready' | 'loading' | 'missing' | 'empty' | 'error';
} = {}) {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', scheduler, app: 'minibot', environmentId: 'a' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const created = side ? await host.call('sessions.create', { projectId: home.projectId, harness: 'claude', model: 'claude:opus', runtimeMode: 'supervised', presentation: { title: 'Build side' } }) : undefined;
  const target = { environmentId: 'a', sessionId: created?.sessionId ?? home.sessionId };
  let value = sample(state), revision = 10;
  const feeds: { full: boolean; sink: SubscriptionHandlers<'session'>; closed: jest.Mock }[] = [];
  const project = (base: HostSession, full: boolean): HostSession => ({ ...base, ...value, projectId: home.projectId, revision,
    session: { ...value.session, id: target.sessionId, title: side ? 'Build side' : 'Mini',
      blocks: value.session.blocks?.map(block => (!full || output === 'empty') && block.role === 'tool' ? { ...block, detail: undefined, preview: block.preview ? { ...block.preview, output: undefined } : undefined } : block),
    },
  });
  const unavailable = { kind: 'failed' as const, reason: 'disconnected' as const, message: 'Synthetic offline' };
  const machines: MachineAccess = {
    status: () => offline ? unavailable : host.status,
    subscribeStatus: (_id, fn) => host.onStatus(fn),
    subscribe(topic, params, handlers, env, options) {
      if (topic !== 'session' || (params as { sessionId: string }).sessionId !== target.sessionId) return host.subscribe(topic, params, handlers, { ...options, env });
      const sink = handlers as SubscriptionHandlers<'session'>, full = (params as { view?: string }).view !== 'chat';
      const closed = jest.fn(), feed = { sink, full, closed }; feeds.push(feed);
      if (full && output !== 'ready') {
        queueMicrotask(() => {
          if (output === 'missing') sink.end?.('not_found');
          else if (output === 'error') sink.end?.('forbidden');
          else if (output === 'empty') sink.snapshot({ kind: 'snapshot', value: project({} as HostSession, true) }, 'empty');
        });
        return { close: closed, restart() {}, input() {} };
      }
      const receive = (sync: SessionSync, cursor: string) => { if (sync.kind === 'snapshot') sink.snapshot({ kind: 'snapshot', value: project(sync.value, full) }, cursor); };
      const sub = host.subscribe('session', params as { sessionId: string }, { ...sink, snapshot: receive, event: receive }, { ...options, env });
      return { ...sub, close() { closed(); sub.close(); } };
    },
  };
  let release: (() => void) | undefined, cancelCount = 0;
  const actual = host.call.bind(host);
  const calls = jest.spyOn(host, 'call').mockImplementation((async (method, params, options) => {
    if (method !== 'sessions.cancel') return actual(method, params, options);
    cancelCount++;
    if (delivery === 'refused') throw new Error('Synthetic cancellation refused');
    if (delivery === 'uncertain' && cancelCount === 1) throw new HostError('Synthetic receipt lost', { kind: 'disconnected', uncertain: true });
    const result = { commandId: options?.commandId ?? 'synthetic-command', sessionId: target.sessionId, revision };
    if (delivery === 'pending') return new Promise<CommandReceipt>(resolve => { release = () => resolve(result); });
    return result;
  }) as typeof host.call);
  const list = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://synthetic.invalid', state: 'paired' as const, history: [] }], unsaved: false };
  const runtime = createLiveRuntime({ host, machines, synthetic: true, preference: { read: async () => 'a', write: async () => {} }, machineList: { getSnapshot: () => list, subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  const view = await render(<LiveApp runtime={runtime} previewPath={side ? `session/a/${target.sessionId}` : undefined} />);
  const flush = async () => { await act(async () => { scheduler.advance(0); jest.runAllTicks(); await Promise.resolve(); scheduler.advance(0); }); };
  await flush(); await flush();
  const emit = async (next: string) => {
    value = sample(next); revision++;
    await act(async () => { for (const feed of feeds) if (!feed.closed.mock.calls.length) feed.sink.snapshot({ kind: 'snapshot', value: project({} as HostSession, feed.full) }, String(revision)); });
  };
  const end = async (reason: 'forbidden' | 'resync' | 'environment_offline') => { await act(async () => { for (const feed of feeds) if (!feed.closed.mock.calls.length) {
    if (reason === 'resync') feed.sink.event({ kind: 'unknown' }, 'resync');
    else feed.sink.end?.(reason);
  } }); };
  return { view, runtime, target, feeds, calls, flush, emit, end, release: async () => { await act(async () => release?.()); }, cancels: () => calls.mock.calls.filter(([method]) => method === 'sessions.cancel') };
}
async function settle() { await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets()); }
async function ask(f: Awaited<ReturnType<typeof fixture>>) { await fireEvent.press(f.view.getByRole('button', { name: 'Stop' })); await settle(); }

test('marked commands stay inline, have live state after yielding, and load only selected recorded detail until close', async () => {
  const f = await fixture();
  expect(f.view.getByRole('button', { name: /^pnpm build, / })).toBeOnTheScreen();
  expect(f.feeds.filter(feed => feed.full)).toHaveLength(0);
  expect(f.view.queryByText(/"phase"/)).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: /^pnpm build, / })); await settle(); await f.flush();
  expect(f.view.getByText('  {"phase":"build"}\n')).toBeOnTheScreen();
  const full = f.feeds.find(feed => feed.full)!;
  expect(f.feeds.filter(feed => feed.full)).toHaveLength(1);
  await f.emit('wake');
  expect(full.closed).not.toHaveBeenCalled();
  expect(f.view.getByText('  {"phase":"build"}\n')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Close' })); await settle();
  expect(full.closed).toHaveBeenCalledTimes(1);
  expect(f.feeds.find(feed => !feed.full)!.closed).not.toHaveBeenCalled();
  const transcript = within(f.view.getByTestId('live-transcript'));
  expect(transcript.getByText('Background task finished · Build finished')).toBeOnTheScreen();
  expect(transcript.getAllByRole('button', { name: /^pnpm build, / })).toHaveLength(1);
  await f.view.unmount();
});

test('idle composer Stop confirms recursively, acceptance alone keeps work, and a sendable draft stays Send', async () => {
  const f = await fixture();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Keep this draft');
  expect(f.view.getByRole('button', { name: 'Send' })).toBeEnabled();
  expect(f.view.queryByRole('button', { name: 'Stop' })).toBeNull();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), '');
  await ask(f);
  expect(f.view.getByText('Stop all work?')).toBeOnTheScreen();
  expect(f.cancels()).toHaveLength(0);
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop all' })); await settle(); await f.flush();
  expect(f.cancels()).toHaveLength(1);
  expect(f.cancels()[0][1]).toEqual({ sessionId: f.target.sessionId, agents: true });
  expect(f.view.getByRole('button', { name: /^pnpm build, / })).toBeOnTheScreen();
  await ask(f);
  expect(f.view.getByRole('button', { name: 'Stop all' })).toBeEnabled();
  await f.view.unmount();
});

test('actions-sheet Stop uses the same idle confirmation, and refusal shows the daemon error before a fresh confirmation', async () => {
  const f = await fixture({ delivery: 'refused' });
  await fireEvent.press(f.view.getByRole('button', { name: 'Conversation actions' })); await settle();
  await fireEvent.press(within(f.view.getByTestId('conversation-actions')).getByRole('button', { name: 'Stop' })); await settle();
  expect(f.view.getByText('Stop all work?')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop all' })); await settle(); await f.flush(); await settle();
  expect(f.view.getByText('Backend session')).toBeOnTheScreen();
  expect(f.view.getByText('Synthetic cancellation refused')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'OK' })); await settle();
  await ask(f);
  expect(f.cancels()).toHaveLength(1);
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop all' })); await settle(); await f.flush();
  expect(f.cancels()).toHaveLength(2);
  expect(f.cancels()[1][2]?.commandId).not.toBe(f.cancels()[0][2]?.commandId);
  await f.view.unmount();
});

test('kept-only OpenCode work explains the scope without a confirm action', async () => {
  const f = await fixture({ state: 'kept-opencode' });
  await ask(f);
  expect(f.view.getByText('Stop all work?')).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Stop all' })).toBeNull();
  expect(f.view.getByText(/OpenCode/)).toBeOnTheScreen();
  expect(f.cancels()).toHaveLength(0);
  await f.view.unmount();
});

test.each(['pending', 'uncertain'] as const)('%s idle cancellation stays serialized across leaving and reopening a side chat', async delivery => {
  const f = await fixture({ delivery, side: true });
  await ask(f);
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop all' })); await settle(); await f.flush();
  if (delivery === 'pending') { await fireEvent.press(f.view.getByRole('button', { name: 'Cancel' })); await settle(); }
  await fireEvent.press(f.view.getByRole('button', { name: 'Back to Mini' })); await act(async () => jest.advanceTimersByTime(1000));
  if (delivery === 'uncertain') expect(f.view.getByText(/Stop all work/)).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: /^Side chats,/ })); await settle(); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: /^Build side,/ })); await settle(); await f.flush(); await act(async () => jest.advanceTimersByTime(1000));
  expect(f.view.getByRole('button', { name: 'Stop' })).toBeDisabled();
  expect(f.cancels()).toHaveLength(1);
  if (delivery === 'uncertain') {
    await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' })); await f.flush();
    expect(f.cancels()).toHaveLength(2);
    expect(f.cancels()[1][2]?.commandId).toBe(f.cancels()[0][2]?.commandId);
  } else await f.release();
  await f.view.unmount();
});

test('foreground Stop retains its run ID and never asks to stop unrelated idle work', async () => {
  const f = await fixture({ state: 'foreground' });
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop' })); await f.flush();
  expect(f.cancels()[0][1]).toEqual({ sessionId: f.target.sessionId, runId: 'next' });
  expect(f.view.queryByText('Stop all work?')).toBeNull();
  await f.view.unmount();
});

test('an offline machine cannot cancel retained background work from either surface', async () => {
  const f = await fixture({ offline: true });
  expect(f.view.getByRole('button', { name: 'Send' })).toBeDisabled();
  expect(f.view.queryByRole('button', { name: 'Stop' })).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Conversation actions' })); await settle();
  const stop = within(f.view.getByTestId('conversation-actions')).getByRole('button', { name: 'Stop' });
  expect(stop).toBeDisabled();
  await fireEvent.press(stop);
  expect(f.cancels()).toHaveLength(0);
  await f.view.unmount();
});

test.each([
  ['loading', 'Loading recorded detail…'], ['missing', 'Recorded step is unavailable.'],
  ['empty', 'No recorded output.'], ['error', /This device can’t open it/],
] as const)('selected detail explicitly represents %s without claiming output', async (output, message) => {
  const f = await fixture({ output });
  await fireEvent.press(f.view.getByRole('button', { name: /^pnpm build, / })); await settle(); await f.flush();
  expect(f.view.getByText(message)).toBeOnTheScreen();
  expect(f.view.queryByText('  {"phase":"build"}\n')).toBeNull();
  await f.view.unmount();
  expect(f.feeds.find(feed => feed.full)?.closed).toHaveBeenCalledTimes(1);
});

test('duplicate marked rows stay distinct while native agent work is not repeated as commands', async () => {
  const f = await fixture({ state: 'equal-titles' });
  expect(f.view.getAllByRole('button', { name: /^pnpm build, / })).toHaveLength(2);
  expect(f.view.getByTestId('background:first')).toBeOnTheScreen();
  expect(f.view.getByTestId('background:second')).toBeOnTheScreen();
  await f.emit('mixed');
  expect(f.view.getAllByRole('button', { name: /^pnpm build, / })).toHaveLength(1);
  expect(f.view.queryByTestId('background:review')).toBeNull();
  expect(f.feeds.filter(feed => feed.full)).toHaveLength(0);
  await f.view.unmount();
});

test.each(['forbidden', 'resync', 'environment_offline'] as const)('%s during confirmation blocks new cancellation and preserves recorded history', async reason => {
  const f = await fixture();
  await ask(f);
  await f.end(reason);
  const confirm = f.view.queryByRole('button', { name: 'Stop all' });
  if (confirm) { expect(confirm).toBeDisabled(); await fireEvent.press(confirm); }
  expect(f.cancels()).toHaveLength(0);
  await f.view.unmount();
});

test('an asking dialog closes on scope change and unmount, never returning when the side chat reopens', async () => {
  const f = await fixture({ side: true });
  await ask(f);
  await f.emit('foreground'); await settle();
  expect(f.view.queryByText('Stop all work?')).toBeNull();
  await f.emit('command-only'); await ask(f);
  await fireEvent.press(f.view.getByRole('button', { name: 'Back to Mini' })); await act(async () => jest.advanceTimersByTime(1000)); await settle();
  expect(f.view.queryByText('Stop all work?')).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: /^Side chats,/ })); await settle(); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: /^Build side,/ })); await settle(); await f.flush();
  expect(f.view.queryByText('Stop all work?')).toBeNull();
  expect(f.cancels()).toHaveLength(0);
  await f.view.unmount();
});

test('stale full detail stays visibly recorded and releases independently on target unmount', async () => {
  const f = await fixture({ side: true });
  await fireEvent.press(f.view.getByRole('button', { name: /^pnpm build, / })); await settle(); await f.flush();
  const full = f.feeds.find(feed => feed.full)!;
  await act(async () => full.sink.end?.('environment_offline'));
  expect(f.view.getByText('Offline · Recorded detail')).toBeOnTheScreen();
  expect(f.view.getByText('  {"phase":"build"}\n')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Back to Mini' })); await act(async () => jest.advanceTimersByTime(1000)); await settle();
  expect(f.view.queryByText('Recorded detail')).toBeNull();
  expect(full.closed).toHaveBeenCalledTimes(1);
  await f.view.unmount();
});
