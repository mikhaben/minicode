import { act, fireEvent, render } from '@testing-library/react-native';
import { FlatList } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Block, HostSession, MinibotProfile, SessionSync } from '@minicode/protocol';
import { createLiveRuntime } from '../app/source';
import { memoryTranscripts } from '../testing/transcripts';
import { LiveApp } from './LiveApp';
import { liveNavigation } from './tapRouting';

const ref = { environmentId: 'a', sessionId: 'home' };
const machines = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: ref.sessionId, projectId: 'project', cwd: '/synthetic' } };
const settled = (run: string) => ({ runId: run, state: 'settled' as const });
const session = (revision: number, list: Block[]): HostSession => ({ app: 'minibot', projectId: 'project', createdAt: 1, updatedAt: revision, revision, status: 'running', runId: 'r2', session: {
  id: ref.sessionId, cwd: '/synthetic', title: 'Mini', harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised', busy: true, blocks: list,
} });

async function readHome(saved?: HostSession) {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const call = jest.spyOn(host, 'call').mockResolvedValue({ seenAt: 300 } as never);
  const scrollToIndex = jest.spyOn(FlatList.prototype, 'scrollToIndex').mockImplementation(() => {});
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host, preference: { read: async () => ref.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      if (topic === 'session') feed = handlers.snapshot as typeof feed;
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    ...saved ? { transcriptFiles: memoryTranscripts([{ ref, value: saved, savedAt: 1 }]).api } : { cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  await act(async () => {});
  const list = () => view.getAllByTestId('live-transcript').at(-1)!;
  return {
    view, call, runtime,
    marks: () => call.mock.calls.filter(([method]) => method === 'sessions.markSeen').length,
    deliver: async (value: HostSession) => { await act(async () => feed!({ kind: 'snapshot', value }, String(value.revision))); },
    async measure(height: number, offset: number) {
      await fireEvent(list(), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 800 } } });
      await fireEvent(list(), 'contentSizeChange', 400, height);
      for (const [at, cell] of view.getAllByTestId(/^turn-cell-/).entries()) await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y: 120 + at * 100, width: 400, height: 100 } } });
      await this.scroll(offset, height);
    },
    async scroll(offset: number, height: number) {
      await fireEvent.scroll(list(), { nativeEvent: { contentOffset: { x: 0, y: offset }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height } } });
      await act(async () => {});
    },
    async done() { await view.unmount(); scrollToIndex.mockRestore(); runtime.dispose(); },
  };
}
const readTurns = (later?: string): Block[] => [
  { id: 'u1', role: 'user', text: 'Earlier', startedAt: 100, durationMs: 10, turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'Read' },
  ...later === undefined ? [] : [{ id: 'u2', role: 'user', text: 'Later', startedAt: 500, durationMs: 10, turn: settled('r2') }, { id: 'a2', role: 'assistant', text: later }] as Block[],
];
const readCopy = (revision: number, list: Block[]): HostSession => { const value = session(revision, list); return { ...value, status: 'idle', seenAt: 200, session: { ...value.session, busy: false } }; };

test('a live copy that adds a long unread reply over a measured saved copy marks nothing until the list lays it out and the reader reaches its end, and a refused mark goes again at the next end (defects: the arrival marked with the saved copy’s geometry; a failed mark counted as done)', async () => {
  const f = await readHome(readCopy(1, readTurns()));
  try {
    expect(f.view.getByText('Read')).toBeOnTheScreen();
    await f.measure(700, 0);
    expect(f.marks()).toBe(0);
    await f.deliver(readCopy(2, readTurns('A long unread reply')));
    expect(f.view.getByText('A long unread reply')).toBeOnTheScreen();
    expect(f.marks()).toBe(0);
    for (const [at, cell] of f.view.getAllByTestId(/^turn-cell-/).entries()) await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y: 120 + at * 700, width: 400, height: 700 } } });
    expect(f.marks()).toBe(0);
    await fireEvent(f.view.getByTestId('live-transcript'), 'contentSizeChange', 400, 3000);
    await act(async () => {});
    expect(f.marks()).toBe(0);
    await f.scroll(1400, 3000);
    expect(f.marks()).toBe(0);
    f.call.mockRejectedValueOnce(new Error('Synthetic mark failure'));
    await f.scroll(2200, 3000);
    expect(f.marks()).toBe(1);
    await f.scroll(2199, 3000);
    expect(f.marks()).toBe(2);
    await f.scroll(2200, 3000);
    expect(f.marks()).toBe(2);
  } finally { await f.done(); }
});

test('a reply that arrives while Home is covered marks nothing on return, even with the covered copy’s mark refused, until the list lays out the newest copy and the reader reaches its end (defect: the return marked with the covered copy’s geometry, and the daemon’s time read the new reply too)', async () => {
  const f = await readHome();
  try {
    await f.deliver(readCopy(1, readTurns()));
    f.call.mockRejectedValue(new Error('Synthetic mark failure'));
    await f.measure(700, 0);
    expect(f.marks()).toBeGreaterThan(0);
    await fireEvent.press(f.view.getByRole('button', { name: 'Settings' }));
    await act(async () => {});
    f.call.mockResolvedValue({ seenAt: 300 } as never);
    await f.deliver(readCopy(2, readTurns('A long reply that came while Settings was open')));
    const covered = f.marks();
    await act(async () => { liveNavigation.goBack(); });
    await act(async () => {});
    expect(f.view.getByText('A long reply that came while Settings was open')).toBeOnTheScreen();
    expect(f.marks()).toBe(covered);
    await fireEvent(f.view.getByTestId('live-transcript'), 'contentSizeChange', 400, 3000);
    for (const [at, cell] of f.view.getAllByTestId(/^turn-cell-/).entries()) await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y: 120 + at * 700, width: 400, height: 700 } } });
    await act(async () => {});
    expect(f.marks()).toBe(covered);
    await f.scroll(2200, 3000);
    expect(f.marks()).toBe(covered + 1);
  } finally { await f.done(); }
});
