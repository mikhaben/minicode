import { act, fireEvent, render, within } from '@testing-library/react-native';
import { processColor, View } from 'react-native';
import { createClient, type ClientOptions } from '@minicode/client';
import { DONE_HELD_MS, WORK_TICK_MS } from '@minicode/core';
import { agentStatus, createMinibotSource, subagentPanel, type LiveMinibotSource } from '@minicode/minibot';
import { MinibotProvider } from '@minicode/minibot/react';
import { NavigationContainer } from '@react-navigation/native';
import type { HostDataSource, HostStatus, SubscriptionHandlers } from '@minicode/host';
import type { HostSession, HostSessionSummary } from '@minicode/protocol';
import { TaskRow } from '../tasks/TaskRow';
import { SideTaskRow } from './TaskSheets';
import { SubagentsPill } from './SubagentParts';
import { createSyntheticRuntime } from '../app/source.synthetic';
import { LiveApp } from './LiveApp';
import { settleSheets } from '@minicode/modals/testing';
import { colors } from '../theme/tokens';

jest.mock('../ui/useReducedMotion', () => ({ useReducedMotion: () => false }));
const mockFaceTones: (string | undefined)[] = [];
jest.mock('../ui/FaceGlyph', () => {
  const actual = jest.requireActual<typeof import('../ui/FaceGlyph')>('../ui/FaceGlyph');
  return { ...actual, FaceGlyph: (props: Parameters<typeof actual.FaceGlyph>[0]) => { mockFaceTones.push(props.stateTone); return actual.FaceGlyph(props); } };
});
beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());

test.each([
  [{ backgroundTasks: 1 }, 'Background command…'],
  [{ latestTurn: { runId: 'r', state: 'failed' as const } }, 'Failed'],
  [{ latestTurn: { runId: 'r', state: 'stopped' as const, stoppedBy: { kind: 'user' as const } } }, 'Stopped by you'],
  [{ sending: true }, 'Sending…'],
])('side rows preserve authoritative state rather than Done or Idle: %j', async (row, label) => {
  const view = await render(<TaskRow title="Side" detail="Synthetic Mac" status={agentStatus(row)} tone="t3" onPress={() => {}} />);
  expect(view.getByText(label)).toBeOnTheScreen();
  expect(view.getByRole('button', { name: `Side, Synthetic Mac, ${label}` })).toBeOnTheScreen();
});

function statusSource() {
  const feeds: { env: string; params: { sessionId: string }; handlers: SubscriptionHandlers<'session'>; close: jest.Mock }[] = [];
  const cache = { read: () => undefined, keep: jest.fn(), forget() {}, forgetMachine() {} };
  const machines: ClientOptions['machines'] = { status: () => ({ kind: 'open' } as HostStatus), subscribeStatus: () => () => {},
    subscribe: ((_topic, params, handlers, env) => { const feed = { env, params: params as { sessionId: string }, handlers: handlers as SubscriptionHandlers<'session'>, close: jest.fn() }; feeds.push(feed); return { close: feed.close, restart() {}, input() {} }; }) as ClientOptions['machines']['subscribe'],
  };
  const client = createClient({ host: {} as HostDataSource, machines, cache, notify: run => { run(); return () => {}; } });
  const source = createMinibotSource({ client, machines, call: async () => { throw new Error('No commands in status tests'); }, preference: { read: async () => null, write: async () => {} } });
  return { feeds, source, cache };
}
const target = { environmentId: 'a', sessionId: 'child' };
const row: HostSessionSummary = { id: 'child', title: 'Side', projectId: 'p', cwd: '/synthetic', revision: 1, createdAt: 1, updatedAt: 1, status: 'running', needsInput: false, harness: 'claude', model: 'claude:opus', modelSettings: {}, runtimeMode: 'supervised' };
const snapshot = (id = 'child', kind = 'read', revision = 1): HostSession => ({ app: 'minibot', projectId: 'p', createdAt: 1, updatedAt: 1, revision, status: 'idle',
  session: { id, title: id, cwd: '/synthetic', harness: 'claude', model: 'claude:opus', modelSettings: {}, runtimeMode: 'supervised', busy: false,
    blocks: [{ id: 'u', role: 'user', text: 'Check', turn: { runId: 'r', state: 'settled' } }, { id: 'tool', role: 'tool', title: kind, kind, status: 'completed' }] },
});
const side = (ref = target, fields = row) => <SideTaskRow item={{ target: ref, row: fields, machine: 'Synthetic Mac', online: true }} onPress={() => {}} />;

test('mounted phone words share backend feeds, including rows below the sheet fold, and release only their demand', async () => {
  const f = statusSource();
  const tree = (first: boolean, second: boolean) => <MinibotProvider source={f.source}><View>{first && side()}{second && side()}{side({ ...target, environmentId: 'b' })}</View></MinibotProvider>;
  const view = await render(tree(true, true));
  expect(f.feeds.map(feed => [feed.env, feed.params.sessionId])).toEqual([['a', 'child'], ['b', 'child']]);
  await act(async () => f.feeds[0].handlers.snapshot({ kind: 'snapshot', value: snapshot() }, '1'));
  await act(async () => jest.advanceTimersByTime(2000));
  expect(view.getAllByRole('button', { name: 'Side, Synthetic Mac, Reading file…' })).toHaveLength(2);
  await view.rerender(tree(false, true));
  expect(f.feeds[0].close).not.toHaveBeenCalled();
  await view.rerender(tree(false, false));
  expect(f.feeds[0].close).toHaveBeenCalledTimes(1);
  expect(f.feeds[1].close).not.toHaveBeenCalled();
  await view.unmount();
  expect(f.feeds[1].close).toHaveBeenCalledTimes(1);
  expect(f.cache.keep.mock.calls.every(call => call[3] !== 'opened')).toBe(true);
  f.source.dispose();
});

test('phone target/source changes discard old words immediately; late snapshots cannot replace the current target', async () => {
  const old = statusSource(), next = statusSource();
  const tree = (source: LiveMinibotSource, ref = target, fields = row) => <MinibotProvider source={source}>{side(ref, fields)}</MinibotProvider>;
  const view = await render(tree(old.source));
  await act(async () => old.feeds[0].handlers.snapshot({ kind: 'snapshot', value: snapshot() }, '1'));
  await act(async () => jest.advanceTimersByTime(2000));
  await view.rerender(tree(old.source, { ...target, sessionId: 'new' }));
  expect(view.queryByText('Reading file…')).toBeNull();
  expect(old.feeds[0].close).toHaveBeenCalledTimes(1);
  await act(async () => old.feeds[0].handlers.snapshot({ kind: 'snapshot', value: snapshot('child', 'edit', 2) }, 'late'));
  expect(view.queryByText('Editing file…')).toBeNull();
  await act(async () => old.feeds[1].handlers.snapshot({ kind: 'snapshot', value: snapshot('new', 'edit') }, '2'));
  await act(async () => jest.advanceTimersByTime(2000));
  await view.rerender(tree(next.source, { ...target, sessionId: 'new' }));
  expect(view.queryByText('Editing file…')).toBeNull();
  expect(old.feeds[1].close).toHaveBeenCalledTimes(1);
  await view.rerender(tree(next.source, { ...target, sessionId: 'new' }, { ...row, status: 'idle', latestTurn: { runId: 'r', state: 'settled' } }));
  expect(next.feeds[0].close).toHaveBeenCalledTimes(1);
  expect(view.getByText('Done')).toBeOnTheScreen();
  await view.unmount(); old.source.dispose(); next.source.dispose();
});

test('a refused side-chat status feed names the access failure instead of calling the machine offline', async () => {
  const f = statusSource();
  const view = await render(<MinibotProvider source={f.source}>{side()}</MinibotProvider>);
  await act(async () => f.feeds[0].handlers.end!('forbidden'));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac · This device can’t open it, Thinking…' })).toBeOnTheScreen();
  expect(view.queryByText(/Offline/)).toBeNull();
  await view.unmount(); f.source.dispose();
});

test('the phone pill follows only its lead, updates that step with unchanged membership, and releases on source disposal', async () => {
  const f = statusSource();
  const home = snapshot('home');
  const panel = subagentPanel(home, { sessions: ['child', 'other'].map((sessionId, index) => ({ sessionId, relation: 'child', reports: true, row: { ...row, needsInput: false, createdAt: 2 - index } })) });
  const rows = [...panel.agents, ...panel.builtin, ...panel.earlier];
  const view = await render(<NavigationContainer><MinibotProvider source={f.source}><SubagentsPill target={{ ...target, sessionId: 'home' }} rows={rows} /></MinibotProvider></NavigationContainer>);
  expect(f.feeds.map(feed => feed.params.sessionId)).toEqual(['child']);
  await act(async () => f.feeds[0].handlers.snapshot({ kind: 'snapshot', value: snapshot() }, '1'));
  await act(async () => jest.advanceTimersByTime(2000));
  expect(view.getByRole('button', { name: 'Sub-agents, 2, Reading file…' })).toBeOnTheScreen();
  await act(async () => f.feeds[0].handlers.event({ kind: 'snapshot', value: snapshot('child', 'edit', 2) }, '2'));
  await act(async () => jest.advanceTimersByTime(2000));
  expect(view.getByRole('button', { name: 'Sub-agents, 2, Editing file…' })).toBeOnTheScreen();
  await act(async () => f.source.dispose());
  expect(f.feeds[0].close).toHaveBeenCalledTimes(1);
  await view.unmount();
});

test('every face in the pill follows the read rule: a running lead works and a read finished child rests (defect: the stacked child drew its raw Done while its row said Idle)', async () => {
  const f = statusSource();
  const read = { ...row, status: 'idle' as const, needsInput: false, createdAt: 1, updatedAt: 5, seenAt: 6, latestTurn: { runId: 'r', state: 'settled' as const, endedAt: 5 } };
  const panel = subagentPanel(snapshot('home'), { sessions: [{ sessionId: 'child', relation: 'child', reports: true, row: { ...row, needsInput: false, createdAt: 2 } }, { sessionId: 'other', relation: 'child', reports: true, row: read }] });
  const rows = [...panel.agents, ...panel.builtin, ...panel.earlier];
  expect(rows.map(item => [item.id, item.view.tone])).toEqual([['agent:child', 'run'], ['agent:other', 'done']]);
  mockFaceTones.length = 0;
  const view = await render(<NavigationContainer><MinibotProvider source={f.source}><SubagentsPill target={{ ...target, sessionId: 'home' }} rows={rows} /></MinibotProvider></NavigationContainer>);
  expect(new Set(mockFaceTones)).toEqual(new Set(['run', 'quiet']));
  await view.unmount(); f.source.dispose();
});

test('a read child that takes the pill over from a lead that left rests rather than inherit the lead’s Done hold (defect: the hold belonged to the pill, not to the finish it watched)', async () => {
  const f = statusSource();
  const read = { ...row, status: 'idle' as const, needsInput: false, createdAt: 1, updatedAt: 5, seenAt: 6, latestTurn: { runId: 'r', state: 'settled' as const, endedAt: 5 } };
  const lead = { sessionId: 'child', relation: 'child' as const, reports: true, row: { ...row, needsInput: false, createdAt: 2 } };
  const other = { sessionId: 'other', relation: 'child' as const, reports: true, row: read };
  const pill = (sessions: (typeof lead | typeof other)[]) => {
    const panel = subagentPanel(snapshot('home'), { sessions });
    return <NavigationContainer><MinibotProvider source={f.source}><SubagentsPill target={{ ...target, sessionId: 'home' }} rows={[...panel.agents, ...panel.builtin, ...panel.earlier]} /></MinibotProvider></NavigationContainer>;
  };
  const view = await render(pill([lead, other]));
  await act(async () => jest.advanceTimersByTime(2000));
  expect(view.getByRole('button', { name: /^Sub-agents, 2, / })).toBeOnTheScreen();
  mockFaceTones.length = 0;
  await view.rerender(pill([other]));
  expect(view.getByRole('button', { name: 'Sub-agents, 1, Idle' })).toBeOnTheScreen();
  expect(mockFaceTones).not.toContain('done');
  await view.unmount(); f.source.dispose();
});

test('side-chat identity stays t3 through failure and sending, in the sheet and the opened header', async () => {
  const f = statusSource();
  const item = { target: { environmentId: 'a', sessionId: 'agent-parent' }, row: { ...row, status: 'idle' as const, latestTurn: { runId: 'r', state: 'failed' as const } }, machine: 'Synthetic Mac', online: true };
  const view = await render(<MinibotProvider source={f.source}><SideTaskRow item={item} onPress={() => {}} /></MinibotProvider>);
  const fill = { type: 0, payload: processColor(colors.tone3) };
  expect(view.getByTestId('task-face-body').props.fill).toEqual(fill);
  await view.rerender(<MinibotProvider source={f.source}><SideTaskRow item={{ ...item, row: { ...row, status: 'idle', sending: true } }} onPress={() => {}} /></MinibotProvider>);
  expect(view.getByTestId('task-face-body').props.fill).toEqual(fill);
  await view.unmount(); f.source.dispose();
  const runtime = await createSyntheticRuntime('agent-status-failed');
  const opened = await render(<LiveApp runtime={runtime} previewPath="session/minibot-synthetic/agent-parent" />);
  try {
    await act(async () => jest.advanceTimersByTime(2000));
    expect(within(opened.getByTestId('side-chat-header')).getByTestId('task-face-body').props.fill).toEqual(fill);
  } finally { await opened.unmount(); runtime.dispose(); }
});

test.each([
  ['working', 'Running command…', 'Reading file…', 'Editing file…'],
  ['thinking', 'Thinking…', 'Thinking…', 'Thinking…'],
  ['sending', 'Sending…', 'Sending…', 'Sending…'],
  ['approval', 'Waiting for approval…', 'Waiting for approval…', 'Waiting for approval…'],
  ['question', 'Asking a question…', 'Asking a question…', 'Asking a question…'],
  ['background', 'Background command · pnpm dev…', 'Background command · pnpm dev…', 'Background command · pnpm dev…'],
  ['done', 'Done', 'Done', 'Done'], ['failed', 'Failed', 'Failed', 'Failed'], ['stopped', 'Stopped by you', 'Stopped by you', 'Stopped by you'],
])('the live phone header, pill and side sheet keep each agent’s own %s state', async (state, mini, child, sideWords) => {
  const runtime = await createSyntheticRuntime(`agent-status-${state}`);
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => jest.advanceTimersByTime(2000));
    expect(within(view.getByTestId('home-chat-header')).getByText(mini)).toBeOnTheScreen();
    expect(view.getByRole('button', { name: `Sub-agents, 1, ${child}` })).toBeOnTheScreen();
    if (state === 'done') {
      const transcript = within(view.getByTestId('live-transcript'));
      // Only the folded batch carries the summary; a settled turn has no status line under it.
      expect(transcript.getAllByLabelText('Ran 4 commands').map(node => node.props.accessibilityRole)).toEqual(['button']);
      expect(transcript.queryByText(/^Worked for/)).toBeNull();
      expect(transcript.queryByText('Ran 4 commands · 2m')).toBeNull();
    }
    if (state === 'approval') expect(view.getByRole('button', { name: 'Allow' })).toBeOnTheScreen();
    if (state === 'question') expect(view.getByRole('header', { name: 'Which checks?' })).toBeOnTheScreen();
    if (state === 'failed') {
      expect(view.getByLabelText('Turn failed')).toBeOnTheScreen();
      expect(view.getByRole('button', { name: 'Retry' })).toBeOnTheScreen();
    }
    await fireEvent.press(view.getByRole('button', { name: /^Side chats,/ }));
    await act(async () => jest.advanceTimersByTime(40));
    await act(async () => settleSheets());
    await act(async () => jest.advanceTimersByTime(0));
    await act(async () => jest.advanceTimersByTime(2000));
    expect(view.getAllByRole('button', { name: new RegExp(`, Synthetic Mac, ${sideWords.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`) }).length).toBeGreaterThan(0);
  } finally { await view.unmount(); runtime.dispose(); }
});

test('a side chat row reads Done while its finish is unread however long, and once read after the hold since the phone saw that finish it rests at once (defects: Done stays on a read chat forever, or reading a long-unread finish replays the hold)', async () => {
  const f = statusSource();
  const ended = Date.now() - 3_600_000;
  const finished = { ...row, status: 'idle' as const, updatedAt: ended, latestTurn: { runId: 'r', state: 'settled' as const, endedAt: ended } };
  const tree = (fields: HostSessionSummary) => <MinibotProvider source={f.source}>{side(target, fields)}</MinibotProvider>;
  const view = await render(tree({ ...finished, seenAt: ended - 1 }));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Done' })).toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(24 * 3_600_000));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Done' })).toBeOnTheScreen();
  await view.rerender(tree({ ...finished, seenAt: Date.now() }));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Idle' })).toBeOnTheScreen();
  await view.unmount(); f.source.dispose();
});

test('a finish read soon after the phone saw it keeps Done only for the shared hold counted from that sight, not from the read (defect: the hold started when read flipped)', async () => {
  const f = statusSource();
  const tree = (fields: HostSessionSummary) => <MinibotProvider source={f.source}>{side(target, fields)}</MinibotProvider>;
  const view = await render(tree({ ...row, status: 'running', latestTurn: { runId: 'r', state: 'running' } }));
  const ended = Date.now();
  const finished = { ...row, status: 'idle' as const, updatedAt: ended, latestTurn: { runId: 'r', state: 'settled' as const, endedAt: ended } };
  await view.rerender(tree({ ...finished, seenAt: ended - 1 }));
  await act(async () => jest.advanceTimersByTime(1000));
  await view.rerender(tree({ ...finished, seenAt: ended + 1 }));
  await act(async () => jest.advanceTimersByTime(DONE_HELD_MS - 1000 - 1));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Done' })).toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(1));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Idle' })).toBeOnTheScreen();
  await view.unmount(); f.source.dispose();
});

test('a row mounted on an already read finish rests at once, whatever its end time (defect: every remount of a read chat replays Done)', async () => {
  const f = statusSource();
  for (const ended of [Date.now() - 3_600_000, Date.now(), Date.now() + 30_000]) {
    const view = await render(<MinibotProvider source={f.source}>{side(target, { ...row, status: 'idle', updatedAt: ended, seenAt: ended + 1, latestTurn: { runId: 'r', state: 'settled', endedAt: ended } })}</MinibotProvider>);
    expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Idle' })).toBeOnTheScreen();
    await view.unmount();
  }
  f.source.dispose();
});

test.each([30_000, -30_000])('a finish watched with the machine clock %i ms off the phone still holds Done exactly the shared hold of phone time (defect: daemon endedAt against the phone clock stretches or skips the hold)', async skew => {
  const f = statusSource();
  const tree = (fields: HostSessionSummary) => <MinibotProvider source={f.source}>{side(target, fields)}</MinibotProvider>;
  const view = await render(tree({ ...row, status: 'running', latestTurn: { runId: 'r', state: 'running' } }));
  const ended = Date.now() + skew;
  await view.rerender(tree({ ...row, status: 'idle', updatedAt: ended, seenAt: ended + 1, latestTurn: { runId: 'r', state: 'settled', endedAt: ended } }));
  await act(async () => jest.advanceTimersByTime(DONE_HELD_MS - 1));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Done' })).toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(1));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Idle' })).toBeOnTheScreen();
  await view.unmount(); f.source.dispose();
});

test('a side chat that finishes while read shows Done for the shared hold, then Idle (defect: Done never clears, or never shows for a finish seen in view)', async () => {
  const f = statusSource();
  const tree = (fields: HostSessionSummary) => <MinibotProvider source={f.source}>{side(target, fields)}</MinibotProvider>;
  const view = await render(tree({ ...row, status: 'running', latestTurn: { runId: 'r', state: 'running' } }));
  await act(async () => jest.advanceTimersByTime(1000));
  const ended = Date.now();
  await view.rerender(tree({ ...row, status: 'idle', updatedAt: ended, seenAt: ended + 1, latestTurn: { runId: 'r', state: 'settled', endedAt: ended } }));
  await act(async () => jest.advanceTimersByTime(DONE_HELD_MS - 1));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Done' })).toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(1));
  await act(async () => jest.advanceTimersByTime(WORK_TICK_MS));
  expect(view.getByRole('button', { name: 'Side, Synthetic Mac, Idle' })).toBeOnTheScreen();
  await view.rerender(tree({ ...row, status: 'running', updatedAt: ended + 5000, seenAt: ended + 1 }));
  await act(async () => jest.advanceTimersByTime(2000));
  expect(view.queryByRole('button', { name: /, (Done|Idle)$/ })).toBeNull();
  await view.unmount(); f.source.dispose();
});
