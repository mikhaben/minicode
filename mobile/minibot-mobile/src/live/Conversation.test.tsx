import { act, fireEvent, render, within } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import { FlatList, StyleSheet } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { HostError } from '@minicode/host';
import type { Attachment, Block, HostSession, HostSessionSummary, MinibotProfile, PermissionsReport, SessionSync } from '@minicode/protocol';
import { RECEIPT_WINDOW_MS, type QueuedSend, type QueuedSendStore } from '@minicode/client';
import { createLiveRuntime, refKey, type MachineList } from '../app/source';
import { frameNotify } from '../app/frameNotify';
import type { TranscriptFiles } from '../app/transcripts';
import { memoryTranscripts } from '../testing/transcripts';
import { LiveApp } from './LiveApp';
import { colors } from '../theme/tokens';
import { SUBSCRIPTION_ERROR, turnErrorSample } from '@minicode/minibot/demo';
import { formatClock } from '@minicode/core';
import { currentClock } from '@minicode/ui-native';

const mockRenders = new Map<string, number>();
jest.mock('./Markdown', () => {
  const actual = jest.requireActual<typeof import('./Markdown')>('./Markdown');
  return { ...actual, Markdown: (props: Parameters<typeof actual.Markdown>[0]) => {
    mockRenders.set(props.text, (mockRenders.get(props.text) ?? 0) + 1);
    return jest.requireActual<typeof import('react')>('react').createElement(actual.Markdown, props);
  } };
});

const ref = { environmentId: 'a', sessionId: 'home' };
const machines = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: ref.sessionId, projectId: 'project', cwd: '/synthetic' } };
const settled = (run: string) => ({ runId: run, state: 'settled' as const });
const blocks: Block[] = [
  { id: 'u1', role: 'user', text: 'First question', turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'The first answer.' },
  { id: 'u2', role: 'user', text: 'Second question', turn: { runId: 'r2', state: 'running' } }, { id: 'a2', role: 'assistant', text: 'Streaming', streaming: true },
];
const session = (revision: number, list: Block[]): HostSession => ({ app: 'minibot', projectId: 'project', createdAt: 1, updatedAt: revision, revision, status: 'running', runId: 'r2', session: {
  id: ref.sessionId, cwd: '/synthetic', title: 'Mini', harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised', busy: true, blocks: list,
} });

test.each([SUBSCRIPTION_ERROR, 'A different diagnostic detail'])('failed turns are labelled cards with distinct detail and Retry: %s', async detail => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const send = jest.spyOn(host, 'call').mockResolvedValue({ commandId: 'new-command', sessionId: 'home', revision: 2 } as never);
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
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
  try {
    await act(async () => {});
    const value = turnErrorSample(session(1, []), detail);
    const attachment: Attachment = { kind: 'file', name: 'original.txt', mimeType: 'text/plain', size: 4, path: '/synthetic/original.txt' };
    if (detail !== SUBSCRIPTION_ERROR) value.session.blocks = value.session.blocks!.flatMap(block => block.role === 'user' && block.id === 'error-user' ? [{ ...block, attachments: [attachment] },
      { id: 'earlier-error', role: 'system', notice: 'error', text: 'Earlier provider failure' }, { id: 'interrupt', role: 'system', notice: 'interrupt', text: 'The app restarted' }] : [block]);
    await act(async () => feed!({ kind: 'snapshot', value }, '1'));
    expect(view.getByText('Conversation compacted')).toBeOnTheScreen();
    expect(view.getAllByText(SUBSCRIPTION_ERROR)).toHaveLength(1);
    const card = view.getByLabelText('Turn failed');
    expect(card).toBeOnTheScreen();
    expect(view.getByRole('alert', { name: new RegExp("Claude Code couldn't finish") })).toBeOnTheScreen();
    expect(view.getByText("Claude Code couldn't finish")).toBeOnTheScreen();
    if (detail !== SUBSCRIPTION_ERROR) {
      expect(view.getByText(detail)).toBeOnTheScreen();
      expect(view.getByLabelText('Error')).toBeOnTheScreen();
      expect(view.getByRole('alert', { name: 'Earlier provider failure' })).toBeOnTheScreen();
      expect(view.getByText('Earlier provider failure')).toBeOnTheScreen();
      expect(view.getByText('The app restarted')).toBeOnTheScreen();
      await fireEvent.changeText(view.getByLabelText('Message Mini'), 'Keep my draft');
      send.mockRejectedValueOnce(new HostError('Receipt lost', { kind: 'disconnected', uncertain: true }));
    }
    await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
    expect(send).toHaveBeenCalledWith('sessions.send', expect.objectContaining({ text: 'ok im testing again can u call haiku subagent to say smt', ...(detail !== SUBSCRIPTION_ERROR ? { attachments: [attachment] } : {}) }), expect.objectContaining({ commandId: expect.any(String) }));
    const sent = send.mock.calls.find(([method]) => method === 'sessions.send')!;
    expect(sent[2]?.commandId).not.toBe('error-user');
    if (detail !== SUBSCRIPTION_ERROR) {
      expect(view.getByRole('button', { name: 'Retry' })).toBeDisabled();
      expect(view.getByRole('button', { name: 'Send' })).toBeDisabled();
      await fireEvent.press(view.getByRole('button', { name: 'Retry same command' }));
      const confirmed = send.mock.calls.filter(([method]) => method === 'sessions.send')[1];
      expect(confirmed[1]).toEqual(sent[1]);
      expect(confirmed[2]?.commandId).toBe(sent[2]?.commandId);
      expect(view.getByLabelText('Message Mini').props.value).toBe('Keep my draft');
    }
    await act(async () => feed!({ kind: 'snapshot', value: { ...value, revision: 2, status: 'running', session: { ...value.session, busy: true } } }, '2'));
    expect(view.queryByRole('button', { name: 'Retry' })).toBeNull();
  } finally { await view.unmount(); runtime.dispose(); send.mockRestore(); }
});

test('a startup timeout stays visible without reading Full Disk Access', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const permissions: string[] = [];
  const report: PermissionsReport = { platform: 'darwin', executable: '/Synthetic/minicode-host', fullDiskAccess: 'off' };
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  jest.spyOn(host, 'call').mockImplementation((async (method: string) => method === 'backend.describe' ? { platform: report.platform } : { seenAt: 1 }) as never);
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host, preference: { read: async () => ref.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers, env) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      if (topic === 'session') feed = handlers.snapshot as typeof feed;
      if (topic === 'backend.permissions') {
        permissions.push(env);
        queueMicrotask(() => (handlers.snapshot as (value: PermissionsReport, cursor: string) => void)(report, '1'));
      }
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => {});
    const value = turnErrorSample(session(1, []));
    value.session.blocks!.push({ id: 'start-timeout', role: 'system', notice: 'error', text: 'Claude Code did not answer while it started.', startTimedOut: true });
    await act(async () => feed!({ kind: 'snapshot', value }, '1'));
    await act(async () => {});
    expect(view.getByText('Claude Code did not answer while it started.')).toBeOnTheScreen();
    expect(view.queryByText(/Full Disk Access/)).toBeNull();
    expect(permissions).toEqual([]);
  } finally { await view.unmount(); runtime.dispose(); }
});

// Defect: every streamed update rebuilt every turn, so each finished reply above the streaming one rendered again.
// Defect (owner request 2026-10-31): the app opens at the end of a reply that came while it was shut, so the reader scrolls up
// to find where it starts; and with nothing marked seen, every later open lands there again.
test.each([[200, 3], [Number.MAX_SAFE_INTEGER, undefined]])('a feed last shown at %d opens on turn %s and tells the machine it was shown', async (seenAt, index) => {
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
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => {});
    const value = session(1, [
      { id: 'u1', role: 'user', text: 'Earlier', startedAt: 100, durationMs: 10, turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'Read' },
      { id: 'u2', role: 'user', text: 'Later', startedAt: 500, durationMs: 10, turn: settled('r2') }, { id: 'a2', role: 'assistant', text: 'Unread' },
    ]);
    await act(async () => feed!({ kind: 'snapshot', value: { ...value, status: 'idle', seenAt, session: { ...value.session, busy: false } } }, '1'));
    expect(view.getByText('Unread')).toBeOnTheScreen();
    if (index === undefined) expect(scrollToIndex).not.toHaveBeenCalled();
    else expect(scrollToIndex.mock.lastCall?.[0]).toMatchObject({ index, animated: false });
    // Defect: a reply below the fold counts as read just because the feed opened; the next open would skip it.
    const marks = () => call.mock.calls.filter(([method]) => method === 'sessions.markSeen').map(([, params]) => params);
    const list = view.getByTestId('live-transcript');
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 800 } } });
    await fireEvent(list, 'contentSizeChange', 400, index === undefined ? 700 : 3000);
    for (const [at, cell] of view.getAllByTestId(/^turn-cell-/).entries()) await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y: 120 + at * (index === undefined ? 100 : 700), width: 400, height: 100 } } });
    await act(async () => {});
    if (index === undefined) expect(marks()).toContainEqual({ projectId: 'project', sessionId: ref.sessionId });
    else expect(marks()).toEqual([]);
    await view.unmount();
  } finally {
    scrollToIndex.mockRestore();
    runtime.dispose();
  }
});

test('an unread reply the list lays out after its scroll request is placed again, and the feed shows once the list reaches it', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  jest.spyOn(host, 'call').mockResolvedValue({ seenAt: 300 } as never);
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
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => {});
    const value = session(1, [
      { id: 'u1', role: 'user', text: 'Earlier', startedAt: 100, durationMs: 10, turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'Read' },
      { id: 'u2', role: 'user', text: 'Later', startedAt: 500, durationMs: 10, turn: settled('r2') }, { id: 'a2', role: 'assistant', text: 'Unread' },
    ]);
    await act(async () => feed!({ kind: 'snapshot', value: { ...value, status: 'idle', seenAt: 200, session: { ...value.session, busy: false } } }, '1'));
    const list = view.getByTestId('live-transcript'), feedTop = StyleSheet.flatten(list.props.contentContainerStyle).paddingTop as number;
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 800 } } });
    await fireEvent(list, 'contentSizeChange', 400, 3000);
    const asked = scrollToIndex.mock.calls.length;
    expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 0 });
    const unreadCell = view.getAllByTestId(/^turn-cell-/)[3]!;
    await fireEvent(unreadCell, 'layout', { nativeEvent: { layout: { x: 0, y: 1400, width: 400, height: 300 } } });
    expect(scrollToIndex.mock.calls.length).toBe(asked + 1);
    expect(scrollToIndex.mock.lastCall?.[0]).toMatchObject({ index: 3, animated: false, viewOffset: feedTop });
    expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 0 });
    await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: 1400 - feedTop }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height: 3000 } } });
    expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 1 });
    await view.unmount();
  } finally {
    scrollToIndex.mockRestore();
    runtime.dispose();
  }
});

test.each([['a long unread reply scrolled to its end', 3000], ['a short unread reply that fits', 700]] as const)('%s marks the feed read once, while the conversation stays open', async (_name, height) => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const call = jest.spyOn(host, 'call').mockResolvedValue({ seenAt: 600 } as never);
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
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  const marks = () => call.mock.calls.filter(([method]) => method === 'sessions.markSeen');
  try {
    await act(async () => {});
    const value = session(1, [
      { id: 'u1', role: 'user', text: 'Earlier', startedAt: 100, durationMs: 10, turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'Read' },
      { id: 'u2', role: 'user', text: 'Later', startedAt: 500, durationMs: 10, turn: settled('r2') }, { id: 'a2', role: 'assistant', text: 'Unread' },
    ]);
    await act(async () => feed!({ kind: 'snapshot', value: { ...value, status: 'idle', seenAt: 200, session: { ...value.session, busy: false } } }, '1'));
    const list = view.getByTestId('live-transcript'), feedTop = StyleSheet.flatten(list.props.contentContainerStyle).paddingTop as number;
    const unreadTop = height > 800 ? 1400 : feedTop;
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 800 } } });
    await fireEvent(list, 'contentSizeChange', 400, height);
    const cells = view.getAllByTestId(/^turn-cell-/);
    for (const [index, cell] of cells.entries()) await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y: index < 3 ? feedTop + index * 50 : unreadTop, width: 400, height: 50 } } });
    const placed = Math.max(0, Math.min(unreadTop - feedTop, height - 800));
    await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: placed }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height } } });
    expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 1 });
    if (height > 800) {
      expect(marks()).toEqual([]);
      for (const y of [1600, 2000, height - 800]) await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height } } });
    }
    await act(async () => {});
    expect(marks()).toEqual([['sessions.markSeen', { projectId: 'project', sessionId: ref.sessionId }, expect.anything()]]);
    await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: Math.max(0, height - 801) }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height } } });
    expect(marks()).toHaveLength(1);
    await view.unmount();
  } finally {
    scrollToIndex.mockRestore();
    runtime.dispose();
  }
});

test('a streamed update renders only the turn it changes', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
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
  await act(async () => feed!({ kind: 'snapshot', value: session(1, blocks) }, '1'));
  expect(view.getByText('The first answer.')).toBeOnTheScreen();
  const before = mockRenders.get('The first answer.');
  let text = 'Streaming';
  for (let revision = 2; revision <= 6; revision++) {
    await act(async () => feed!({ kind: 'delta', base: revision - 1, value: session(revision, []), blocks: [], appends: [{ blockId: 'a2', from: text.length, append: ` ${revision}` }] }, String(revision)));
    text += ` ${revision}`;
  }
  expect(view.getByText(text)).toBeOnTheScreen();
  expect(mockRenders.get('The first answer.')).toBe(before);
  await view.unmount();
});

test('a burst of streamed updates within one frame applies every update in order and renders the reply once', async () => {
  const frames: (() => void)[] = [];
  const actual = jest.requireActual<typeof import('../app/frameNotify')>('../app/frameNotify');
  jest.mocked(frameNotify).mockImplementationOnce(() => actual.frameNotify(run => frames.push(run), () => {}));
  const runFrames = () => { for (const run of frames.splice(0)) run(); };
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined, restarts = 0;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      if (topic === 'session') feed = handlers.snapshot as typeof feed;
      return { close() {}, restart() { restarts++; }, input() {} };
    } },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => { runFrames(); });
    await act(async () => { feed!({ kind: 'snapshot', value: session(1, blocks) }, '1'); runFrames(); });
    expect(view.getByText('The first answer.')).toBeOnTheScreen();
    const streamed = () => [...mockRenders].filter(([text]) => text.startsWith('Streaming')).reduce((sum, [, count]) => sum + count, 0);
    const before = { streamed: streamed(), finished: mockRenders.get('The first answer.') };
    let text = 'Streaming';
    for (let revision = 2; revision <= 21; revision++) {
      await act(async () => feed!({ kind: 'delta', base: revision - 1, value: session(revision, []), blocks: [], appends: [{ blockId: 'a2', from: text.length, append: ` ${revision}` }] }, String(revision)));
      text += ` ${revision}`;
    }
    expect(streamed()).toBe(before.streamed);
    await act(async () => { runFrames(); });
    expect(view.getByText(text)).toBeOnTheScreen();
    expect(restarts).toBe(0);
    expect(streamed() - before.streamed).toBe(1);
    expect(mockRenders.get('The first answer.')).toBe(before.finished);
    await view.unmount();
  } finally {
    runtime.dispose();
  }
});

test.each([false, true])('a settled reply has one clock and whole-reply Copy, including when steered (%s)', async steered => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      if (topic === 'session') feed = handlers.snapshot as typeof feed;
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const reply = 'The first answer.\n\nRun `git status` and:\n\n- **check** the diff';
  const commentary = 'I checked the theme.';
  const outcome = (id: string): Block => ({
    id, role: 'user', text: 'Child finished',
    agentMessages: [{ version: 1, kind: 'outcome', status: 'settled', from: 'worker', to: ref.sessionId, body: 'Child finished' }],
  });
  const segments: Block[] = steered ? [
    { id: 'progress', role: 'assistant', text: commentary },
    outcome('outcome-1'),
    { id: 'call', role: 'tool', title: 'Bash', kind: 'execute', status: 'completed', preview: { kind: 'shell', command: 'pnpm test', output: 'The tests passed.' } },
    outcome('outcome-2'),
    outcome('outcome-3'),
  ] : [];
  const finished = formatClock(1_000 + 42_000, currentClock());
  const undated: Block[] = [{ id: 'u0', role: 'user', text: 'Earlier question', turn: settled('r0') }, { id: 'a0', role: 'assistant', text: 'Undated answer.' }];
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => {});
    await act(async () => feed!({ kind: 'snapshot', value: session(1, [...undated, ...blocks.flatMap(block => block.id === 'a1' ? [...segments, { ...block, text: reply }] : [block.id === 'u1' ? { ...block, startedAt: 1_000, durationMs: 42_000 } : block])]) }, '1'));
    expect(view.getByText('Streaming')).toBeOnTheScreen();
    expect(view.getByText('Undated answer.')).toBeOnTheScreen();
    const footers = view.getAllByTestId('reply-footer');
    expect(footers).toHaveLength(1);
    expect(within(footers[0]!).getByText(finished)).toBeOnTheScreen();
    expect(view.getAllByText(finished)).toHaveLength(1);
    const copy = view.getAllByRole('button', { name: 'Copy' });
    expect(copy).toHaveLength(1);
    expect(within(footers[0]!).getByRole('button', { name: 'Copy' })).toBe(copy[0]);
    if (steered) {
      expect(view.getByText(commentary)).toBeOnTheScreen();
      expect(view.getByTestId('enter:agent:outcome-1')).toBeOnTheScreen();
      const work = within(view.getByTestId('enter:agent:outcome-1')).getByRole('button');
      await fireEvent.press(work);
      await fireEvent.press(view.getByRole('button', { name: 'Run a command' }));
      expect(view.getByText('The tests passed.')).toBeOnTheScreen();
      expect(view.queryByTestId('enter:agent:outcome-2')).toBeNull();
    }
    await fireEvent.press(copy[0]!);
    expect(Clipboard.setStringAsync).toHaveBeenCalledWith(steered ? `${commentary}\n\n${reply}` : reply);
    expect(await view.findByText('Copied')).toBeOnTheScreen();
  } finally { await view.unmount(); runtime.dispose(); }
});

// Defect: the queued row draws only its text, so files queued on another device (a phone's upload,
// a desktop's path) are invisible here.
test("a queued message shows its files by name, whichever device queued them", async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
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
  try {
    await act(async () => {});
    const value = session(1, blocks);
    const files: Attachment[] = [
      { kind: 'file', name: 'receipt.pdf', mimeType: 'application/pdf', size: 4, blobId: 'b-receipt' },
      { kind: 'file', name: 'plan.md', mimeType: 'text/markdown', size: 4, path: '/synthetic/plan.md' },
    ];
    value.session.queuedMessages = [{ id: 'q1', text: 'Use these', attachments: files }];
    await act(async () => feed!({ kind: 'snapshot', value }, '1'));
    expect(view.getByText('Use these')).toBeOnTheScreen();
    expect(view.getByText(/^Queued/)).toBeOnTheScreen();
    expect(view.getByText('receipt.pdf')).toBeOnTheScreen();
    value.session.queueStatus = 'paused'; value.session.queuePause = 'edit';
    await act(async () => feed!({ kind: 'snapshot', value: { ...value, revision: 2 } }, '2'));
    expect(view.getByRole('button', { name: 'Resume' })).toBeOnTheScreen();
    expect(view.getByRole('button', { name: 'Discard' })).toBeOnTheScreen();
    expect(view.getByText('plan.md')).toBeOnTheScreen();
    // Defect: an empty home's greeting stays above the first message the user queued, and the bubble runs into its title.
    const first = session(2, []);
    first.session.queuedMessages = [{ id: 'q2', text: 'First thing' }];
    await act(async () => feed!({ kind: 'snapshot', value: first }, '2'));
    expect(view.getByText('First thing')).toBeOnTheScreen();
    expect(view.queryByText(/^Say hi to/)).toBeNull();
  } finally { await view.unmount(); runtime.dispose(); }
});

test('a user message is a native text view whose long press selects text and opens no menu; VoiceOver keeps Message actions', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', scheduler, app: 'minibot', environmentId: 'a' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  await host.call('sessions.send', { sessionId: home.sessionId, text: 'Bubble edge' });
  const runtime = createLiveRuntime({ host, preference: { read: async () => 'a', write: async () => {} },
    machines: { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, _env, options) => host.subscribe(topic, params, handlers, options) },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); });
    await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); });
    let target = view.getByText('Bubble edge').parent;
    while (target && StyleSheet.flatten(target.props.style)?.backgroundColor !== colors.user) target = target.parent;
    expect(target).not.toBeNull();
    expect(StyleSheet.flatten(target!.props.style)).toMatchObject({ backgroundColor: colors.user, paddingVertical: 12, paddingHorizontal: 16 });
    const text = view.getByText('Bubble edge');
    expect(text.props).toMatchObject({ selectable: true, uiTextView: true, accessibilityRole: 'text', accessibilityLabel: 'Bubble edge' });
    await fireEvent(target!, 'longPress');
    await fireEvent(text, 'longPress');
    await act(async () => { scheduler.advance(0); await Promise.resolve(); });
    expect(view.queryByText('Message actions')).toBeNull();
    await fireEvent(text, 'accessibilityAction', { nativeEvent: { actionName: 'menu' } });
    expect(await view.findByText('Message actions')).toBeOnTheScreen();
  } finally { await view.unmount(); runtime.dispose(); }
});

// Defect: a tasks part shows the wire's raw status ("in_progress") instead of the desktop's words.
test("a tasks part names each task's status as the desktop does", async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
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
  try {
    await act(async () => {});
    await act(async () => feed!({ kind: 'snapshot', value: session(1, [blocks[0]!, { id: 't1', role: 'tasks', text: 'Plan', items: [
      { id: 'i1', text: 'Write the test', status: 'completed' }, { id: 'i2', text: 'Fix the row', status: 'in_progress' }, { id: 'i3', text: 'Ship it', status: 'pending' },
    ] }]) }, '1'));
    expect(view.getByText('Write the test · Done')).toBeOnTheScreen();
    expect(view.getByText('Fix the row · In progress')).toBeOnTheScreen();
    expect(view.getByText('Ship it · Pending')).toBeOnTheScreen();
  } finally { await view.unmount(); runtime.dispose(); }
});

test('a visual draws in the reply where its turn put it, in the palette on screen', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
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
  try {
    await act(async () => {});
    await act(async () => feed!({ kind: 'snapshot', value: session(1, [blocks[0]!, { id: 'a0', role: 'assistant', text: 'Here is the week.' },
      { id: 'week', role: 'visual', title: 'Budgets', revision: 1, blocks: [{ kind: 'meters', meters: [{ label: 'Travel', value: 230, max: 200 }, { label: 'Groceries', value: 182, max: 250, color: 'blue' }] }] },
      { id: 'a3', role: 'assistant', text: 'Travel went over.' }]) }, '1'));
    const shown = view.getByTestId('visual-week');
    await fireEvent(shown, 'layout', { nativeEvent: { layout: { width: 361, height: 0, x: 0, y: 0 } } });
    expect(shown.props.accessibilityLabel).toBe('Budgets. Travel 115%; Groceries 73%.');
    const fills = view.getAllByTestId('visual-meter-fill').map(fill => StyleSheet.flatten(fill.props.style).backgroundColor);
    expect(fills).toEqual([colors.attn, colors.bg === '#F5F5F2' ? '#2563eb' : '#60a5fa']);
    const texts = view.getAllByText(/Here is the week|Travel went over/).map(node => node.props.children);
    expect(texts).toEqual(['Here is the week.', 'Travel went over.']);
  } finally { await view.unmount(); runtime.dispose(); }
});

// Backend fix/codex-rotation: a usage-limited turn settles paused, without a turn error. Defects: the
// pause shows nothing, the daemon's account-switch reason is dropped or shown when absent, the switch
// is offered after the reset, or Resume at reset and Dismiss send other updates than Minicode's.
test('a paused turn shows its usage limit with the reset, the switch reason, Resume at reset and Dismiss, and a blocked account its action instead', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const call = jest.spyOn(host, 'call').mockResolvedValue({ sessionId: 'home', revision: 2 } as never);
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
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
  const paused = (revision: number, usageLimit: NonNullable<HostSession['session']['usageLimit']>): HostSession => {
    const value = session(revision, [{ id: 'u1', role: 'user', text: 'Tidy the notes', turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'Started on it.' }]);
    return { ...value, status: 'idle', runId: undefined, session: { ...value.session, busy: false, usageLimit } };
  };
  const reason = "Couldn't switch account: Developer is in use by Pi";
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => {});
    await act(async () => feed!({ kind: 'snapshot', value: paused(1, { resetsAt: Date.now() + 3_600_000, resumeAtReset: false, rotationError: reason }) }, '1'));
    const card = view.getByLabelText('Usage limit');
    expect(view.getByText('Claude Code usage limit')).toBeOnTheScreen();
    expect(view.getByText(/^The turn stopped here\. The window resets at /)).toBeOnTheScreen();
    expect(view.getByText(reason)).toBeOnTheScreen();
    expect(view.queryByLabelText('Turn failed')).toBeNull();
    await fireEvent.press(view.getByRole('switch', { name: 'Resume at reset' }));
    await fireEvent.press(view.getByRole('button', { name: 'Dismiss' }));
    expect(call.mock.calls.filter(([method]) => method === 'sessions.usageLimit.update').map(([, params]) => params))
      .toEqual([{ sessionId: 'home', resumeAtReset: true }, { sessionId: 'home', dismiss: true }]);
    expect(card).toBeOnTheScreen();
    await act(async () => feed!({ kind: 'snapshot', value: paused(2, { resetsAt: Date.now() - 60_000, resumeAtReset: false }) }, '2'));
    expect(view.getByText('The turn stopped here. The window has reset.')).toBeOnTheScreen();
    expect(view.queryByText(reason)).toBeNull();
    expect(view.queryByRole('switch', { name: /Resum/ })).toBeNull();
    expect(view.getByRole('button', { name: 'Dismiss' })).toBeOnTheScreen();
    await act(async () => feed!({ kind: 'snapshot', value: paused(3, { resetsAt: Date.now() + 3_600_000, resumeAtReset: false, accountBlock: 'creditsExhausted' }) }, '3'));
    expect(view.getByText('Account blocked')).toBeOnTheScreen();
    expect(view.queryByText('Claude Code usage limit')).toBeNull();
    expect(view.getByText("The account refused this turn. It won't continue by itself.")).toBeOnTheScreen();
    expect(view.queryByRole('switch', { name: /Resum/ })).toBeNull();
    expect(view.getByRole('button', { name: 'Open billing' })).toBeOnTheScreen();
  } finally { await view.unmount(); runtime.dispose(); }
});

function troubled(status: import('@minicode/host').HostStatus) {
  const reconnect = jest.fn(), connection = { status, grace: false, slow: false, network: true };
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      return { close() {}, restart() {}, input() {} };
    } },
    connection: () => connection,
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect, disconnect: async () => {}, dispose() {},
    cache: { read: target => target.sessionId === ref.sessionId ? { value: session(1, blocks), cursor: '1' } : undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  return { runtime, reconnect };
}

// Defects: an app that must update offering a Retry that can never work, or losing which side must update.
test('a machine that refuses this app names the update, without a futile Retry', async () => {
  const message = "This app is older than this machine's backend. Install the latest app.";
  const { runtime } = troubled({ kind: 'failed', reason: 'protocol_mismatch', message });
  const view = await render(<LiveApp runtime={runtime} />);
  await act(async () => {});
  expect(view.getByText('The first answer.')).toBeOnTheScreen();
  expect(view.getByText('Can’t connect to Synthetic')).toBeOnTheScreen();
  expect(view.getByText(message)).toBeOnTheScreen();
  expect(view.queryByRole('button', { name: 'Retry' })).toBeNull();
  await view.unmount();
});

// Defect: Retry that redials another machine, or none, while this conversation's machine is down.
test('Retry on an offline conversation redials that conversation’s machine', async () => {
  const { runtime, reconnect } = troubled({ kind: 'failed', reason: 'protocol_mismatch', message: "This machine's backend is older than this app. Update the backend on that machine." });
  const view = await render(<LiveApp runtime={runtime} />);
  await act(async () => {});
  expect(view.getByText('Can’t connect to Synthetic')).toBeOnTheScreen();
  await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
  expect(reconnect).toHaveBeenCalledWith('a');
  await view.unmount();
});

// Defect: an unpaired machine offering Retry, or a Pair again that goes nowhere.
test('an unpaired machine offers Pair again, which opens that machine', async () => {
  const { runtime, reconnect } = troubled({ kind: 'failed', reason: 'unpaired', message: 'Unpaired' });
  const view = await render(<LiveApp runtime={runtime} />);
  await act(async () => {});
  expect(view.getByText('Synthetic needs pairing')).toBeOnTheScreen();
  expect(view.getByText('Synthetic unpaired this iPhone.')).toBeOnTheScreen();
  expect(view.queryByRole('button', { name: 'Retry' })).toBeNull();
  await fireEvent.press(view.getByRole('button', { name: 'Pair again' }));
  await act(async () => {});
  expect(view.getByRole('button', { name: 'Connect again' })).toBeOnTheScreen();
  expect(reconnect).not.toHaveBeenCalled();
  await view.unmount();
});

test('a standard user bubble, sent or queued, is at most 85% of the feed and a long one 97%', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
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
  try {
    await act(async () => {});
    const long = 'word '.repeat(80).trim(), queuedLong = Array(8).fill('queued line').join('\n');
    const value = session(1, [{ id: 'u1', role: 'user', text: 'Short question', turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'Answer.' },
      { id: 'u2', role: 'user', text: long, turn: settled('r2') }, { id: 'a2', role: 'assistant', text: 'Another answer.' }]);
    value.session.queuedMessages = [{ id: 'q1', text: 'Queued short' }, { id: 'q2', text: queuedLong }];
    await act(async () => feed!({ kind: 'snapshot', value }, '1'));
    const width = (text: string) => {
      let bubble = view.getByText(text).parent;
      while (bubble && StyleSheet.flatten(bubble.props.style)?.borderBottomRightRadius !== 8) bubble = bubble.parent;
      return StyleSheet.flatten(bubble!.props.style).maxWidth;
    };
    expect([width('Short question'), width(long), width('Queued short'), width(queuedLong)]).toEqual(['85%', '97%', '85%', '97%']);
  } finally { await view.unmount(); runtime.dispose(); }
});

test('a mention reads as the routine name in a sent and a queued message, never its brackets or id', async () => {
  let feed: ((sync: SessionSync, cursor: string) => void) | undefined;
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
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
  try {
    await act(async () => {});
    const value = session(1, [{ id: 'u1', role: 'user', text: 'Why did [@@Morning brief](automation:brief-7) skip today?', turn: settled('r1') }, { id: 'a1', role: 'assistant', text: 'It found nothing new.' }]);
    value.session.queuedMessages = [{ id: 'q1', text: 'Then run [@@Evening wrap](automation:wrap-2) early' }];
    await act(async () => feed!({ kind: 'snapshot', value }, '1'));
    expect(view.getByText('Why did Morning brief skip today?')).toBeOnTheScreen();
    expect(view.getByText('Then run Evening wrap early')).toBeOnTheScreen();
    expect(view.queryByText(/\[@@|automation:|brief-7|wrap-2/)).toBeNull();
  } finally { await view.unmount(); runtime.dispose(); }
});

test('a sent mention selects, reads to VoiceOver and copies as the routine name, never the wire form', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', scheduler, app: 'minibot', environmentId: 'a' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  await host.call('sessions.send', { sessionId: home.sessionId, text: 'Why did [@@Morning brief](automation:brief-7) skip?' });
  const runtime = createLiveRuntime({ host, preference: { read: async () => 'a', write: async () => {} },
    machines: { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, _env, options) => host.subscribe(topic, params, handlers, options) },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); });
    await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); });
    const text = view.getByText('Why did Morning brief skip?');
    expect(text.props).toMatchObject({ selectable: true, uiTextView: true, accessibilityLabel: 'Why did Morning brief skip?' });
    await fireEvent(text, 'accessibilityAction', { nativeEvent: { actionName: 'menu' } });
    await fireEvent.press(await view.findByRole('button', { name: 'Copy' }));
    await act(async () => { scheduler.advance(0); await Promise.resolve(); });
    expect(Clipboard.setStringAsync).toHaveBeenLastCalledWith('Why did Morning brief skip?');
    expect(view.queryByText(/\[@@|automation:|brief-7/)).toBeNull();
  } finally { await view.unmount(); runtime.dispose(); }
});

test('a pasted draft that wraps to several lines takes its height at once, and a shorter draft still eases down', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', scheduler, app: 'minibot', environmentId: 'a' });
  scheduler.advance(0);
  await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const runtime = createLiveRuntime({ host, preference: { read: async () => 'a', write: async () => {} },
    machines: { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, _env, options) => host.subscribe(topic, params, handlers, options) },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const flights = jest.spyOn(jest.requireMock<typeof import('react-native-reanimated')>('react-native-reanimated'), 'withTiming').mockImplementation(target => target);
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); });
    await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); });
    const layout = async (draft: string, lines: number) => {
      await fireEvent.changeText(view.getByLabelText('Message Mini'), draft);
      await act(async () => { fireEvent(view.getByTestId('composer-measure', { includeHiddenElements: true }), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 341, height: 14 + 22 * lines } } }); });
    };
    const height = () => StyleSheet.flatten(view.getByTestId('composer-input').props.style).height;
    await layout('', 1);
    await layout(`https://example.test/${'segment/'.repeat(30)}`, 5);
    expect(height()).toBe(124);
    expect(flights).not.toHaveBeenCalledWith(124, expect.anything(), expect.any(Function));
    await layout('Short', 1);
    expect(flights).toHaveBeenCalledWith(36, expect.anything(), expect.any(Function));
    expect(height()).toBe(124);
  } finally { flights.mockRestore(); await view.unmount(); runtime.dispose(); }
});

const OPEN = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
const AWAY: import('@minicode/host').HostStatus = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'unavailable', message: 'Could not reach the host' }, nextRetryAt: null };
const idleHome = (runId = 'r1', revision = 1): HostSession => ({ ...session(revision, [{ id: 'u1', role: 'user', text: 'First question', turn: settled(runId) }, { id: 'a1', role: 'assistant', text: 'The first answer.' }]), status: 'idle', runId: undefined, session: { ...session(revision, []).session, busy: false, blocks: [{ id: 'u1', role: 'user', text: 'First question', turn: settled(runId) }, { id: 'a1', role: 'assistant', text: 'The first answer.' }] } });
const homeRow = (runId = 'r1', change: Partial<HostSessionSummary> = {}): HostSessionSummary => ({ id: 'home', projectId: 'project', title: 'Mini', cwd: '/synthetic', harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1, latestTurn: { runId, state: 'settled' }, ...change });
function queuedFiles(saved: QueuedSend[] = []) {
  const files = new Map(saved.map(send => [send.commandId, send]));
  const store: QueuedSendStore = { read: () => [...files.values()], put(send) { files.set(send.commandId, structuredClone(send)); }, remove(id) { files.delete(id); }, forget(env) { for (const send of [...files.values()]) if (send.environmentId === env) files.delete(send.commandId); } };
  return { files, store };
}
async function queuedApp(store: QueuedSendStore, options: { away?: boolean; delayTranscript?: boolean; row?: HostSessionSummary; saved?: HostSession; transcripts?: TranscriptFiles; unreachable?: true; status?: import('@minicode/host').HostStatus } = {}) {
  let status = options.status ?? (options.away ? AWAY : OPEN), row = options.row ?? homeRow(), list: MachineList = machines;
  const statusListeners = new Set<(next: import('@minicode/host').HostStatus) => void>(), listListeners = new Set<() => void>();
  const handlers = new Map<string, ((value: unknown, cursor: string) => void)[]>();
  const answer = (topic: string, value: unknown) => { for (const snapshot of handlers.get(topic) ?? []) snapshot(value, String(Date.now())); };
  const host = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const call = jest.spyOn(host, 'call').mockImplementation((async (method: string, params: { text?: string }) => {
    if (method === 'sessions.send' && params.text === 'refuse me') throw new HostError('prompt_chars=10, asked for 11', { wire: { code: 'limit_exceeded', message: 'prompt_chars=10, asked for 11', retryable: false, uncertain: false } });
    return { commandId: 'receipt', sessionId: 'home', revision: 2 };
  }) as never);
  let withholdSnapshots = false;
  const live = () => {
    if (withholdSnapshots) return;
    answer('minibot.profile', profile); answer('projects', [{ id: 'project', name: 'Mini', cwd: '/synthetic' }]); answer('pins', { sessionIds: [] });
    answer('sessions.list', [row]);
    if (!options.delayTranscript) answer('session', { kind: 'snapshot', value: idleHome(row.latestTurn?.runId ?? 'r1') });
  };
  let shown: { status: import('@minicode/host').HostStatus; grace: boolean; slow: boolean; network: boolean; lastSeen: number } | undefined;
  const cache = options.transcripts ? undefined : { read: () => options.saved && { value: options.saved, cursor: '1', savedAt: 1 }, keep() {}, forget() {}, forgetMachine() {} };
  const caches = { lists: { read: () => undefined, write() {}, forget() {} }, values: { read: () => undefined, write() {}, forget() {}, retainProjects() {} }, drafts: { read: () => ({}), write() {}, forget() {} },
    queuedSends: store, flush() {}, forget() {}, sweepMachineData() {}, dropMemory() {}, dispose() {} };
  const runtime = createLiveRuntime({ host, preference: { read: async () => ref.environmentId, write: async () => {} }, caches, cache, transcriptFiles: options.transcripts,
    ...options.unreachable ? { connection: () => shown?.status === status ? shown : shown = { status, grace: false, slow: false, network: true, lastSeen: 1 } } : {},
    machines: { status: () => status, subscribeStatus: (_env, fn) => { statusListeners.add(fn); return () => { statusListeners.delete(fn); }; }, subscribe: (topic, params, topicHandlers) => {
      const snapshot = topicHandlers.snapshot as (value: unknown, cursor: string) => void;
      const other = topic === 'session' ? (params as { sessionId: string }).sessionId : 'home';
      if (other !== 'home') { queueMicrotask(() => snapshot({ kind: 'snapshot', value: sideCopy(other) }, '1')); return { close() {}, restart() {}, input() {} }; }
      handlers.set(topic, [...handlers.get(topic) ?? [], snapshot]);
      if (status.kind === 'open' || topic === 'minibot.profile') queueMicrotask(() => { if (topic === 'minibot.profile') snapshot(profile, '1'); else live(); });
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => list, subscribe: fn => { listListeners.add(fn); return () => { listListeners.delete(fn); }; } },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  const view = await render(<LiveApp runtime={runtime} />);
  await act(async () => {});
  return {
    view, runtime, call, sends: () => call.mock.calls.filter(([method]) => method === 'sessions.send' || method === 'sessions.queue'),
    drop: async () => { status = AWAY; await act(async () => { for (const fn of [...statusListeners]) fn(status); }); },
    openSocket: async () => { withholdSnapshots = true; status = OPEN; await act(async () => { for (const fn of [...statusListeners]) fn(status); }); },
    answerTranscript: async () => { await act(async () => { answer('session', { kind: 'snapshot', value: idleHome(row.latestTurn?.runId ?? 'r1') }); }); },
    reopen: async (next?: HostSessionSummary) => { withholdSnapshots = false; if (next) row = next; status = OPEN; await act(async () => { for (const fn of [...statusListeners]) fn(status); live(); }); await act(async () => {}); },
    disconnect: async () => { list = { ...machines, machines: machines.machines.map(machine => ({ ...machine, state: 'disconnected' as const })) }; await act(async () => { for (const fn of [...listListeners]) fn(); }); },
    close: async () => { await view.unmount(); runtime.dispose(); },
  };
}
async function queue(app: Awaited<ReturnType<typeof queuedApp>>, text: string) {
  await fireEvent.changeText(app.view.getByLabelText('Message Mini'), text);
  await fireEvent.press(app.view.getByRole('button', { name: 'Send' }));
  await act(async () => {});
}
const sideCopy = (id: string): HostSession => { const value = idleHome(); return { ...value, session: { ...value.session, id, title: `Side ${id}` } }; };
const sentEntry = (sentAt: number): QueuedSend => ({ commandId: 'on-wire', environmentId: 'a', sessionId: 'home', method: 'sessions.send', params: { sessionId: 'home', text: 'Maybe delivered' }, queuedAt: sentAt, seen: { runId: 'r1', status: 'idle' }, state: 'sent', sentAt });

describe('queued sends in the conversation', () => {
  test('a listed chat accepts text before its first transcript and shows the message until it arrives', async () => {
    const app = await queuedApp(queuedFiles().store, { delayTranscript: true });
    try {
      await queue(app, 'Before the transcript');
      expect(app.view.getByText('Before the transcript')).toBeOnTheScreen();
      expect(app.sends()).toHaveLength(1);
    } finally { await app.close(); }
  });
  test('Send while the socket is back but the feed is stale shows the message and delivers it after catch-up', async () => {
    const { store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await app.openSocket();
      await queue(app, 'During catch-up');
      expect(app.view.getByText('Waiting for the machine')).toBeOnTheScreen();
      expect(app.sends()).toEqual([]);
      await app.reopen();
      expect(app.sends()).toHaveLength(1);
    } finally { await app.close(); }
  });
  test('a message sent after the feed answers but before the list is fresh waits behind the earlier one, then each goes once in order', async () => {
    const app = await queuedApp(queuedFiles().store);
    try {
      await app.drop();
      await queue(app, 'First while away');
      await app.openSocket();
      await app.answerTranscript();
      expect(app.view.getByRole('button', { name: 'Attach' })).toBeEnabled();
      await queue(app, 'Second after the feed');
      expect(app.sends()).toEqual([]);
      expect(app.view.getByText('First while away')).toBeOnTheScreen();
      expect(app.view.getByText('Second after the feed')).toBeOnTheScreen();
      await app.reopen();
      await act(async () => {});
      expect(app.sends().map(([method, params]) => [method, (params as { text: string }).text])).toEqual([['sessions.send', 'First while away'], ['sessions.queue', 'Second after the feed']]);
    } finally { await app.close(); }
  });
  test('row: send while the machine is not open shows the message with the queued note and Cancel, and sends nothing', async () => {
    const { files, store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await queue(app, 'When you are back');
      expect([...files.values()]).toMatchObject([{ state: 'queued', params: { text: 'When you are back' } }]);
      expect(app.view.getByText('When you are back')).toBeOnTheScreen();
      expect(app.view.getByText('Waiting for the machine')).toBeOnTheScreen();
      expect(app.view.getByRole('button', { name: 'Cancel' })).toBeOnTheScreen();
      expect(app.sends()).toEqual([]);
    } finally { await app.close(); }
  });

  test('row: app killed and relaunched while queued still shows it queued', async () => {
    const { files, store } = queuedFiles();
    const first = await queuedApp(store);
    await first.drop();
    await queue(first, 'Across a relaunch');
    await first.close();
    const second = await queuedApp(store, { away: true, saved: idleHome() });
    try {
      expect(second.view.getByText('Across a relaunch')).toBeOnTheScreen();
      expect(second.view.getByText('Waiting for the machine')).toBeOnTheScreen();
      expect(files.size).toBe(1);
    } finally { await second.close(); }
  });

  test('row: machine opens with the same run id and status, so it is sent once with the saved command id and its file goes', async () => {
    const { files, store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await queue(app, 'Send it now');
      const [saved] = [...files.values()];
      await app.reopen();
      expect(app.sends()).toEqual([['sessions.send', { sessionId: 'home', text: 'Send it now', attachments: [] }, expect.objectContaining({ commandId: saved!.commandId, env: 'a' })]]);
      expect(files.size).toBe(0);
    } finally { await app.close(); }
  });

  test('row: machine opens and the row differs, so it is held with Send and Discard, and nothing is sent', async () => {
    const { files, store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await queue(app, 'Too late');
      await app.reopen(homeRow('r9', { revision: 2 }));
      expect(app.sends()).toEqual([]);
      expect([...files.values()]).toMatchObject([{ state: 'held' }]);
      expect(app.view.getByText('Not sent · The conversation changed')).toBeOnTheScreen();
      expect(app.view.getByRole('button', { name: 'Discard' })).toBeOnTheScreen();
      const [heldSend, composerSend] = app.view.getAllByRole('button', { name: 'Send' });
      expect(composerSend).toBeDisabled();
      await fireEvent.press(heldSend!);
      await act(async () => {});
      expect(app.sends().map(([, params]) => (params as { text: string }).text)).toEqual(['Too late']);
    } finally { await app.close(); }
  });

  test('row: written to a socket, no answer, then relaunched shows Outcome unknown with Retry under the same id, and nothing goes on its own', async () => {
    const { files, store } = queuedFiles([sentEntry(Date.now())]);
    const app = await queuedApp(store, { away: true, saved: idleHome() });
    try {
      expect(app.view.getByText('Outcome unknown. Retry uses the same command.')).toBeOnTheScreen();
      await app.reopen();
      expect(app.sends()).toEqual([]);
      await fireEvent.press(app.view.getByRole('button', { name: 'Retry same command' }));
      await act(async () => {});
      expect(app.sends()).toEqual([['sessions.send', { sessionId: 'home', text: 'Maybe delivered' }, expect.objectContaining({ commandId: 'on-wire' })]]);
      expect(files.size).toBe(0);
    } finally { await app.close(); }
  });

  test('row: a sent entry older than the receipt window offers Discard and no Retry', async () => {
    const { files, store } = queuedFiles([sentEntry(Date.now() - RECEIPT_WINDOW_MS - 1)]);
    const app = await queuedApp(store, { away: true, saved: idleHome() });
    try {
      expect(app.view.queryByRole('button', { name: 'Retry same command' })).toBeNull();
      await fireEvent.press(app.view.getByRole('button', { name: 'Discard' }));
      expect(files.size).toBe(0);
    } finally { await app.close(); }
  });

  test('row: the daemon refuses it, so the refusal shows and the file goes when the user dismisses it', async () => {
    const { files, store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await queue(app, 'refuse me');
      await app.reopen();
      expect(app.view.getByText('prompt_chars=10, asked for 11')).toBeOnTheScreen();
      expect(files.size).toBe(1);
      await fireEvent.press(app.view.getByRole('button', { name: 'Dismiss' }));
      expect(files.size).toBe(0);
    } finally { await app.close(); }
  });

  test('row: Cancel removes the file and returns the text to an empty composer', async () => {
    const { files, store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await queue(app, 'Never mind');
      await fireEvent.press(app.view.getByRole('button', { name: 'Cancel' }));
      expect(files.size).toBe(0);
      expect(app.view.getByLabelText('Message Mini')).toHaveDisplayValue('Never mind');
    } finally { await app.close(); }
  });

  test('row: a disconnected machine loses its queued messages', async () => {
    const { files, store } = queuedFiles();
    const app = await queuedApp(store);
    try {
      await app.drop();
      await queue(app, 'Gone with the machine');
      await app.disconnect();
      expect(files.size).toBe(0);
      expect(app.runtime.source.client.queuedSends?.getSnapshot()).toEqual([]);
    } finally { await app.close(); }
  });
});

describe('a conversation with a queued message', () => {
  test('stays saved with its message: after a relaunch while unreachable, with seven newer conversations saved since, it shows its content and the queued message', async () => {
    const disk = memoryTranscripts();
    const { store } = queuedFiles();
    const first = await queuedApp(store, { transcripts: disk.api });
    expect(first.view.getByText('The first answer.')).toBeOnTheScreen();
    await first.drop();
    await queue(first, 'Still here after a restart');
    expect(JSON.stringify(disk.copyOf(refKey(ref)))).toContain('The first answer.');
    for (let index = 1; index <= 7; index++) await act(async () => { await first.runtime.source.client.sessions.read({ environmentId: 'a', sessionId: `side-${index}` }, 'chat', new AbortController().signal); });
    await first.close();
    expect(disk.oldestFirst()).toEqual(['home', 'side-1', 'side-2', 'side-3', 'side-4', 'side-5', 'side-6', 'side-7']);
    const second = await queuedApp(store, { away: true, transcripts: disk.api });
    try {
      expect(second.view.getByText('The first answer.')).toBeOnTheScreen();
      expect(second.view.getByText('Still here after a restart')).toBeOnTheScreen();
      expect(second.view.getByText('Waiting for the machine')).toBeOnTheScreen();
    } finally { await second.close(); }
  });

  test('on an unreachable machine keeps the normal composer and no Read only, and queues; a machine that needs the user says Read only and Machine offline', async () => {
    const { files, store } = queuedFiles();
    const reachable = await queuedApp(store, { unreachable: true });
    try {
      await reachable.drop();
      expect(reachable.view.queryByText('Read only')).toBeNull();
      expect(reachable.view.queryByPlaceholderText('Machine offline')).toBeNull();
      expect(reachable.view.getByPlaceholderText('Message Mini')).toBeOnTheScreen();
      await queue(reachable, 'Queued while unreachable');
      expect([...files.values()]).toMatchObject([{ state: 'queued', params: { text: 'Queued while unreachable' } }]);
    } finally { await reachable.close(); }
    const needsUser = await queuedApp(queuedFiles().store, { unreachable: true, saved: idleHome(), status: { kind: 'failed', reason: 'unpaired', message: 'Pair again' } });
    try {
      expect(needsUser.view.getByText('Read only')).toBeOnTheScreen();
      expect(needsUser.view.getByPlaceholderText('Machine offline')).toBeOnTheScreen();
      expect(needsUser.view.getByRole('button', { name: 'Send' })).toBeDisabled();
    } finally { await needsUser.close(); }
  });
});
