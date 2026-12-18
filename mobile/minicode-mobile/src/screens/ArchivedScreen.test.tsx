import 'expo';
import '../app/runtime';
import { useEffect } from 'react';
import { ScrollView } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostProject, HostSessionSummary } from '@minicode/protocol';
import { controlledConnection, serveDemo } from '../testing/machines';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { SHEETS } from '../sheets/registry';
import type { SessionMenuAction } from '../sheets/SessionSheets';
import { closeSheet, type SheetContentProps, type SheetKind, type SheetResult } from '../sheets/sheetContext';

// The preference files are reset with the fake file system; start each test from their defaults.
beforeEach(() => { loadPrefsSync(); });
afterEach(() => disposeMachineData());

type Call = { method: string; params: unknown; env?: string };
/** The demo daemon with its fixture archive emptied, so each test archives exactly what it lists. */
async function setup(scenario: 'demo' | 'agents' = 'demo') {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler });
  for (const project of await source.call('projects.list', {})) {
    for (const row of await source.call('sessions.list', { projectId: project.id })) {
      if (row.archived) await source.call('sessions.update', { projectId: project.id, sessionId: row.id, archived: false });
    }
  }
  scheduler.advance(10);
  const calls: Call[] = [];
  const recorded: HostDataSource = { ...source, call: (method, params, options) => { calls.push({ method, params, env: options?.env }); return source.call(method, params, options); } };
  Object.defineProperty(recorded, 'status', { get: () => source.status });
  Object.defineProperty(recorded, 'outbox', { get: () => source.outbox });
  serveDemo(recorded);
  return { source, scheduler, calls };
}
type Setup = Awaited<ReturnType<typeof setup>>;

/** A session with a turn, archived. Sessions without a turn never show on home or here (D62). */
async function archive({ source, scheduler }: Setup, projectId: string, text: string): Promise<string> {
  const { sessionId } = await source.call('sessions.create', { projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await source.call('sessions.send', { sessionId, text });
  scheduler.advance(360);
  await source.call('sessions.update', { projectId, sessionId, archived: true, stopWorking: true });
  scheduler.advance(10);
  return sessionId;
}
async function settle({ scheduler }: Setup) {
  // The index batches its notifications on animation frames, which the test renderer runs as timeouts.
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
}
/** Runs `gesture`, then lets a sheet open, answer and close and what the answer starts finish: macrotask turns, not time. */
async function afterGesture(world: Setup, gesture: () => unknown) {
  await act(async () => { gesture(); });
  for (let turn = 0; turn < 24; turn++) await act(async () => { world.scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); });
}
async function openArchived(world: Setup) {
  await act(async () => { (navigationRef.navigate as (name: string) => void)('Archived'); });
  await settle(world);
}
const rowNames = () => screen.getAllByRole('button').map(node => node.props.accessibilityLabel as string).filter(name => /^Review|^claude|^Polish|^Renamed|^Held/.test(name));

// Most tests replace a sheet with one that answers at once; the Unarchive test drives the real session menu.
const original = { menu: SHEETS['session-menu'].component, rename: SHEETS.rename.component, remove: SHEETS['delete-confirm'].component, projects: SHEETS.projects.component };
afterEach(() => {
  SHEETS['session-menu'].component = original.menu; SHEETS.rename.component = original.rename; SHEETS['delete-confirm'].component = original.remove; SHEETS.projects.component = original.projects;
});
function answers<K extends SheetKind>(value: SheetResult<K> | undefined) {
  return function Answer({ resolve }: SheetContentProps<K>) {
    useEffect(() => { if (value === undefined) closeSheet(); else resolve(value); });
    return null;
  };
}
const menu = (action: SessionMenuAction | undefined) => { SHEETS['session-menu'].component = answers<'session-menu'>(action); };

test('a cached index while connecting cannot stand in for an archive page; loaded rows survive offline', async () => {
  const world = await setup();
  await archive(world, 'project-minicode', 'Held offline');
  const connection = controlledConnection(world.source);
  serveDemo(connection.source);
  await render(<App />);
  await settle(world);
  await act(async () => connection.setStatus({ kind: 'connecting' }));
  await openArchived(world);
  expect(screen.getByLabelText('Loading archived sessions')).toBeOnTheScreen();
  expect(screen.queryByTestId('empty-archived')).toBeNull();
  await act(async () => connection.setStatus({ kind: 'failed', reason: 'stopped', message: 'Offline' }));
  await settle(world);
  expect(screen.getByTestId('empty-unreachable')).toBeOnTheScreen();
  expect(screen.queryByTestId('banner-overlay')).toBeNull();
  await act(async () => connection.setStatus(world.source.status));
  await settle(world);
  expect(screen.getByRole('button', { name: 'Held offline' })).toBeOnTheScreen();
  await act(async () => connection.setStatus({ kind: 'connecting' }));
  await settle(world);
  expect(screen.getByRole('button', { name: 'Held offline' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Unarchive' })).toBeDisabled();
  await act(async () => connection.setStatus({ kind: 'failed', reason: 'stopped', message: 'Offline' }));
  await settle(world);
  expect(screen.getByRole('button', { name: 'Held offline' })).toBeOnTheScreen();
  expect(screen.getByTestId('banner-overlay')).toBeOnTheScreen();
});

async function archivedPair() {
  const world = await setup();
  const minicode = await archive(world, 'project-minicode', 'Held first');
  const atlas = await archive(world, 'project-atlas', 'Held second');
  return { world, minicode, atlas };
}
const summary = async (world: Setup, projectId: string, sessionId: string) => {
  let found: HostSessionSummary | undefined;
  const subscription = world.source.subscribe('sessions.list', { projectId }, { snapshot(rows) {
    if (!Array.isArray(rows)) throw new Error('Expected a full session list');
    found = rows.find(row => row.id === sessionId);
  }, event() {} });
  world.scheduler.advance(0);
  subscription.close();
  return found!;
};

// R9, D53. Defect: the empty text shown while the list is still loading, or worded differently.
test('with nothing archived the page says so, but only once the list has loaded', async () => {
  const world = await setup();
  let release!: (projects: HostProject[]) => void;
  const pending = new Promise<HostProject[]>(resolve => { release = resolve; });
  serveDemo(Object.assign(Object.create(world.source) as HostDataSource, {
    call: ((method, params, options) => method === 'projects.list' ? pending : world.source.call(method, params, options)) as HostDataSource['call'],
  }));
  await render(<App />);
  await act(async () => { (navigationRef.navigate as (name: string) => void)('Archived'); });
  expect(screen.getByLabelText('Loading archived sessions')).toBeOnTheScreen();
  expect(screen.queryByTestId('empty-archived')).not.toBeOnTheScreen();
  await act(async () => { release(await world.source.call('projects.list', {})); });
  await settle(world);
  expect(await screen.findByTestId('empty-archived')).toBeOnTheScreen();
  expect(screen.getByText('The attic is empty')).toBeOnTheScreen();
});

// R9, mockup `archivedPage`. Defects: unarchived sessions listed, a status dot on a row, or the
// sessions out of newest-first order or without their project and age.
test('archived sessions are listed newest first with their project, without status dots', async () => {
  const { world, atlas, minicode } = await archivedPair();
  await render(<App />);
  await openArchived(world);
  expect(screen.getByRole('header', { name: 'Sessions' })).toBeOnTheScreen();
  const newest = await summary(world, 'project-atlas', atlas), older = await summary(world, 'project-minicode', minicode);
  expect(newest.updatedAt).toBeGreaterThan(older.updatedAt);
  expect(rowNames()).toEqual([expect.stringContaining('Held second'), expect.stringContaining('Held first')]);
  expect(within(screen.getByRole('button', { name: 'Held first' })).getByText(/^minicode · /)).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Polish the session sidebar' })).not.toBeOnTheScreen();
  for (const dot of ['Needs you', 'Failed', 'Working', 'Finished, not opened', 'Idle']) expect(screen.queryByLabelText(dot)).not.toBeOnTheScreen();
});

// R9, root E25. Defects: an archived project missing from Archived or listed after the sessions, or
// Unarchive on either kind not reaching the machine.
test('Projects then Sessions, each with Unarchive', async () => {
  const { world, minicode } = await archivedPair();
  await world.source.call('projects.update', { projectId: 'project-notes', archived: true });
  await render(<App />);
  await openArchived(world);
  expect(screen.getAllByRole('header').map(node => node.props.children).filter(name => name === 'Projects' || name === 'Sessions')).toEqual(['Projects', 'Sessions']);
  const notes = within(screen.getByLabelText('field-notes'));
  await afterGesture(world, () => fireEvent.press(notes.getByRole('button', { name: 'Unarchive' })));
  expect((await world.source.call('projects.list', {})).find(project => project.id === 'project-notes')?.archived).toBeUndefined();
  expect(screen.queryByRole('header', { name: 'Projects' })).not.toBeOnTheScreen();
  await afterGesture(world, () => fireEvent.press(within(screen.getByRole('button', { name: 'Held first' })).getByRole('button', { name: 'Unarchive' })));
  expect(world.calls.filter(call => call.method === 'sessions.update').slice(-1)[0]?.params).toEqual({ projectId: 'project-minicode', sessionId: minicode, archived: false });
  expect(rowNames()).toHaveLength(1);
});

// R9, D63. Defect: a row that does not open its chat with the project and session.
test('a tap opens the session\'s chat', async () => {
  const { world, minicode } = await archivedPair();
  await render(<App />);
  await openArchived(world);
  await fireEvent.press(screen.getAllByRole('button').find(node => /Held first/.test(node.props.accessibilityLabel))!);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Chat', params: { sessionId: minicode, projectId: 'project-minicode' } });
});

// R9, D22. Defects: the archived menu offering home's actions, Unarchive sending archived:true, going without the project, or leaving the row listed.
test('long-press opens the archived session menu and Unarchive moves the session out of the archive', async () => {
  const { world, minicode, atlas } = await archivedPair();
  await render(<App />);
  await openArchived(world);
  await afterGesture(world, () => fireEvent(screen.getAllByRole('button').find(node => /Held first/.test(node.props.accessibilityLabel))!, 'longPress'));
  for (const name of ['Rename', 'Delete']) expect(screen.getAllByRole('button', { name }).at(-1)).toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: 'Unarchive' })).toHaveLength(3);
  for (const name of ['Pin', 'Remind me', 'Archive']) expect(screen.queryByRole('button', { name })).not.toBeOnTheScreen();
  // The sheet's Unarchive comes after the rows' own.
  await afterGesture(world, () => fireEvent.press(screen.getAllByRole('button', { name: 'Unarchive' }).at(-1)!));
  expect(world.calls.filter(call => call.method === 'sessions.update').slice(-1)[0]).toEqual({ method: 'sessions.update', params: { projectId: 'project-minicode', sessionId: minicode, archived: false }, env: 'mock-local' });
  expect(rowNames()).toHaveLength(1);
  expect(world.calls.some(call => call.method === 'sessions.delete')).toBe(false);
  expect((await summary(world, 'project-atlas', atlas)).archived).toBe(true);
});

// Plan 2026-10-30-auto-archive, iPhone parity. Defects: an archived child under a live parent loses its only route
// back, or a parent's cascade lists every child beside it.
test('an archived child under a live parent is listed and its Unarchive works; an archived parent lists alone', async () => {
  const world = await setup('agents');
  await world.source.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-token-fixer', archived: true, stopWorking: true });
  await render(<App />);
  await openArchived(world);
  const child = screen.getByRole('button', { name: 'Token fixer' });
  await afterGesture(world, () => fireEvent.press(within(child).getByRole('button', { name: 'Unarchive' })));
  expect(world.calls.filter(call => call.method === 'sessions.update').slice(-1)[0]).toEqual({ method: 'sessions.update', params: { projectId: 'project-atlas', sessionId: 'agent-token-fixer', archived: false }, env: 'mock-local' });
  expect(screen.queryByRole('button', { name: 'Token fixer' })).not.toBeOnTheScreen();
  await act(async () => { await world.source.call('sessions.update', { projectId: 'project-atlas', sessionId: 'agent-parent', archived: true, stopWorking: true }); });
  await settle(world);
  expect(screen.getByRole('button', { name: 'Harden token refresh' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Token fixer' })).not.toBeOnTheScreen();
});

// D22. Defect: the new title saved without the harness prefix the desktop uses.
test('Rename saves the harness-prefixed title', async () => {
  const { world, minicode } = await archivedPair();
  menu('rename');
  SHEETS.rename.component = answers<'rename'>('Renamed idea');
  await render(<App />);
  await openArchived(world);
  await afterGesture(world, () => fireEvent(screen.getAllByRole('button').find(node => /Held first/.test(node.props.accessibilityLabel))!, 'longPress'));
  expect((await summary(world, 'project-minicode', minicode)).title).toBe('claude · Renamed idea');
  expect(world.calls.filter(call => call.method === 'sessions.update').slice(-1)[0].params).toEqual({ projectId: 'project-minicode', sessionId: minicode, title: 'claude · Renamed idea' });
});

// D22. Defects: Delete without the confirmation, or still deleting after Cancel.
test.each([false, undefined])('Delete asks first and a %s confirmation keeps the session', async cancelled => {
  const { world, atlas } = await archivedPair();
  menu('delete');
  SHEETS['delete-confirm'].component = answers<'delete-confirm'>(cancelled);
  await render(<App />);
  await openArchived(world);
  const row = () => screen.getAllByRole('button').find(node => /Held second/.test(node.props.accessibilityLabel))!;
  await afterGesture(world, () => fireEvent.press(within(row()).getByRole('button', { name: 'Delete' })));
  expect(world.calls.some(call => call.method === 'sessions.delete')).toBe(false);
  expect(rowNames()).toHaveLength(2);
  SHEETS['delete-confirm'].component = answers<'delete-confirm'>(true);
  await afterGesture(world, () => fireEvent(row(), 'longPress'));
  expect(world.calls.filter(call => call.method === 'sessions.delete').map(call => call.params)).toEqual([{ projectId: 'project-atlas', sessionId: atlas }]);
  expect(rowNames()).toHaveLength(1);
});


test('a long archive fetches 25 daemon records per page, starts each new page at its top, and keeps icon actions on the rows', async () => {
  const world = await setup();
  const project = (await world.source.call('projects.list', {}))[0]!;
  for (let index = 0; index < 60; index++) await archive(world, project.id, `Review batch ${index}`);
  await render(<App />);
  await settle(world);
  await openArchived(world);
  const shown = screen.getAllByRole('button').filter(node => /Review batch/.test(node.props.accessibilityLabel ?? '')).length;
  expect(shown).toBeGreaterThan(0);
  expect(shown).toBeLessThan(60);
  expect(screen.getByText('1/3')).toBeOnTheScreen();
  expect(world.calls.filter(call => call.method === 'sessions.archive').at(-1)?.params).toEqual({ offset: 0, limit: 25 });
  const row = screen.getAllByRole('button').find(node => /Review batch/.test(node.props.accessibilityLabel ?? ''))!;
  expect(within(row).getByRole('button', { name: 'Delete' })).toBeOnTheScreen();
  expect(within(row).getByRole('button', { name: 'Unarchive' })).toBeOnTheScreen();
  expect(within(row).queryByText('Delete')).toBeNull();
  expect(within(row).queryByText('Unarchive')).toBeNull();
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  try {
    await fireEvent.press(screen.getByRole('button', { name: 'Next page' }));
    await settle(world);
    expect(scrollTo).toHaveBeenLastCalledWith(expect.objectContaining({ y: 0 }));
    expect(screen.getByText('2/3')).toBeOnTheScreen();
    expect(world.calls.filter(call => call.method === 'sessions.archive').at(-1)?.params).toEqual({ offset: 25, limit: 25 });
    scrollTo.mockClear();
    await fireEvent.press(screen.getByRole('button', { name: 'Previous page' }));
    await settle(world);
    expect(scrollTo).toHaveBeenLastCalledWith(expect.objectContaining({ y: 0 }));
  } finally { scrollTo.mockRestore(); }
  expect(screen.getByText('1/3')).toBeOnTheScreen();
  expect(world.calls.filter(call => call.method === 'sessions.archive').at(-1)?.params).toEqual({ offset: 0, limit: 25 });
});
