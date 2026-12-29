import 'expo';
import '../../app/runtime';
import { type ContextType } from 'react';
import { StyleSheet, Text, type ViewStyle } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { HostDataSource, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { configureHost } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { projectGroupKey } from '@minicode/core';
import type { HostProject, HostSessionSummary } from '@minicode/protocol';
import { disposeSessionIndexes, getSessionIndex, homeItems, type HomeItem, type HomeRow, type SessionIndex } from '../../data/sessionIndex';
import { disposeSessionStore } from '../../data/sessionStore';
import { serveMachines } from '../../testing/machines';
import { MotionProvider } from '../../motion/MotionProvider';
import { AppearanceTheme, ThemeProvider } from '../../theme/ThemeProvider';
import { APPEARANCE_RANGES, DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { SessionList } from './SessionList';
import { rowTitle } from './RowBody';

const M = 'mock-local';

test('only a paused main row announces its scheduled resume', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const [project] = await source.call('projects.list', {});
  const [example] = await source.call('sessions.list', { projectId: project.id });
  const main = { ...example, title: 'Main', status: 'idle' as const, archived: false, needsInput: false, parentSessionId: null };
  const child = { ...main, id: 'child', title: 'Child', parentSessionId: main.id };
  const at = Date.UTC(2026, 11, 3, 14, 20);
  const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };
  const list = (session: HomeRow['session']) => <ThemeProvider><MotionProvider><SessionList
    projects={new Map()} actions={actions} contentStyle={{}}
    items={[session, { ...child, scheduledResumeAt: at }].map(row => ({ kind: 'row', key: row.id, machine: M, session: row, fresh: true }))}
  /></MotionProvider></ThemeProvider>;
  const scheduledSession = { ...main, scheduledResumeAt: at };
  const view = await render(list(scheduledSession));
  const scheduled = screen.getByRole('button', { name: 'Main, Scheduled to resume at reset' });
  expect(within(scheduled).getByTestId('scheduled-pause')).toBeOnTheScreen();
  expect(within(scheduled).getByTestId('row-body')).toHaveStyle({ paddingVertical: 12, paddingLeft: 12, paddingRight: 12 });
  await fireEvent.press(scheduled);
  expect(actions.open).toHaveBeenCalledWith(scheduledSession, M);
  expect(within(screen.getByRole('button', { name: /^Child,/ })).queryByTestId('scheduled-pause')).not.toBeOnTheScreen();
  await view.rerender(list(main));
  expect(screen.queryByTestId('scheduled-pause')).not.toBeOnTheScreen();
  await view.rerender(list({ ...main, scheduledResumeAt: at, status: 'running' }));
  expect(within(screen.getByRole('button', { name: /^Main, Working/ })).getByTestId('working-dot')).toBeOnTheScreen();
});

test('a scheduled parent keeps the child question visible and announces both states', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const [project] = await source.call('projects.list', {});
  const [example] = await source.call('sessions.list', { projectId: project.id });
  const session = { ...example, title: 'Main', status: 'idle' as const, archived: false, needsInput: false, parentSessionId: null, scheduledResumeAt: Date.UTC(2026, 11, 3, 14, 20) };
  const waiting = 'Researcher › Asker · Format';
  const items: HomeItem[] = [{ kind: 'row', key: session.id, machine: M, session, fresh: true, status: 'needs', waiting }];
  const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };
  await render(<ThemeProvider><MotionProvider><SessionList projects={new Map()} actions={actions} contentStyle={{}} items={items} /></MotionProvider></ThemeProvider>);
  const row = screen.getByRole('button', { name: /^Main,/ });
  expect(within(row).getByTestId('scheduled-pause')).toBeOnTheScreen();
  expect(within(row).getByText(waiting)).toBeOnTheScreen();
  expect(row).toHaveAccessibleName(`Main, Scheduled to resume at reset, Needs you, ${waiting}`);
});

// A touch ending during a drag or deceleration must not release held positions; emptying the list must release them.
test('interaction hold spans touch, drag and momentum and resets for an empty list', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const project = (await source.call('projects.list', {}))[0];
  const session = (await source.call('sessions.list', { projectId: project.id }))[0];
  const change = jest.fn();
  const props = { projects: new Map(), contentStyle: {}, testID: 'held-list',
    onInteractionChange: change, actions: { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) } };
  const items: HomeItem[] = [{ kind: 'row', key: session.id, machine: M, session, fresh: true }];
  const view = await render(<ThemeProvider><MotionProvider><SessionList {...props} items={items} /></MotionProvider></ThemeProvider>);
  await fireEvent(screen.getByTestId('held-list'), 'touchStart');
  expect(change).toHaveBeenLastCalledWith(true);
  await fireEvent(screen.getByTestId('held-list-scroll'), 'scrollBeginDrag');
  await fireEvent(screen.getByTestId('held-list'), 'touchEnd');
  expect(change).toHaveBeenLastCalledWith(true);
  await fireEvent(screen.getByTestId('held-list-scroll'), 'scrollEndDrag', { nativeEvent: { velocity: { x: 0, y: 1 } } });
  expect(change).toHaveBeenLastCalledWith(true);
  await fireEvent(screen.getByTestId('held-list-scroll'), 'momentumScrollEnd');
  expect(change).toHaveBeenLastCalledWith(false);
  await fireEvent(screen.getByTestId('held-list'), 'touchStart');
  await fireEvent(screen.getByTestId('held-list'), 'touchCancel');
  expect(change).toHaveBeenLastCalledWith(false);
  await fireEvent(screen.getByTestId('held-list'), 'touchStart');
  await view.rerender(<ThemeProvider><MotionProvider><SessionList {...props} items={[]} /></MotionProvider></ThemeProvider>);
  expect(change).toHaveBeenLastCalledWith(false);
});


test.each([false, true])('shared list preserves row actions and section semantics with archived=%s', async archived => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const projects = await source.call('projects.list', {});
  const project = projects[0];
  const session = (await source.call('sessions.list', { projectId: project.id })).find(item => !item.attention && !item.archived && item.latestTurn)!;
  const items: HomeItem[] = [
    { kind: 'header', key: project.id, group: projectGroupKey(M, project.id), machine: M, projectId: project.id, title: project.name, counts: { total: 1, needs: 0, working: 0, done: 0 }, collapsed: false },
    { kind: 'row', key: `${project.id}:${session.id}`, machine: M, session, fresh: true },
  ];
  const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };
  const toggle = jest.fn();
  const props = { projects: new Map(projects.map(item => [projectGroupKey(M, item.id), item])), actions, archived, onToggle: toggle, contentStyle: {} };
  const view = await render(<ThemeProvider><MotionProvider><SessionList {...props} items={items} /></MotionProvider></ThemeProvider>);
  const row = screen.getByRole('button', { name: new RegExp(`^${session.title}`) });
  expect(row.props.accessibilityActions.map((action: { name: string }) => action.name)).toEqual(archived ? ['menu'] : ['archive', 'menu']);
  await fireEvent.press(row);
  await fireEvent(row, 'longPress');
  expect(actions.open).toHaveBeenCalledWith(session, M);
  expect(actions.menu).toHaveBeenCalledWith(session, M);
  if (archived) {
    expect(screen.getByRole('header', { name: project.name })).toBeOnTheScreen();
    expect(screen.queryByText('1')).not.toBeOnTheScreen();
    expect(within(row).queryByLabelText('Idle')).not.toBeOnTheScreen();
  } else {
    await fireEvent.press(screen.getByRole('button', { name: `${project.name}, 1 session` }));
    expect(toggle).toHaveBeenCalledWith(projectGroupKey(M, project.id));
    await fireEvent(row, 'accessibilityAction', { nativeEvent: { actionName: 'archive' } });
    expect(actions.archive).toHaveBeenCalledWith(session, M);
  }
  await view.rerender(<ThemeProvider><MotionProvider><SessionList {...props} items={[]} empty={<Text>Nothing in this filtered list</Text>} /></MotionProvider></ThemeProvider>);
  expect(screen.getByText('Nothing in this filtered list')).toBeOnTheScreen();
  expect(screen.queryByText(session.title)).not.toBeOnTheScreen();
});

// Root D27. Defects: a branch or a project name on any row, pinned or not, or a request still prefixed.
test('no row renders a branch', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const project = (await source.call('projects.list', {})).find(item => item.id === 'project-minicode')!;
  const sessions = await source.call('sessions.list', { projectId: project.id });
  const idle = sessions.find(item => !item.attention && !item.archived && item.latestTurn)!;
  const waiting = sessions.find(item => item.attention?.kind === 'approval')!;
  const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };
  const items: HomeItem[] = [
    { kind: 'row', key: 'branch', machine: M, session: { ...idle, id: 'branch', title: 'Branch work', branch: 'topic/scope' }, fresh: true },
    { kind: 'row', key: waiting.id, machine: M, session: { ...waiting, branch: 'topic/waiting' }, fresh: true },
    { kind: 'row', key: 'pinned', machine: M, session: { ...idle, id: 'pinned', title: 'Pinned work', branch: 'topic/pinned', pinned: true }, fresh: true },
  ];
  const props = { projects: new Map([[projectGroupKey(M, project.id), project]]), actions, contentStyle: {} };
  await render(<ThemeProvider><MotionProvider><SessionList {...props} items={items} /></MotionProvider></ThemeProvider>);
  expect(screen.queryByText(/topic\//)).not.toBeOnTheScreen();
  expect(within(screen.getByRole('button', { name: new RegExp(`^${rowTitle(waiting)},`) })).getByText('Run pnpm check')).toHaveStyle({ fontSize: 13 });
  expect(within(screen.getByRole('button', { name: /^Pinned work,/ })).queryByText(project.name)).not.toBeOnTheScreen();
  expect(within(screen.getByRole('button', { name: /^Branch work,/ })).queryByText(project.name)).not.toBeOnTheScreen();
  const body = within(screen.getByRole('button', { name: /^Branch work,/ })).getByTestId('row-body');
  expect(body).toHaveStyle({ paddingVertical: 12, paddingLeft: 12, paddingRight: 12, flexDirection: 'row' });
  expect(StyleSheet.flatten(body.props.style).minHeight).toBeUndefined();
});

// Owner, 2026-10-21: a row's status reads as on the desktop's list, and VoiceOver reads what it
// shows. Defects: a status shown beside the time, a parent that names its own turn while its agents
// run, a background wait on a line of its own, a request, failure, finished turn or draft that keeps
// the time, a draft without the desktop's dashed mark, or a row label that names another status than
// the row shows.
test('a row with a status shows it in place of its time, worded as on the desktop', async () => {
  jest.useFakeTimers({ now: 10_000_000 });
  try {
    const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
    configureHost(source);
    const project = (await source.call('projects.list', {})).find(item => item.id === 'project-minicode')!;
    const found = (await source.call('sessions.list', { projectId: project.id })).find(item => !item.attention && !item.archived && item.latestTurn)!;
    const ago = Date.now() - 4 * 60_000;
    const base = { ...found, status: 'idle' as const, needsInput: false, updatedAt: ago, seenAt: ago, latestTurn: { runId: 'run', state: 'settled' as const } };
    const running = { status: 'running' as const, updatedAt: Date.now(), latestTurn: { runId: 'run', state: 'running' as const, dispatchedAt: ago } };
    const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };
    const cases: [string, Partial<HomeRow['session']>, Partial<HomeRow>, string | undefined][] = [
      ['idle', {}, {}, undefined],
      ['its own turn', running, {}, 'Working'],
      ['its agents', running, { status: 'working', agentsRunning: 3 }, '3 working'],
      ["the harness's and its agents", { ...running, runningSubagents: 2 }, { status: 'working', agentsRunning: 2 }, '4 working'],
      ["the harness's agents only", { runningSubagents: 2 }, {}, '2 working'],
      ["an idle parent's agents", {}, { status: 'working', agentsRunning: 2 }, '2 working'],
      ['agents under a parent in its Undo window', { sending: true }, { status: 'working', agentsRunning: 2 }, '2 working'],
      ["the harness's agents under a parent in its Undo window", { sending: true, runningSubagents: 2 }, {}, '2 working'],
      ['background commands', { backgroundTasks: 2 }, {}, 'Background'],
      ['background agents', { backgroundTasks: 2, backgroundAgents: 1 }, {}, 'Working'],
      ['an agent in the background', {}, { status: 'background' }, 'Background'],
      ['background-only agents', {}, { status: 'background', agentsRunning: 2 }, '2 background'],
      ['a request', { needsInput: true, attention: { kind: 'approval', title: 'Run deploy' } }, {}, 'Need approval'],
      ['an agent with a request', running, { status: 'needs', agentsRunning: 1, waiting: 'Docs updater · Update README.md' }, 'Need approval'],
      ['a failure', { latestTurn: { runId: 'run', state: 'failed', error: 'Build broke' } }, {}, 'Failed'],
      ['a finished turn', { seenAt: 0 }, {}, 'Done'],
      ['a draft', { draft: true }, {}, 'Draft'],
    ];
    for (const [name, fields, item, label] of cases) {
      const session = { ...base, ...fields };
      const view = await render(<ThemeProvider><MotionProvider><SessionList projects={new Map()} actions={actions} contentStyle={{}}
        items={[{ kind: 'row', key: session.id, machine: M, session, fresh: true, ...item }]} /></MotionProvider></ThemeProvider>);
      const row = screen.getByRole('button', { name: new RegExp(`^${rowTitle(session)}`) });
      expect([name, row.props.accessibilityLabel]).toEqual([name, `${rowTitle(session)}, ${label ?? 'Idle'}`]);
      if (label) expect([name, within(row).getByText(label)]).toEqual([name, expect.anything()]);
      expect([name, within(row).queryByText(/^(4m|now)$/)]).toEqual([name, label ? null : expect.anything()]);
      expect([name, within(row).queryByText(/background/i)]).toEqual([name, label?.toLowerCase().includes('background') ? expect.anything() : null]);
      expect([name, within(row).queryByTestId('draft-mark')]).toEqual([name, label === 'Draft' ? expect.anything() : null]);
      await view.unmount();
    }
  } finally { jest.useRealTimers(); }
});

test('SessionIndex through SessionList preserves Failed and Sending on a parent with an idle background-command child', async () => {
  jest.useFakeTimers({ now: 10_000_000 });
  try {
    const scheduler = createManualScheduler();
    const source = createMockHost({ scenario: 'empty', scheduler });
    scheduler.advance(0);
    let projects!: SubscriptionHandlers<'projects'>;
    const lists = new Map<string, SubscriptionHandlers<'sessions.list'>>();
    const served: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
      subscribe: ((topic, params, handlers, options) => {
        if (topic === 'projects') projects = handlers as SubscriptionHandlers<'projects'>;
        else if (topic === 'sessions.list') {
          lists.set((params as TopicParams<'sessions.list'>).projectId, handlers as SubscriptionHandlers<'sessions.list'>);
          return { close() {}, restart() {}, input() {} };
        } else return source.subscribe(topic, params, handlers, options);
        return { close() {}, restart() {}, input() {} };
      }) as HostDataSource['subscribe'],
    });
    serveMachines({ [M]: served });
    const index = getSessionIndex(M);
    const project: HostProject = { id: 'p1', name: 'minicode', cwd: '/repo' };
    const summary = (id: string, extra: Partial<HostSessionSummary> = {}): HostSessionSummary => ({
      id, projectId: project.id, title: id, cwd: project.cwd, harness: 'claude', model: 'claude:opus-5-5',
      runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1,
      latestTurn: { runId: id, state: 'settled' }, ...extra,
    });
    const child = summary('bg-child', { title: 'Background worker', parentSessionId: 'parent', createdAt: 2, backgroundTasks: 1 });
    const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };

    projects.snapshot([project], 'p');
    lists.get(project.id)!.snapshot([
      summary('parent', { title: 'Failed parent', latestTurn: { runId: 'r-fail', state: 'failed', error: 'Build broke' } }),
      child,
    ], 'c1');
    jest.advanceTimersByTime(16);
    const view = await render(<ThemeProvider><MotionProvider><SessionList projects={new Map([[`${M}\n${project.id}`, project]])} actions={actions} contentStyle={{}}
      items={index.selectHomeItems('projects', new Set(), '')} /></MotionProvider></ThemeProvider>);
    const failedRow = screen.getByRole('button', { name: 'Failed parent, Failed' });
    expect(within(failedRow).getByText('Failed')).toBeOnTheScreen();

    lists.get(project.id)!.snapshot([
      summary('parent', { revision: 2, title: 'Sending parent', sending: true }),
      child,
    ], 'c2');
    jest.advanceTimersByTime(16);
    await view.rerender(<ThemeProvider><MotionProvider><SessionList projects={new Map([[`${M}\n${project.id}`, project]])} actions={actions} contentStyle={{}}
      items={index.selectHomeItems('projects', new Set(), '')} /></MotionProvider></ThemeProvider>);
    const sendingRow = screen.getByRole('button', { name: 'Sending parent, Sending' });
    expect(within(sendingRow).getByText('Sending')).toBeOnTheScreen();
    await view.unmount();
  } finally {
    disposeSessionIndexes();
    disposeSessionStore();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

// Defect: Pinned cannot fold or adds a visible count to the priority list.
test('the Pinned header folds and has no visible count', async () => {
  const toggle = jest.fn();
  const items: HomeItem[] = [{ kind: 'header', key: 'header:pinned', group: 'pinned', title: 'Pinned', pinned: true, counts: { total: 12, needs: 3, working: 4, done: 2 }, collapsed: false }];
  const view = await render(<ThemeProvider><MotionProvider><SessionList projects={new Map()} actions={{ open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) }}
    onToggle={toggle} contentStyle={{}} items={items} /></MotionProvider></ThemeProvider>);
  const button = screen.getByRole('button', { name: 'Pinned, 12 sessions' });
  expect(within(button).queryByText(/\d/)).not.toBeOnTheScreen();
  expect(button.props.accessibilityState).toMatchObject({ expanded: true });
  await fireEvent.press(button);
  expect(toggle).toHaveBeenLastCalledWith('pinned');
  await view.rerender(<ThemeProvider><MotionProvider><SessionList projects={new Map()} actions={{ open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) }}
    onToggle={toggle} contentStyle={{}} items={[{ ...items[0], collapsed: true } as HomeItem]} /></MotionProvider></ThemeProvider>);
  expect(screen.getByRole('button', { name: 'Pinned, 12 sessions' }).props.accessibilityState).toMatchObject({ expanded: false });
});

test('one continuous Pinned background ends before the first ordinary session and follows Home grouping', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const [project] = await source.call('projects.list', {});
  const [example] = await source.call('sessions.list', { projectId: project.id });
  const rows: HomeRow[] = ['Redesign Zero pages', 'Recordly features', 'Orchestration delegation', 'Ordinary work'].map((title, index) => {
    const key = String(index);
    const pinned = title !== 'Ordinary work';
    const session = { ...example, id: key, title, pinned, status: 'idle' as const, archived: false };
    return { kind: 'row', key, machine: M, session, fresh: true, status: pinned ? 'idle' : 'working' };
  });
  const actions = { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) };
  const renderList = ({ visibleRows = rows, collapsed = false, query = '', appearance = DEFAULT_APPEARANCE } = {}) => {
    const index = { machineKey: M, getProjects: () => [project], getFlatRows: () => visibleRows } as unknown as SessionIndex;
    const items = homeItems([index], { archived: false, view: 'priority', collapsed: new Set(collapsed ? ['pinned'] : []), query });
    return <AppearanceTheme appearance={appearance}><MotionProvider>
      <SessionList items={items} projects={new Map()} actions={actions} contentStyle={{}} />
    </MotionProvider></AppearanceTheme>;
  };
  const background = (name: RegExp): ViewStyle => {
    for (let node: ReturnType<typeof screen.getByRole> | null = screen.getByRole('button', { name }); node; node = node.parent) {
      const style = StyleSheet.flatten<ViewStyle>(node.props.style);
      if (style?.backgroundColor && style.backgroundColor !== 'transparent') return style;
    }
    return {};
  };
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const view = await render(renderList());
  expect(background(/^Pinned,/)).toMatchObject({ backgroundColor: theme.surfaceSheet, borderTopLeftRadius: expect.any(Number), borderTopRightRadius: expect.any(Number) });
  expect(background(/^Redesign Zero pages,/)).toMatchObject({ backgroundColor: theme.surfaceSheet });
  expect(background(/^Recordly features,/)).toMatchObject({ backgroundColor: theme.surfaceSheet });
  expect(background(/^Recordly features,/).borderRadius ?? 0).toBe(0);
  expect(background(/^Recordly features,/).borderBottomLeftRadius ?? 0).toBe(0);
  expect(background(/^Recordly features,/).marginBottom ?? 0).toBe(0);
  expect(background(/^Orchestration delegation,/)).toMatchObject({ backgroundColor: theme.surfaceSheet, borderBottomLeftRadius: expect.any(Number), borderBottomRightRadius: expect.any(Number) });
  expect(background(/^Orchestration delegation,/).marginBottom).toBeGreaterThan(0);
  expect(background(/^Ordinary work,/).backgroundColor).not.toBe(theme.surfaceSheet);
  await fireEvent.press(screen.getByRole('button', { name: /^Redesign Zero pages,/ }));
  expect(actions.open).toHaveBeenCalledWith(rows[0].session, M);

  await view.rerender(renderList({ visibleRows: [rows[0], rows[1], { ...rows[2], status: 'working' }, rows[3]] }));
  expect(background(/^Orchestration delegation,/).borderBottomLeftRadius ?? 0).toBe(0);
  expect(background(/^Recordly features,/).borderBottomLeftRadius).toBeGreaterThan(0);

  const appearance = { ...DEFAULT_APPEARANCE, lightness: APPEARANCE_RANGES.lightness.max };
  const lighter = deriveTheme(appearance);
  await view.rerender(renderList({ visibleRows: [rows[0], rows[3]], appearance }));
  expect(background(/^Pinned,/).backgroundColor).toBe(lighter.surfaceSheet);
  expect(background(/^Redesign Zero pages,/)).toMatchObject({ backgroundColor: lighter.surfaceSheet, borderBottomLeftRadius: expect.any(Number), borderBottomRightRadius: expect.any(Number) });
  expect(background(/^Ordinary work,/).backgroundColor).not.toBe(lighter.surfaceSheet);

  await view.rerender(renderList({ collapsed: true }));
  expect(background(/^Pinned,/)).toMatchObject({ backgroundColor: theme.surfaceSheet, borderBottomLeftRadius: expect.any(Number), borderBottomRightRadius: expect.any(Number) });
  expect(screen.queryByRole('button', { name: /^Redesign Zero pages,/ })).not.toBeOnTheScreen();
  expect(background(/^Ordinary work,/).backgroundColor).not.toBe(theme.surfaceSheet);

  await view.rerender(renderList({ query: 'Redesign Zero' }));
  expect(screen.queryByRole('button', { name: /^Pinned,/ })).not.toBeOnTheScreen();
  expect(background(/^Redesign Zero pages,/).backgroundColor).not.toBe(theme.surfaceSheet);
});

// Owner ruling 2026-10-23 (backend D278). Defects: a row whose turn ended over background commands
// reads Working, idle or finished, or its mark matches a working row's.
test('an idle row with only background commands is background, with its own mark', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const projects = await source.call('projects.list', {});
  const project = projects[0];
  const found = (await source.call('sessions.list', { projectId: project.id })).find(item => !item.attention && !item.archived && item.latestTurn)!;
  const session = { ...found, status: 'idle' as const, needsInput: false };
  const row = (backgroundTasks: number): HomeItem => ({ kind: 'row', key: `${project.id}:${session.id}`, machine: M, session: { ...session, backgroundTasks }, fresh: true });
  const items = [row(2)];
  const props = { projects: new Map(projects.map(item => [projectGroupKey(M, item.id), item])), actions: { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) }, archived: false, onToggle: jest.fn(), contentStyle: {} };
  const view = await render(<ThemeProvider><MotionProvider><SessionList {...props} items={items} /></MotionProvider></ThemeProvider>);
  const button = () => screen.getByRole('button', { name: new RegExp(`^${session.title}`) });
  expect(within(button()).getByLabelText('Background')).toBeOnTheScreen();
  expect(within(button()).getAllByText('Background').length).toBeGreaterThan(0);
  expect(within(button()).getByTestId('background-dot')).toBeOnTheScreen();
  expect(within(button()).queryByTestId('working-dot')).not.toBeOnTheScreen();
  await view.rerender(<ThemeProvider><MotionProvider><SessionList {...props} items={[row(0)]} /></MotionProvider></ThemeProvider>);
  expect(within(button()).queryByText(/Background/)).not.toBeOnTheScreen();
  expect(within(button()).queryByLabelText('Background')).not.toBeOnTheScreen();
});

// Plan D14. Defect: a session in a folder the user never added lists right under the last project's
// rows, or under its collapsed header, so it reads as that project's.
test('a folder the user never added precedes the project headers without one, beside a collapsed one', async () => {
  const source = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  configureHost(source);
  const shop = await source.call('projects.add', { cwd: '/work/shop' });
  const work = await source.call('projects.open', { cwd: '/tmp/agent-work' });
  const start = (projectId: string, text: string) => source.call('sessions.create', { projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', initialMessage: { text } });
  const cart = (await start(shop.id, 'Ship the cart')).sessionId;
  const build = (await start(work.id, 'Build it')).sessionId;
  const projects = await source.call('projects.list', {});
  const summaries = [...await source.call('sessions.list', { projectId: shop.id }), ...await source.call('sessions.list', { projectId: work.id })];
  const index = {
    machineKey: M, getProjects: () => projects,
    getRowItems: (archived: boolean) => archived ? [] : summaries.map(session => ({ kind: 'row' as const, key: session.id, machine: M, session, fresh: false })),
  } as unknown as SessionIndex;
  const shopGroup = projectGroupKey(M, shop.id);
  const items = homeItems([index], { archived: false, view: 'projects', collapsed: new Set([shopGroup]), query: '' });
  expect(items.map(item => item.kind === 'header' ? `header:${item.projectId}:${item.counts.total}` : item.session.id))
    .toEqual([build, `header:${shop.id}:1`]);
  expect(items.some(item => item.kind === 'row' && item.session.id === cart)).toBe(false);
  await render(<ThemeProvider><MotionProvider><SessionList items={items} projects={new Map(projects.map(item => [projectGroupKey(M, item.id), item]))}
    actions={{ open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) }} contentStyle={{}} /></MotionProvider></ThemeProvider>);
  expect(screen.getByRole('button', { name: /^Build it/ })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^agent-work, \d+ sessions?$/ })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'shop, 1 session' })).toBeOnTheScreen();
});

// Owner report 2026-10-29: collapsing a project left a blank gap above Home's list. Fabric flattens
// FlashList 2.0.2's zero-size ScrollAnchor, so iOS's maintainVisibleContentPosition anchors on a
// recycled cell and moves the offset by that cell's jump, past the top. Defect: the list still asks
// iOS to hold a visible row in place, or shifts its own anchor when a group above folds.
test('folding a group above the visible rows leaves the scroll offset to the list', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const session = (await source.call('sessions.list', { projectId: (await source.call('projects.list', {}))[0].id }))[0];
  const group = (name: string, collapsed: boolean): HomeItem[] => [
    { kind: 'header', key: `h-${name}`, group: projectGroupKey(M, name), machine: M, projectId: name, title: name, counts: { total: 8, needs: 0, working: 0, done: 0 }, collapsed },
    ...(collapsed ? [] : Array.from({ length: 8 }, (_, index) => ({ kind: 'row' as const, key: `${name}-${index}`, machine: M, session: { ...session, id: `${name}-${index}` }, fresh: true }))),
  ];
  const props = { projects: new Map(), contentStyle: {}, testID: 'list', onToggle: jest.fn(),
    actions: { open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) } };
  const view = await render(<ThemeProvider><MotionProvider><SessionList {...props} items={[...group('A', false), ...group('B', false)]} /></MotionProvider></ThemeProvider>);
  const scroll = screen.getByTestId('list-scroll');
  expect(scroll.props.maintainVisibleContentPosition).toBeUndefined();
  // The mocked rows are 100 high: at 950 the first visible row is B's first, below A's eight rows.
  await fireEvent.scroll(scroll, { nativeEvent: { contentOffset: { x: 0, y: 950 }, contentSize: { width: 400, height: 1800 }, layoutMeasurement: { width: 400, height: 900 } } });
  await act(() => new Promise(resolve => setTimeout(resolve, 150)));
  await view.rerender(<ThemeProvider><MotionProvider><SessionList {...props} items={[...group('A', true), ...group('B', false)]} /></MotionProvider></ThemeProvider>);
  expect(screen.getByTestId('list-scroll').props.maintainVisibleContentPosition).toBeUndefined();
  // FlashList's own anchor, a zero-height View it would shift by the fold, is absent or where it started.
  const anchors: unknown[] = [];
  const walk = (node: unknown): void => {
    if (Array.isArray(node)) { node.forEach(walk); return; }
    if (!node || typeof node !== 'object' || !('props' in node)) return;
    const style = StyleSheet.flatten((node as { props: { style?: object } }).props.style) as { position?: string; height?: number; top?: number } | undefined;
    if (style?.position === 'absolute' && style.height === 0) anchors.push(style.top);
    walk((node as { children?: unknown }).children);
  };
  walk(screen.toJSON());
  expect(anchors.filter(top => top !== 1_000_000)).toEqual([]);
});

test("a project header dims its name like the desktop rail and counts its unseen Done sessions in a green badge", async () => {
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const projects = await source.call('projects.list', {});
  const project = projects[0];
  const session = (await source.call('sessions.list', { projectId: project.id })).find(item => !item.attention && !item.archived && item.latestTurn)!;
  const items: HomeItem[] = [
    { kind: 'header', key: 'header:pinned', group: 'pinned', title: 'Pinned', pinned: true, counts: { total: 1, needs: 0, working: 0, done: 0 }, collapsed: true },
    { kind: 'header', key: project.id, group: projectGroupKey(M, project.id), machine: M, projectId: project.id, title: project.name, counts: { total: 6, needs: 1, working: 2, done: 3 }, collapsed: false },
    { kind: 'row', key: `${project.id}:${session.id}`, machine: M, session, fresh: true },
  ];
  await render(<ThemeProvider><MotionProvider><SessionList projects={new Map(projects.map(item => [projectGroupKey(M, item.id), item]))} actions={{ open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) }}
    contentStyle={{}} items={items} /></MotionProvider></ThemeProvider>);
  const header = screen.getByRole('button', { name: `${project.name}, 6 sessions` });
  expect(within(header).getByText(project.name)).toHaveStyle({ color: theme.textTertiary });
  expect(within(screen.getByRole('button', { name: 'Pinned, 1 session' })).getByText('Pinned')).toHaveStyle({ color: theme.text });
  expect(within(screen.getByRole('button', { name: new RegExp(`^${rowTitle(session)}`) })).getByText(rowTitle(session))).toHaveStyle({ color: theme.text });
  expect(within(header).getByText('1')).toHaveStyle({ backgroundColor: theme.needs });
  expect(within(header).getByText('2')).toHaveStyle({ backgroundColor: theme.working });
  expect(within(header).getByText('3')).toHaveStyle({ backgroundColor: theme.done });
  const working = StyleSheet.flatten(within(header).getByText('2').props.style), done = StyleSheet.flatten(within(header).getByText('3').props.style);
  expect({ ...done, backgroundColor: undefined }).toEqual({ ...working, backgroundColor: undefined });
});

test("a project header's Done count is its unseen finished rows only", async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const projects = await source.call('projects.list', {});
  const project = projects[0];
  const found = (await source.call('sessions.list', { projectId: project.id })).find(item => !item.archived)!;
  const settled = { ...found, projectId: project.id, pinned: false, status: 'idle' as const, needsInput: false, attention: null, backgroundTasks: 0, backgroundAgents: 0, sending: false, updatedAt: 2_000, latestTurn: { runId: 'run', state: 'settled' as const } };
  const summaries = [
    { ...settled, id: 'unseen-1', seenAt: 1_000 },
    { ...settled, id: 'unseen-2', seenAt: 0 },
    { ...settled, id: 'seen', seenAt: 3_000 },
    { ...settled, id: 'working', status: 'running' as const, latestTurn: { runId: 'run', state: 'running' as const } },
    { ...settled, id: 'failed', seenAt: 0, latestTurn: { runId: 'run', state: 'failed' as const } },
    { ...settled, id: 'waiting', needsInput: true, attention: { kind: 'approval' as const, title: 'Run it' } },
  ];
  const index = {
    machineKey: M, getProjects: () => projects,
    getRowItems: (archived: boolean) => archived ? [] : summaries.map(session => ({ kind: 'row' as const, key: session.id, machine: M, session, fresh: true })),
  } as unknown as SessionIndex;
  const header = homeItems([index], { archived: false, view: 'projects', collapsed: new Set(), query: '' }).find(item => item.kind === 'header');
  expect(header?.kind === 'header' && header.counts).toEqual({ total: 6, needs: 2, working: 1, done: 2 });
});

test('navigation blur releases a held touch interaction when the screen freezes without touchEnd', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const project = (await source.call('projects.list', {}))[0]!;
  const session = (await source.call('sessions.list', { projectId: project.id }))[0]!;
  const change = jest.fn();
  const listeners = new Map<string, Set<() => void>>();
  const navigation = {
    isFocused: () => true,
    addListener: (event: string, listener: () => void) => {
      const set = listeners.get(event) ?? new Set();
      set.add(listener);
      listeners.set(event, set);
      return () => { set.delete(listener); };
    },
  };
  const items: HomeItem[] = [{ kind: 'row', key: session.id, machine: M, session, fresh: true }];
  await render(<NavigationContext.Provider value={navigation as unknown as ContextType<typeof NavigationContext>}>
    <ThemeProvider><MotionProvider><SessionList projects={new Map()} contentStyle={{}} testID="held-blur-list"
      onInteractionChange={change} actions={{ open: jest.fn(), menu: jest.fn(), archive: jest.fn(async () => true) }} items={items} /></MotionProvider></ThemeProvider>
  </NavigationContext.Provider>);
  await fireEvent(screen.getByTestId('held-blur-list'), 'touchStart');
  expect(change).toHaveBeenLastCalledWith(true);
  await act(async () => { for (const listener of [...listeners.get('blur') ?? []]) listener(); });
  expect(change).toHaveBeenLastCalledWith(false);
});
