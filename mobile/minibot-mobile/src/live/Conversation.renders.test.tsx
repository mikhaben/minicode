import { dirname } from 'node:path';
import { act, fireEvent, render } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Block, HostSession, MinibotProfile, SessionSync } from '@minicode/protocol';
import { Linking, StyleSheet, VirtualizedList } from 'react-native';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';
import { liveNavigation } from './tapRouting';

const mockCount = { rows: 0, markdown: 0, cells: 0, groupings: 0, conversations: 0 };
const cellRenderer = jest.requireActual<{ default: { prototype: { render(): unknown } } }>(require.resolve('@react-native/virtualized-lists/Lists/VirtualizedListCellRenderer', { paths: [dirname(require.resolve('react-native/package.json'))] })).default;
beforeAll(() => {
  const render = cellRenderer.prototype.render;
  jest.spyOn(cellRenderer.prototype, 'render').mockImplementation(function (this: unknown) { mockCount.cells++; return render.call(this); });
});
jest.mock('../home/MessageMenu', () => {
  const actual = jest.requireActual<typeof import('../home/MessageMenu')>('../home/MessageMenu');
  return { ...actual, useMessageMenu: (...args: Parameters<typeof actual.useMessageMenu>) => { mockCount.rows++; return actual.useMessageMenu(...args); } };
});
jest.mock('@minicode/core', () => {
  const actual = jest.requireActual<typeof import('@minicode/core')>('@minicode/core');
  return { ...actual, turnsOfSession: (...args: Parameters<typeof actual.turnsOfSession>) => { mockCount.groupings++; return actual.turnsOfSession(...args); } };
});
jest.mock('@minicode/minibot/react', () => {
  const actual = jest.requireActual<typeof import('@minicode/minibot/react')>('@minicode/minibot/react');
  return { ...actual, useLastRead: (...args: Parameters<typeof actual.useLastRead>) => { mockCount.conversations++; return actual.useLastRead(...args); } };
});
jest.mock('./Markdown', () => {
  const actual = jest.requireActual<typeof import('./Markdown')>('./Markdown');
  return { ...actual, Markdown: (props: Parameters<typeof actual.Markdown>[0]) => {
    mockCount.markdown++;
    return jest.requireActual<typeof import('react')>('react').createElement(actual.Markdown, props);
  } };
});

const HOME = { environmentId: 'a', sessionId: 'home' }, SIDE = { environmentId: 'a', sessionId: 'side' };
const machines = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: HOME.sessionId, projectId: 'project', cwd: '/synthetic' } };
function conversation(sessionId: string, pairs: number, streaming: string, seenAt = Number.MAX_SAFE_INTEGER): HostSession {
  const blocks: Block[] = [];
  for (let index = 1; index <= pairs; index++) {
    const last = index === pairs;
    blocks.push({ id: `${sessionId}-u${index}`, role: 'user', text: `Question ${index}`, startedAt: index, durationMs: 1, turn: { runId: `r${index}`, state: last ? 'running' : 'settled' } });
    blocks.push({ id: `${sessionId}-a${index}`, role: 'assistant', text: last ? streaming : `Answer ${index} with **bold** text and a [link](https://example.test) across a line or two.`, ...(last ? { streaming: true } : {}) });
  }
  return { app: 'minibot', projectId: 'project', createdAt: 1, updatedAt: 1, revision: 1, status: 'running', runId: `r${pairs}`, seenAt, session: {
    id: sessionId, cwd: '/synthetic', title: sessionId === 'home' ? 'Mini' : 'Side chat', harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised', busy: true, blocks,
    nativeAgents: [{ id: 'native-1', name: 'Explorer', availability: { kind: 'available' } } as never],
  } };
}

async function mount() {
  const feeds = new Map<string, (sync: SessionSync, cursor: string) => void>();
  const status = { kind: 'open', welcome: {} } as unknown as import('@minicode/host').HostStatus;
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => HOME.environmentId, write: async () => {} },
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      if (topic === 'session') feeds.set((params as { sessionId: string }).sessionId, handlers.snapshot as (sync: SessionSync, cursor: string) => void);
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  for (let flush = 0; flush < 5; flush++) await act(async () => { jest.advanceTimersByTime(0); await Promise.resolve(); });
  const revisions = new Map<string, { revision: number; text: string }>();
  return {
    view, runtime,
    async open(sessionId: string, pairs: number, streaming = 'Streaming', seenAt?: number, sent?: string, harness = 'claude') {
      const value = conversation(sessionId, pairs, streaming, seenAt);
      value.session.harness = harness;
      if (sent && value.session.blocks?.[0]?.role === 'user') value.session.blocks[0].text = sent;
      revisions.set(sessionId, { revision: 1, text: streaming });
      for (let flush = 0; flush < 5 && !feeds.has(sessionId); flush++) await act(async () => { jest.advanceTimersByTime(0); await Promise.resolve(); });
      await act(async () => feeds.get(sessionId)!({ kind: 'snapshot', value }, '1'));
    },
    async stream(sessionId: string, pairs: number) {
      const held = revisions.get(sessionId)!, revision = held.revision + 1, append = ` ${revision}`;
      const value = conversation(sessionId, pairs, held.text);
      await act(async () => feeds.get(sessionId)!({ kind: 'delta', base: held.revision, value: { ...value, revision, session: { ...value.session, blocks: undefined } } as HostSession, blocks: [], appends: [{ blockId: `${sessionId}-a${pairs}`, from: held.text.length, append }] }, String(revision)));
      revisions.set(sessionId, { revision, text: held.text + append });
    },
  };
}
async function placeAtEnd(view: Awaited<ReturnType<typeof mount>>['view']) {
  const list = view.getAllByTestId('live-transcript').at(-1)!;
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 800 } } });
  for (let round = 0; round < 4; round++) {
    let y = 120;
    for (const cell of view.getAllByTestId(/^turn-cell-/)) { await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y, width: 400, height: 100 } } }); y += 100; }
    await fireEvent(list, 'contentSizeChange', 400, y + 100);
    await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: Math.max(0, y + 100 - 800) }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height: y + 100 } } });
    await act(async () => { jest.advanceTimersByTime(100); });
  }
}
const settle = async () => { await act(async () => { jest.advanceTimersByTime(1000); }); };
function counted() { const start = { ...mockCount }; return () => ({ cells: mockCount.cells - start.cells, rows: mockCount.rows - start.rows, markdown: mockCount.markdown - start.markdown, groupings: mockCount.groupings - start.groupings, conversations: mockCount.conversations - start.conversations }); }
const NOTHING = { cells: 0, rows: 0, markdown: 0, groupings: 0, conversations: 0 };
function scene(view: Awaited<ReturnType<typeof mount>>['view'], name: 'Home' | 'Settings') {
  const screens = view.container.queryAll(node => typeof node.props.onWillAppear === 'function' && typeof node.props.onGestureCancel === 'function');
  const home = screens.filter(node => node.queryAll(inner => inner.props.testID === 'home-chat-header').length > 0);
  if (screens.length !== 2 || home.length !== 1) throw new Error(`expected Home under Settings, found ${screens.length} screens and ${home.length} Home`);
  return name === 'Home' ? home[0]! : screens.find(node => node !== home[0])!;
}
const cellIds = (view: Awaited<ReturnType<typeof mount>>['view']) => view.queryAllByTestId(/^turn-cell-/).map(cell => String(cell.props.testID).slice('turn-cell-'.length));

test.each(['antigravity', 'claude'])('missing settings blocks a busy %s composer because it can steer', async harness => {
  jest.useFakeTimers();
  const f = await mount();
  try {
    await f.open('home', 1, 'Streaming', undefined, undefined, harness);
    await fireEvent.changeText(f.view.getByTestId('live-composer'), 'A follow-up');
    const send = f.view.queryByRole('button', { name: 'Send' });
    const notice = f.view.queryByText(/Follow-up settings unavailable/);
    expect(send).toBeNull();
    expect(notice).toBeOnTheScreen();
  } finally {
    await f.view.unmount();
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('the home feed opens sent and reply links with the X mark and a globe fallback', async () => {
  jest.useFakeTimers();
  const f = await mount();
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const sent = 'https://x.com/synthetic', reply = 'https://twitter.com/synthetic', fallback = 'https://example.invalid/path';
  try {
    await f.open('home', 1, `[Thread on X](${reply}) and [Unknown site](${fallback}).`, undefined, `See ${sent}.`);
    await placeAtEnd(f.view);
    expect(f.view.getAllByTestId('website-mark-x', { includeHiddenElements: true })).toHaveLength(2);
    expect(f.view.getByTestId('website-mark-globe', { includeHiddenElements: true })).toBeOnTheScreen();
    const links = f.view.getAllByRole('link');
    expect(links).toHaveLength(3);
    for (const link of links) await fireEvent.press(link);
    expect(open.mock.calls).toEqual([[sent], [reply], [fallback]]);
  } finally {
    open.mockRestore();
    await f.view.unmount();
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('a streamed reply renders only its own row and cell on screen; under Settings or a side chat Home renders none, then shows the newest reply in one row render on return (defect: Fabric native-stack leaves the screen under the top one unfrozen, so Home rendered every delta under Settings)', async () => {
  jest.useFakeTimers();
  const f = await mount();
  try {
    await f.open('home', 30);
    await settle();
    await placeAtEnd(f.view);
    await settle();
    expect(cellIds(f.view)).toContain('agent:home-u30');
    let done = counted();
    for (let step = 0; step < 10; step++) await f.stream('home', 30);
    expect(done()).toMatchObject({ cells: 10, rows: 10, markdown: 10 });
    done = counted();
    await fireEvent.press(f.view.getByRole('button', { name: 'Settings' }));
    await settle();
    expect(done()).toMatchObject({ cells: 0, rows: 0, markdown: 0 });
    done = counted();
    for (let step = 0; step < 10; step++) await f.stream('home', 30);
    expect(done()).toEqual(NOTHING);
    expect(f.view.queryByText(/ 21$/)).toBeNull();
    done = counted();
    await act(async () => { liveNavigation.goBack(); });
    await settle();
    expect(done()).toMatchObject({ cells: 1, rows: 1, markdown: 1 });
    expect(f.view.getByText(/ 21$/)).toBeOnTheScreen();
    done = counted();
    await act(async () => { liveNavigation.navigate('Conversation', SIDE); });
    await f.open('side', 20);
    await settle();
    await placeAtEnd(f.view);
    const sideCells = cellIds(f.view);
    expect(sideCells.every(id => id.includes(':side-'))).toBe(true);
    expect(done().rows).toBe(sideCells.length);
    done = counted();
    for (let step = 0; step < 10; step++) await f.stream('home', 30);
    expect(done()).toEqual(NOTHING);
    done = counted();
    await act(async () => { liveNavigation.goBack(); });
    await settle();
    expect(done()).toMatchObject({ cells: 1, rows: 1, markdown: 1 });
    expect(f.view.getByText(/ 31$/)).toBeOnTheScreen();
    expect(liveNavigation.getCurrentOptions()).toMatchObject({ freezeOnBlur: true });
    await f.view.unmount();
  } finally {
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('the back swipe’s first frames show Home’s newest reply while Settings is still on top, and a cancelled swipe covers Home again (defect: Home stayed paused until the swipe ended, so the swipe revealed an old reply; the native gesture itself is deferred to a device)', async () => {
  jest.useFakeTimers();
  const f = await mount();
  try {
    await f.open('home', 30);
    await settle();
    await placeAtEnd(f.view);
    await settle();
    await fireEvent.press(f.view.getByRole('button', { name: 'Settings' }));
    await settle();
    let done = counted();
    for (let step = 0; step < 10; step++) await f.stream('home', 30);
    expect(done()).toEqual(NOTHING);
    done = counted();
    await fireEvent(scene(f.view, 'Home'), 'willAppear');
    await settle();
    expect(liveNavigation.getCurrentRoute()?.name).toBe('Settings');
    expect(f.view.getByText(/ 11$/, { includeHiddenElements: true })).toBeTruthy();
    expect(done()).toMatchObject({ cells: 1, rows: 1, markdown: 1 });
    await fireEvent(scene(f.view, 'Settings'), 'gestureCancel');
    await settle();
    done = counted();
    for (let step = 0; step < 10; step++) await f.stream('home', 30);
    expect(done()).toEqual(NOTHING);
    expect(f.view.queryByText(/ 21$/, { includeHiddenElements: true })).toBeNull();
    await fireEvent(scene(f.view, 'Home'), 'willAppear');
    await fireEvent(scene(f.view, 'Home'), 'willDisappear');
    await settle();
    done = counted();
    for (let step = 0; step < 10; step++) await f.stream('home', 30);
    expect(done()).toEqual(NOTHING);
    await act(async () => { liveNavigation.goBack(); });
    await settle();
    expect(f.view.getByText(/ 31$/)).toBeOnTheScreen();
    await f.view.unmount();
  } finally {
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('a conversation renders its newest turns in its first render', async () => {
  jest.useFakeTimers();
  const f = await mount();
  try {
    await f.open('home', 30);
    expect(cellIds(f.view).at(-1)).toBe('agent:home-u30');
    await f.view.unmount();
  } finally {
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('scrolling up joins earlier turns eight at a time, rendering only the joined rows and regrouping nothing', async () => {
  jest.useFakeTimers();
  const f = await mount();
  try {
    await f.open('home', 60);
    await placeAtEnd(f.view);
    await settle();
    const list = f.view.getByTestId('live-transcript'), before = cellIds(f.view);
    const scroll = (y: number, height: number) => fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height } } });
    let height = 120 + before.length * 100 + 100, done = counted();
    await scroll(1500, height);
    await scroll(1400, height);
    const joined = cellIds(f.view).slice(0, cellIds(f.view).length - before.length);
    expect(joined).toHaveLength(8);
    expect(cellIds(f.view).slice(8)).toEqual(before);
    expect(done()).toMatchObject({ rows: 8, groupings: 0 });
    await scroll(1300, height);
    expect(cellIds(f.view)).toHaveLength(before.length + 8);
    height += 800;
    await fireEvent(list, 'contentSizeChange', 400, height);
    await scroll(2200, height);
    await scroll(1500, height);
    expect(cellIds(f.view)).toHaveLength(before.length + 16);
    await f.view.unmount();
  } finally {
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('an unread reply far above the end first renders the page above it and a screen below it, not every row down to the end', async () => {
  jest.useFakeTimers();
  const f = await mount();
  try {
    await f.open('home', 120, 'Streaming', 20.5);
    const shown = cellIds(f.view);
    expect(shown).toContain('agent:home-u20');
    expect(shown[0]).toBe('agent:home-u16');
    expect(shown.length).toBeLessThan(40);
    await f.view.unmount();
  } finally {
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('a scroll to a row the list has not measured moves toward it by the measured rows’ average', async () => {
  jest.useFakeTimers();
  const scrollTo = jest.spyOn(VirtualizedList.prototype, 'scrollToOffset');
  const f = await mount();
  try {
    await f.open('home', 30);
    await act(async () => { f.view.getByTestId('live-transcript').props.onScrollToIndexFailed({ index: 30, averageItemLength: 120, highestMeasuredFrameIndex: 9 }); });
    expect(scrollTo.mock.lastCall?.[0]).toEqual({ offset: 3600, animated: false });
    await f.view.unmount();
  } finally {
    scrollTo.mockRestore();
    f.runtime.dispose();
    jest.useRealTimers();
  }
});

test('an unread reply above tall rows and a one-row latest slice is in the first render and placed exactly before the deadline', async () => {
  jest.useFakeTimers();
  const scrollTo = jest.spyOn(VirtualizedList.prototype, 'scrollToOffset');
  const f = await mount();
  try {
    await f.open('home', 40, 'A very long latest reply. '.repeat(200), 31.5);
    const target = f.view.getByTestId('turn-cell-agent:home-u31');
    const list = f.view.getByTestId('live-transcript'), feedTop = StyleSheet.flatten(list.props.contentContainerStyle).paddingTop as number;
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 800 } } });
    let y = feedTop, targetTop = 0;
    for (const cell of f.view.getAllByTestId(/^turn-cell-/)) {
      if (cell === target) targetTop = y;
      await fireEvent(cell, 'layout', { nativeEvent: { layout: { x: 0, y, width: 400, height: 2000 } } });
      y += 2000;
    }
    await fireEvent(list, 'contentSizeChange', 400, y);
    expect(scrollTo.mock.lastCall?.[0]).toEqual({ offset: targetTop - feedTop, animated: false });
    expect(list).toHaveStyle({ opacity: 0 });
    await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: targetTop - feedTop }, layoutMeasurement: { width: 400, height: 800 }, contentSize: { width: 400, height: y } } });
    expect(list).toHaveStyle({ opacity: 1 });
    await f.view.unmount();
  } finally {
    scrollTo.mockRestore();
    f.runtime.dispose();
    jest.useRealTimers();
  }
});
