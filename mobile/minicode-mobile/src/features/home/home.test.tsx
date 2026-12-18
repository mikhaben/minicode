import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as Haptics from 'expo-haptics';
import { type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { WORK_HOLD_MS } from '@minicode/core';
import type { HostSessionSummary, SessionSearchResult } from '@minicode/protocol';
import { serveDemo, serveMachines } from '../../testing/machines';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { disposeMachineData } from '../../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../../data/prefs';
import { counted, presentSheets, settle } from '../../testing/home';
import { swipeBack } from '../../testing/navigation';


/** Adds a worktree branch to session-3's summaries, as the daemon reports for worktree sessions (D62). */
function withBranch(source: ReturnType<typeof createMockHost>): HostDataSource {
  const branch = (row: HostSessionSummary) => row.id === 'session-3' ? { ...row, branch: 'ui/sidebar-polish' } : row;
  return Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'sessions.list') return source.subscribe(topic, params, handlers, options);
      const list = handlers as Parameters<HostDataSource['subscribe']>[2] & { snapshot?: (rows: HostSessionSummary[], cursor: string) => void; event?: (event: never, cursor: string) => void };
      return source.subscribe('sessions.list', params as never, {
        ...list,
        snapshot: (rows: HostSessionSummary[], cursor: string) => list.snapshot?.(rows.map(branch), cursor),
        event: (event: { kind: string; session?: HostSessionSummary }, cursor: string) => list.event?.((event.kind === 'upsert' ? { ...event, session: branch(event.session!) } : event) as never, cursor),
      } as never, options);
    }) as HostDataSource['subscribe'],
  });
}
async function launch(options: { scenario?: 'demo' | 'stress' | 'empty'; wrap?: (source: ReturnType<typeof createMockHost>) => HostDataSource; call?: (source: ReturnType<typeof createMockHost>) => HostDataSource['call'] } = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: options.scenario ?? 'demo', scheduler });
  const recorded = counted(source, options.call?.(source));
  serveDemo(options.wrap ? options.wrap(Object.assign(Object.create(source), { call: recorded.host.call, subscribe: recorded.host.subscribe })) : recorded.host);
  await render(<App />);
  await settle(scheduler);
  return { scheduler, source, ...recorded };
}
const row = (name: RegExp | string) => screen.getByRole('button', { name: typeof name === 'string' ? new RegExp(`^${name}, `) : name });
const headers = () => screen.queryAllByRole('button', { name: /, \d+ sessions?$/ }).map(header => header.props.accessibilityLabel as string);
async function runId(source: ReturnType<typeof createMockHost>, projectId: string, sessionId: string) {
  return (await source.call('sessions.list', { projectId })).find(item => item.id === sessionId)!.runId!;
}

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// Task 3.2, D21, D62, root D27. Defects: sections out of project order (`projects.list` order, by name on the mock), a dot with the wrong
// label, an idle row holding an empty dot's room, rows that need cold data from the transcript, a reminder dropped from the row, or a
// branch or pin glyph still on it.
test('demo home lists project sections in order, a status per row and each row from its summary alone', async () => {
  const { calls } = await launch({ wrap: withBranch });
  expect(headers()).toEqual(['Pinned, 1 session', 'atlas-api, 3 sessions', 'field-notes, 4 sessions', 'minicode, 2 sessions']);
  const rich = row('Polish the session sidebar');
  expect(rich.props.accessibilityLabel).toBe('Polish the session sidebar, Need approval');
  expect(within(rich).getByLabelText('Needs you')).toBeOnTheScreen();
  expect(within(rich).getByText('Run pnpm check')).toBeOnTheScreen();
  expect(within(rich).getByLabelText('Reminder set')).toBeOnTheScreen();
  expect(within(rich).queryByLabelText('Pinned')).not.toBeOnTheScreen();
  const worktree = row('Review minicode · 3');
  // An idle row says so in its own label and has no dot.
  expect(worktree.props.accessibilityLabel).toBe('Review minicode · 3, Idle');
  expect(within(worktree).queryByLabelText('Idle')).not.toBeOnTheScreen();
  expect(within(worktree).queryByText(/ui\/sidebar-polish/)).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: /, Idle$/ })).toHaveLength(9);
  expect(screen.queryByRole('button', { name: /Review minicode · 9/ })).not.toBeOnTheScreen();
  expect(calls.filter(entry => entry.method === 'reminders.list')).toHaveLength(1);
});

test('Home reloads reminders when returning from another screen', async () => {
  const { source, scheduler, called } = await launch();
  expect(within(row('Polish the session sidebar')).getByLabelText('Reminder set')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  await settle(scheduler);
  await source.call('reminders.clear', { sessionId: 'session-rich' });
  await swipeBack();
  await settle(scheduler);
  expect(within(row('Polish the session sidebar')).queryByLabelText('Reminder set')).not.toBeOnTheScreen();
  expect(called('reminders.list').length).toBeGreaterThan(1);
});

test('a fired reminder notification removes its pending bell without leaving Home', async () => {
  const { source, scheduler } = await launch();
  await source.call('reminders.set', { sessionId: 'session-rich', dueAt: scheduler.now() + 100 });
  await settle(scheduler, 5000);
  expect((await source.call('reminders.list', {})).find(item => item.sessionId === 'session-rich')?.firedAt).toBeDefined();
  expect(within(row('Polish the session sidebar')).queryByLabelText('Reminder set')).not.toBeOnTheScreen();
});

// M9, desktop ReminderNotices. Defects: a fired reminder that never shows on the phone, a Dismiss
// or Open that clears a newer reminder (no expectedDueAt), a Snooze that never reaches the daemon,
// or a banner that outlives its reminder.
test('a fired reminder shows a banner on Home with Open, Snooze and Dismiss', async () => {
  const { source, scheduler, called } = await launch();
  const fire = async () => {
    await source.call('reminders.set', { sessionId: 'session-rich', dueAt: scheduler.now() + 100 });
    await settle(scheduler, 5000);
    return (await source.call('reminders.list', {})).find(item => item.sessionId === 'session-rich')!.dueAt;
  };
  expect(screen.queryByRole('button', { name: /^Open / })).not.toBeOnTheScreen();
  let due = await fire();
  expect(screen.getByRole('button', { name: /^Open / })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Dismiss reminder' }));
  await settle(scheduler);
  expect(called('reminders.clear').at(-1)?.params).toEqual({ sessionId: 'session-rich', expectedDueAt: due });
  expect(screen.queryByRole('button', { name: /^Open / })).not.toBeOnTheScreen();

  await fire();
  await fireEvent.press(screen.getByRole('button', { name: 'Snooze reminder' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: /^In 1 hour/ }));
  await settle(scheduler);
  expect(called('reminders.set').at(-1)?.params).toEqual({ sessionId: 'session-rich', dueAt: expect.any(Number) });
  expect(screen.queryByRole('button', { name: /^Open / })).not.toBeOnTheScreen();
  expect(within(row('Polish the session sidebar')).getByLabelText('Reminder set')).toBeOnTheScreen();

  await source.call('reminders.clear', { sessionId: 'session-rich' });
  due = await fire();
  await fireEvent.press(screen.getByRole('button', { name: /^Open / }));
  await settle(scheduler);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Chat', params: { sessionId: 'session-rich' } });
  expect(called('reminders.clear').at(-1)?.params).toEqual({ sessionId: 'session-rich', expectedDueAt: due });
});

test('a working automation session keeps its automation bolt in Priority view', async () => {
  updatePrefs({ homeView: 'priority' });
  const { source, scheduler } = await launch();
  await source.call('automations.runNow', { id: 'daily-review' });
  await settle(scheduler);
  const started = row('Review recent changes');
  expect(started.props.accessibilityLabel).toMatch(/, Working$/);
  expect(within(started).getByLabelText('Started by an automation')).toBeOnTheScreen();
});

// D09/D62 statuses from summaries only. Defects: a working, failed or finished-unseen row shown as
// idle, or a failed row repeating its error as a "Failed:" line under the title beside its Failed status.
test('rows follow their turns: working, needs you, finished and not opened, and failed by its status alone', async () => {
  const { scheduler, source } = await launch();
  // A new session: the fixtures were opened after their turns, at real timestamps the manual clock never reaches.
  const created = await source.call('sessions.create', { projectId: 'project-atlas', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  const fresh = created.sessionId;
  await source.call('sessions.send', { sessionId: fresh, text: 'Tidy the handlers' });
  await source.call('sessions.send', { sessionId: 'session-5', text: 'fail the build' });
  await settle(scheduler);
  expect(row('Tidy the handlers').props.accessibilityLabel).toMatch(/, Working$/);
  expect(within(row('Tidy the handlers')).getByLabelText('Working')).toBeOnTheScreen();
  await settle(scheduler, 360);
  expect(row('Tidy the handlers').props.accessibilityLabel).toMatch(/, Need approval$/);
  expect(within(row('Tidy the handlers')).getByText('Update src/main.ts')).toBeOnTheScreen();
  for (const [projectId, sessionId] of [['project-atlas', fresh], ['project-notes', 'session-5']]) {
    const run = await runId(source, projectId, sessionId);
    await source.call('sessions.approve', { sessionId, runId: run, requestId: `${run}/approval`, decision: 'allow' });
  }
  await settle(scheduler, 600);
  expect(row('Tidy the handlers').props.accessibilityLabel).toMatch(/, Done$/);
  expect(within(row('Tidy the handlers')).getByLabelText('Finished, not opened')).toBeOnTheScreen();
  const failed = row('Review field-notes · 5');
  expect(failed.props.accessibilityLabel).toMatch(/, Failed$/);
  expect(within(failed).getByLabelText('Failed')).toBeOnTheScreen();
  expect(within(failed).queryByText(/Mock turn failed|Failed:/)).toBeNull();
});

// Prefs homeView, mobile-app D11 (attention from per-project lists), root D27. Defects: the view
// ignores the preference, a session waiting in another project never reaches Needs you or stays
// after it is decided, or the pinned waiting session shows there as well as in Pinned.
test('the Priority view stays flat as a session in any project needs input and is decided', async () => {
  updatePrefs({ homeView: 'priority' });
  const { scheduler, source } = await launch();
  const groups = () => headers().sort();
  expect(groups()).toEqual(['Pinned, 1 session']);
  await source.call('sessions.send', { sessionId: 'session-7', text: 'Review atlas changes' });
  await settle(scheduler, 360);
  expect(row('Review atlas-api · 7').props.accessibilityLabel).toContain('Need approval');
  expect(groups()).toEqual(['Pinned, 1 session']);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(groups()).toEqual(['Pinned, 1 session']);
  expect(screen.getAllByRole('button', { name: /^Review atlas-api · 7,/ })).toHaveLength(1);
  const run = await runId(source, 'project-atlas', 'session-7');
  await source.call('sessions.approve', { sessionId: 'session-7', runId: run, requestId: `${run}/approval`, decision: 'deny' });
  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(groups()).toEqual(['Pinned, 1 session']);
  expect(row('Review atlas-api · 7').props.accessibilityLabel).not.toContain('Needs you');
});

// Owner's reports 2026-10-22 and 2026-11-03: a scout working in another listed project stood beside
// its parent. Defects: its row shows in either list or in its project's own list, or a count includes it.
test.each(['priority', 'projects'] as const)('an agent in another project stays under its parent on the %s list, and in its project when chosen', async homeView => {
  updatePrefs({ homeView });
  const attach = (item: HostSessionSummary) => item.id === 'session-3' ? { ...item, parentSessionId: 'session-7' } : item;
  await launch({ wrap: source => Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'sessions.list') return source.subscribe(topic, params, handlers, options);
      const list = handlers as Parameters<HostDataSource['subscribe']>[2] & { snapshot?: (rows: HostSessionSummary[], cursor: string) => void };
      return source.subscribe('sessions.list', params as never, { ...list, snapshot: (rows: HostSessionSummary[], cursor: string) => list.snapshot?.(rows.map(attach), cursor) } as never, options);
    }) as HostDataSource['subscribe'],
  }) });
  const scout = () => screen.queryByRole('button', { name: /^Review minicode · 3, / });
  expect(screen.getByRole('button', { name: /^Review atlas-api · 7, / })).toBeOnTheScreen();
  expect(scout()).not.toBeOnTheScreen();
  const shown = screen.getAllByRole('button', { name: /, (Idle|Working|Need approval|Failed|Finished|Needs you)/ }).length;
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, Demo' }));
  await presentSheets();
  expect(within(screen.getByRole('radio', { name: 'All projects' })).getByText(String(shown))).toBeOnTheScreen();
  // The demo's minicode rows are its pinned one and one more once `session-3` nests under its parent.
  expect(within(screen.getByRole('radio', { name: 'minicode' })).getByText('2')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'minicode' }));
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(scout()).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Review atlas-api · 4, / })).not.toBeOnTheScreen();
});

// Task 3.2 projects sheet. Defects: a chosen project shows other projects' rows or its own labels.
test.each(['projects', 'priority'] as const)('choosing a project in %s hides redundant project labels and headers', async homeView => {
  updatePrefs({ homeView });
  await launch();
  // One machine: the label leaves its machine out (root D19).
  expect(within(screen.getByRole('button', { name: 'All projects, Demo' })).queryByText('Demo')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, Demo' }));
  await presentSheets();
  expect(screen.getByRole('radio', { name: 'All projects' })).toBeChecked();
  await fireEvent.press(screen.getByRole('radio', { name: 'atlas-api' }));
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.getByRole('button', { name: 'atlas-api, Demo' })).toBeOnTheScreen();
  // Pinned sits above, so the project's rows keep its header (root D27).
  expect(headers().sort()).toEqual(['Pinned, 1 session', 'atlas-api, 3 sessions']);
  expect(screen.getAllByRole('button', { name: /^Review / }).map(item => item.props.accessibilityLabel)).toEqual(['Review atlas-api · 4, Idle', 'Review atlas-api · 7, Idle', 'Review atlas-api · 10, Idle']);
  expect(within(row('Review atlas-api · 4')).queryByText('atlas-api')).not.toBeOnTheScreen();
  expect(within(row('Review atlas-api · 4')).queryByTestId('mascot-rest', { includeHiddenElements: true })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'atlas-api, Demo' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'All projects' }));
  await act(async () => { jest.advanceTimersByTime(16); });
  if (homeView === 'projects') expect(headers()).toContain('atlas-api, 3 sessions');
});

// D21, D43, perf test 6. Defects: a call per keystroke, title hits that wait for the network, or
// message hits never merged into the list.
test('search filters titles on every keystroke and merges message hits from one call after the debounce', async () => {
  const { scheduler, called } = await launch();
  await fireEvent.changeText(screen.getByLabelText('Search'), 'a');
  await fireEvent.changeText(screen.getByLabelText('Search'), 'at');
  await fireEvent.changeText(screen.getByLabelText('Search'), 'atlas');
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(called('sessions.search')).toHaveLength(0);
  expect(screen.getAllByRole('button', { name: /^Review atlas-api/ })).toHaveLength(3);
  expect(screen.queryByRole('button', { name: /Polish the session sidebar/ })).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(200); });
  await settle(scheduler);
  expect(called('sessions.search').map(entry => entry.params)).toEqual([{ query: 'atlas', includeArchived: false }]);

  await fireEvent.changeText(screen.getByLabelText('Search'), 'Pinned work stays at the top');
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.queryAllByRole('button', { name: /^(Review|Polish)/ })).toHaveLength(0);
  expect(screen.queryByTestId('empty-search')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(200); });
  await settle(scheduler);
  expect(called('sessions.search').map(entry => (entry.params as { query: string }).query)).toEqual(['atlas', 'Pinned', 'work', 'stays', 'at', 'the', 'top']);
  expect(row('Polish the session sidebar')).toBeOnTheScreen();

  await fireEvent.changeText(screen.getByLabelText('Search'), 'zzqx nothing');
  await act(async () => { jest.advanceTimersByTime(200); });
  await settle(scheduler);
  expect(within(screen.getByTestId('empty-search')).getByText(/zzqx nothing/)).toBeOnTheScreen();
});

// D43: a late answer for an older query never replaces the newer one's hits. Defect: stale overwrite.
test('a late message search answer for an older query is dropped', async () => {
  const answers: { query: string; resolve: (value: SessionSearchResult) => void }[] = [];
  await launch({ call: source => ((method, params, options) => method === 'sessions.search'
    ? new Promise(resolve => { answers.push({ query: (params as { query: string }).query, resolve: resolve as (value: SessionSearchResult) => void }); })
    : source.call(method, params, options)) as HostDataSource['call'] });
  const hit = (sessionId: string) => ({ hits: [{ kind: 'message' as const, sessionId, cwd: '/Users/demo/code/minicode', harness: 'claude', title: '', preview: 'x', updatedAt: 1 }], truncated: false });
  await fireEvent.changeText(screen.getByLabelText('Search'), 'qqq one');
  await act(async () => { jest.advanceTimersByTime(216); });
  await fireEvent.changeText(screen.getByLabelText('Search'), 'qqq two');
  await act(async () => { jest.advanceTimersByTime(216); });
  expect(answers.map(answer => answer.query)).toEqual(['qqq', 'one', 'qqq', 'two']);
  await act(async () => { answers[2].resolve(hit('session-3')); answers[3].resolve(hit('session-3')); });
  await act(async () => { answers[0].resolve(hit('session-6')); answers[1].resolve(hit('session-6')); });
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(row('Review minicode · 3')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /Review minicode · 6/ })).not.toBeOnTheScreen();
});

// D22. Defects: the Archive action never archives, the row stays after archiving, or Undo does not unarchive.
test('the Archive action archives a row, and Undo brings it back', async () => {
  const { scheduler, called } = await launch();
  await fireEvent(row('Review atlas-api · 4'), 'accessibilityAction', { nativeEvent: { actionName: 'archive' } });
  await settle(scheduler);
  expect(called('sessions.update').map(entry => entry.params)).toEqual([{ projectId: 'project-atlas', sessionId: 'session-4', archived: true }]);
  expect(screen.queryByRole('button', { name: /Review atlas-api · 4/ })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Undo' }));
  await settle(scheduler);
  expect(called('sessions.update').map(entry => entry.params)).toEqual([
    { projectId: 'project-atlas', sessionId: 'session-4', archived: true }, { projectId: 'project-atlas', sessionId: 'session-4', archived: false },
  ]);
  expect(row('Review atlas-api · 4')).toBeOnTheScreen();
});

// D22, D20/D69, mockup menu. Defects: long press without a menu or its tap back, rename without the
// harness prefix, delete without confirmation, or a reminder that never reaches the daemon.
test('long press opens the session menu: rename, remind, pin and delete after confirming', async () => {
  jest.mocked(Haptics.notificationAsync).mockClear();
  const { scheduler, called } = await launch();
  const menu = async (name: string) => {
    await fireEvent(row(name), 'longPress');
    await presentSheets();
  };
  jest.mocked(Haptics.impactAsync).mockClear();
  await menu('Review atlas-api · 7');
  expect(Haptics.impactAsync).toHaveBeenCalledWith(Haptics.ImpactFeedbackStyle.Medium);
  expect(screen.getByRole('header', { name: 'Review atlas-api · 7' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Rename' }));
  await presentSheets();
  await fireEvent.changeText(screen.getByLabelText('Session title'), 'Atlas cleanup');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(called('sessions.update').at(-1)?.params).toEqual({ projectId: 'project-atlas', sessionId: 'session-7', title: 'claude · Atlas cleanup' });
  expect(row('Atlas cleanup')).toBeOnTheScreen();

  await menu('Atlas cleanup');
  jest.setSystemTime(new Date(2026, 8, 13, 23, 59));
  await fireEvent.press(screen.getByRole('button', { name: 'Remind me' }));
  await presentSheets();
  jest.setSystemTime(new Date(2026, 8, 14, 0, 1));
  await fireEvent.press(screen.getByRole('button', { name: 'Tomorrow (09:00)' }));
  await settle(scheduler);
  expect(called('reminders.set').map(call => call.params)).toEqual([{ sessionId: 'session-7', dueAt: new Date(2026, 8, 14, 9).getTime() }]);
  expect(within(row('Atlas cleanup')).getByLabelText('Reminder set')).toBeOnTheScreen();

  await menu('Atlas cleanup');
  await fireEvent.press(screen.getByRole('button', { name: 'Pin' }));
  await settle(scheduler);
  expect(called('pins.set').at(-1)?.params).toEqual({ sessionId: 'session-7', pinned: true });
  expect(screen.getByRole('button', { name: 'Pinned, 2 sessions' })).toBeOnTheScreen();

  await menu('Atlas cleanup');
  await fireEvent.press(screen.getByRole('button', { name: 'Delete' }));
  await presentSheets();
  expect(screen.getByText('“Atlas cleanup” is removed from Demo.')).toBeOnTheScreen();
  expect(called('sessions.delete')).toHaveLength(0);
  expect(Haptics.notificationAsync).not.toHaveBeenCalled();
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
  await presentSheets();
  expect(Haptics.notificationAsync).not.toHaveBeenCalled();
  await menu('Atlas cleanup');
  await fireEvent.press(screen.getByRole('button', { name: 'Delete' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: 'Delete' }));
  await settle(scheduler);
  expect(called('sessions.delete').map(entry => entry.params)).toEqual([{ projectId: 'project-atlas', sessionId: 'session-7' }]);
  expect(screen.queryByRole('button', { name: /Atlas cleanup/ })).not.toBeOnTheScreen();
  expect(Haptics.notificationAsync).toHaveBeenCalledTimes(1);
  expect(Haptics.notificationAsync).toHaveBeenCalledWith(Haptics.NotificationFeedbackType.Success);
});

// Task 3.2 FAB and header buttons. Defect: a button that goes nowhere.
test('the FAB opens New session for the chosen project; Notes and Settings open their pages', async () => {
  await launch();
  jest.mocked(Haptics.impactAsync).mockClear();
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  expect(Haptics.impactAsync).toHaveBeenCalledTimes(1);
  expect(Haptics.impactAsync).toHaveBeenCalledWith(Haptics.ImpactFeedbackStyle.Light);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'NewSession', params: {} });
  expect(screen.getByRole('header', { name: /^What should we work on in / })).toBeOnTheScreen();
  await swipeBack();
  await fireEvent.press(screen.getByRole('button', { name: 'Notes' }));
  expect(navigationRef.getCurrentRoute()?.name).toBe('Notes');
  await swipeBack();
  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  expect(navigationRef.getCurrentRoute()?.name).toBe('Settings');
});

// Task 3.2 empty states, root D21, E35. Defects: with no saved machine Home shows mock data, a blank
// page or the demo; an empty machine shows nothing.
test('with no saved machine Home offers Add a machine; an empty machine says so', async () => {
  serveMachines({});
  const first = await render(<App />);
  expect(await screen.findByRole('header', { name: 'No machine paired' })).toBeOnTheScreen();
  expect(screen.getByText('Scan a pairing code from Minicode on your computer or server.')).toBeOnTheScreen();
  expect(screen.getByTestId('pairing-introduction')).toHaveStyle({ flex: 1, justifyContent: 'center' });
  expect(within(screen.getByTestId('pairing-actions')).getByRole('button', { name: 'Add a machine' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Try the demo' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Add a machine' }));
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Pair', params: { mode: 'add' } });
  await first.unmount();
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'empty', scheduler }));
  await render(<App />);
  await settle(scheduler);
  expect(screen.getByTestId('empty-sessions')).toBeOnTheScreen();
  expect(screen.queryByLabelText('Search')).not.toBeOnTheScreen();
});

// Task 3.2 browse sheet, root D30. Defects: added folders offered again, or a new project whose sessions never appear.
test('Add a project lists folders on the machine, registers one and shows its sessions', async () => {
  const { scheduler, source, called } = await launch();
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, Demo' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: 'Add a project' }));
  await presentSheets();
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Open code' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Open minicode' }));
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Added' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Back' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Open minicode-worktrees' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Select' }));
  await settle(scheduler);
  expect(called('projects.add').map(entry => entry.params)).toEqual([{ cwd: '/Users/demo/code/minicode-worktrees' }]);
  expect(screen.getByRole('button', { name: 'minicode-worktrees, Demo' })).toBeOnTheScreen();
  const project = (await source.call('projects.list', {})).find(item => item.name === 'minicode-worktrees')!;
  const created = await source.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await source.call('sessions.send', { sessionId: created.sessionId, text: 'Start here' });
  await settle(scheduler);
  expect(row('Start here')).toBeOnTheScreen();
});

test('a project list that ends keeps its rows read-only under a banner card, and its Retry resubscribes (Defects: rows emptied or left actionable, the error hidden, drawn inline under the header or worded with the raw end reason, or Retry leaving the list ended)', async () => {
  let end: ((reason: string) => void) | undefined;
  const { scheduler, subscribes } = await launch({ wrap: source => Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'sessions.list' && (params as { projectId: string }).projectId === 'project-atlas' && !end) end = reason => (handlers as { end?: (reason: string) => void }).end?.(reason);
      return source.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
  }) });
  await act(async () => { end!('failed'); });
  await act(async () => { jest.advanceTimersByTime(16); });
  const card = within(screen.getByTestId('banner-card'));
  expect(card.getByText('Can’t load sessions from Demo')).toBeOnTheScreen();
  expect(card.getByText('The machine hit an error.')).toBeOnTheScreen();
  expect(screen.queryByText(/unavailable|failed/)).not.toBeOnTheScreen();
  expect(screen.queryByTestId('error-sessions')).not.toBeOnTheScreen();
  expect(row('Review atlas-api · 4')).toBeOnTheScreen();
  expect(row('Review atlas-api · 4').props.accessibilityActions).toBeUndefined();
  expect(row('Review field-notes · 5').props.accessibilityActions).toHaveLength(2);
  await fireEvent.press(card.getByRole('button', { name: 'Retry' }));
  await settle(scheduler);
  expect(screen.queryByTestId('banner-card')).not.toBeOnTheScreen();
  expect(row('Review atlas-api · 4').props.accessibilityActions).toHaveLength(2);
  expect(subscribes.filter(entry => entry.topic === 'sessions.list')).toHaveLength(4);
});

// D95. Defects: session rows that name their model by default, or that lose their age without it.
test.each(['projects', 'priority'] as const)('Home %s rows leave the model out by default and keep the age', async homeView => {
  updatePrefs({ homeView });
  await launch();
  const target = row('Review atlas-api · 4');
  expect(within(target).queryByText(/Opus/)).not.toBeOnTheScreen();
  expect(within(target).getByText(/^(now|\d+[mhd]|\d+h \d+m|[A-Z][a-z]{2} \d+)$/)).toBeOnTheScreen();
});

// Loading on touch. Defects: a touch that does not start loading its session, or a touch that turns
// into a scroll keeping the session's subscription open.
test('a finger on a row starts loading its session; lifting it without opening lets the session go', async () => {
  const { scheduler, open } = await launch();
  await settle(scheduler);
  const before = open('session');
  const target = row('Review minicode · 3');
  await fireEvent(target, 'pressIn');
  expect(open('session')).toBe(before + 1);
  await fireEvent(target, 'pressOut');
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(open('session')).toBe(before);
});
