import type { FunctionComponent } from 'react';
import 'expo';
import '../../app/runtime';
import { Profiler } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSessionSummary } from '@minicode/protocol';
import { MOCK_MACHINE, serveDemo, serveMachines } from '../../testing/machines';
import { navigationRef } from '../../app/AppNavigator';
import App from '../../../App';
import { disposeMachineData } from '../../data/sourceData';
import { counted, presentSheets, settle } from '../../testing/home';
import { swipeBack } from '../../testing/navigation';

// Perf tests 1-5 and 12 (perf.md §9) at the screen level. Two leaves are counted, each drawing
// the real one: the row shell inside the SessionRow memo boundary, and the row body below the
// content memo inside it. A freshness change legitimately repaints the shell, never the body.
const mockRenders: string[] = [];
const mockShells: string[] = [];
jest.mock('./RowBody', () => {
  const actual = jest.requireActual<typeof import('./RowBody')>('./RowBody');
  const { createElement: mockCreate } = jest.requireActual<typeof import('react')>('react');
  return { ...actual, RowBody: (props: { session: HostSessionSummary }) => { mockRenders.push(props.session.id); return mockCreate(actual.RowBody, props as never); } };
});
jest.mock('./SessionRow', () => {
  const actual = jest.requireActual<typeof import('./SessionRow')>('./SessionRow');
  const { createElement: mockCreate, memo: mockMemo } = jest.requireActual<typeof import('react')>('react');
  // The real row's own memo boundary, rebuilt around a counter: a row without one fails here.
  type MockRowProps = { item: { session: HostSessionSummary } };
  const row = actual.SessionRow as unknown as { $$typeof: symbol; type: FunctionComponent<MockRowProps>; compare: ((a: MockRowProps, b: MockRowProps) => boolean) | null };
  if (row.$$typeof !== Symbol.for('react.memo')) throw new Error('SessionRow must be memoized');
  const counted: FunctionComponent<MockRowProps> = props => { mockShells.push(props.item.session.id); return mockCreate(row.type, props); };
  return { ...actual, SessionRow: mockMemo(counted, row.compare ?? undefined) };
});

let commits = 0;
async function launch(scenario: 'demo' | 'stress' = 'demo') {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler });
  const recorded = counted(source);
  serveDemo(recorded.host);
  await render(<Profiler id="app" onRender={(_id, phase) => { if (phase !== 'nested-update') commits++; }}><App /></Profiler>);
  await settle(scheduler);
  mockRenders.length = 0;
  mockShells.length = 0;
  commits = 0;
  return { scheduler, source, ...recorded };
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// Perf test 1. Defects: rows lose identity (array rebuilt, inline props, unstable keys) or rows are
// not memoized, so one upsert repaints every row.
test('one list upsert re-renders only its own row', async () => {
  const { scheduler, source } = await launch();
  await source.call('sessions.update', { projectId: 'project-atlas', sessionId: 'session-4', title: 'Renamed' });
  await settle(scheduler);
  expect(screen.getByRole('button', { name: /^Renamed, / })).toBeOnTheScreen();
  expect(mockRenders).toEqual(['session-4']);
  expect(mockShells).toEqual(['session-4']);
});

// Perf test 2 (PC-4). Defect: the store sets state per wire event, so three upserts commit three
// times. FlashList's layout correction inside the same commit (a nested update) is not another frame.
test('upserts from three projects in one frame commit home once', async () => {
  const { scheduler, source } = await launch();
  await act(async () => {
    await source.call('pins.set', { sessionId: 'session-4', pinned: true });
    await source.call('pins.set', { sessionId: 'session-5', pinned: true });
    await source.call('pins.set', { sessionId: 'session-6', pinned: true });
    scheduler.advance(0);
    await Promise.resolve();
  });
  expect(commits).toBe(0);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(commits).toBe(1);
  expect([...mockRenders].sort()).toEqual(['session-4', 'session-5', 'session-6']);
});

// Perf test 3 (PC-3). Defects: snapshot application drops identity, or the row content repaints
// when only its freshness changes, so a reconnect repaints every row.
test('a reconnect re-snapshot with equal revisions repaints no row', async () => {
  const { scheduler, source } = await launch();
  await act(async () => { source.simulateReconnect(); jest.advanceTimersByTime(16); });
  expect(screen.getByRole('button', { name: /^Review atlas-api · 4, / }).props.accessibilityActions).toBeUndefined();
  await settle(scheduler);
  expect(screen.getByRole('button', { name: /^Review atlas-api · 4, / }).props.accessibilityActions).toHaveLength(2);
  expect(screen.getAllByRole('button', { name: /^Review / }).length).toBeGreaterThan(0);
  expect(mockRenders).toEqual([]);
});

// Perf test 4 (PC-5). Defect: the list renders every row (a ScrollView map or a broken FlashList).
test('the 200-session stress home renders fewer than 20 rows', async () => {
  await launch('stress');
  const before = await screen.findAllByRole('button', { name: /, (Idle|Finished, not opened|Needs you)$/ });
  expect(before.length).toBeGreaterThan(0);
  expect(before.length).toBeLessThan(20);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(new Set(mockRenders).size).toBeLessThan(20);
});

// Perf test 5. Defect: collapse state lives in rows or rebuilds every row.
test('collapsing a project removes its rows and repaints no other row', async () => {
  await launch();
  await fireEvent.press(screen.getByRole('button', { name: 'atlas-api, 3 sessions' }));
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.getByRole('button', { name: 'atlas-api, 3 sessions' }).props.accessibilityState).toMatchObject({ expanded: false });
  expect(screen.queryByRole('button', { name: /^Review atlas-api/ })).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: /^Review field-notes/ })).toHaveLength(4);
  expect(mockRenders).toEqual([]);
  expect(mockShells).toEqual([]);
});

// Perf test 12 (PC-15), I-D3, root D18. Defects: screens own the list subscriptions (closed or
// reopened around Chat), Home opens a second index for a machine, one machine's index closes
// another's, or a disconnected machine keeps its lists and sessions open.
test('Home holds one index per paired machine across Chat, and a disconnected machine none', async () => {
  const scheduler = createManualScheduler();
  const first = counted(createMockHost({ scenario: 'demo', scheduler }));
  const second = counted(createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' }));
  serveMachines({ [MOCK_MACHINE]: first.host, gateway: second.host }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  await settle(scheduler);
  expect([first.open('sessions.list'), second.open('sessions.list')]).toEqual([3, 3]);
  await fireEvent.press(screen.getAllByRole('button', { name: /^Review atlas-api · 4, / })[0]!);
  await settle(scheduler);
  await swipeBack();
  await settle(scheduler);
  expect([first.open('sessions.list'), second.open('sessions.list')]).toEqual([3, 3]);
  expect([first, second].map(machine => machine.subscribes.filter(entry => entry.topic === 'sessions.list').length)).toEqual([3, 3]);
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('Machine', { machineId: 'gateway' }); });
  await fireEvent.press(screen.getByRole('button', { name: 'Disconnect' }));
  await presentSheets();
  await fireEvent.press(screen.getAllByRole('button', { name: 'Disconnect' }).at(-1)!);
  await settle(scheduler);
  await waitFor(() => expect(second.open('sessions.list')).toBe(0));
  expect(second.open('session')).toBe(0);
  expect(first.open('sessions.list')).toBe(3);
});
