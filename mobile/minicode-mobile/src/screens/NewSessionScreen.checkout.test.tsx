import 'expo';
import '../app/runtime';
import { AppState, StyleSheet } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as KeyboardControllerModule from 'react-native-keyboard-controller';
import { HostError, type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { WorktreesCreateParams } from '@minicode/protocol';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync, prefsSnapshot, updatePrefs } from '../data/prefs';
import { savePrefs } from '../data/savePrefs';
import { disposeMachineData } from '../data/sourceData';
import { closeSheet } from '../sheets/sheetContext';
import { counted, settle } from '../testing/home';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import { chooseProject, creates, openNew, pick, send, sheet } from '../testing/newSession';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;

beforeEach(() => {
  jest.useFakeTimers();
  loadPrefsSync();
  updatePrefs({ undoSend: false });
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});

afterEach(async () => {
  await act(async () => closeSheet());
  for (const machine of [MOCK_MACHINE, 'gateway']) disposeMachineData(machine);
  jest.runOnlyPendingTimers();
  jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', mockedCurrentState);
});

type Mock = ReturnType<typeof createMockHost>;

async function launch({ call, gateway = false, machineName = 'Demo' }: {
  call?: (source: Mock) => HostDataSource['call'];
  gateway?: boolean;
  machineName?: string;
} = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler, clientKind: 'mobile' });
  const inner = call?.(source) ?? source.call;
  const recorded = counted(source, inner);
  const machines: Record<string, HostDataSource> = { [MOCK_MACHINE]: recorded.host };
  let remote: Mock | undefined;
  if (gateway) {
    remote = createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' });
    machines.gateway = remote;
  }
  serveMachines(machines, { [MOCK_MACHINE]: machineName, gateway: 'Gateway server' });
  const view = await render(<App />);
  await settle(scheduler);
  return { scheduler, source, gateway: remote, view, ...recorded };
}

type World = Awaited<ReturnType<typeof launch>>;

const worktreeCreates = (world: World) => world.called('worktrees.create').map(call => call.params as WorktreesCreateParams);
const worktreeRemovals = (world: World) => world.called('worktrees.remove').map(call => call.params);

async function chooseRunIn(world: World, option: 'Project folder' | 'New worktree') {
  await sheet(world, /^Run in: /);
  await pick(world, 'radio', option);
}

test('Orbit layout shows single New session title, grouped selectors without duplicate scope controls, and Machine only with multiple machines', async () => {
  const single = await launch();
  await openNew(single);
  expect(screen.getByRole('header', { name: 'New session' })).toBeOnTheScreen();
  expect(screen.getByRole('header', { name: 'What are we building?' })).toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: /^Project: / })).toHaveLength(1);
  expect(screen.queryByRole('button', { name: /^Machine: / })).not.toBeOnTheScreen();
  const singleCard = screen.getByTestId('new-session-selectors');
  expect(within(singleCard).getAllByRole('button').map(button => button.props.accessibilityLabel)).toEqual([
    'Project: atlas-api',
    'Run in: Project folder',
  ]);

  await single.view.unmount();
  await act(async () => closeSheet());
  for (const machine of [MOCK_MACHINE, 'gateway']) disposeMachineData(machine);

  const multi = await launch({ gateway: true });
  await openNew(multi);
  expect(screen.getAllByRole('button', { name: /^Machine: / })).toHaveLength(1);
  expect(screen.getAllByRole('button', { name: /^Project: / })).toHaveLength(1);
  const multiCard = screen.getByTestId('new-session-selectors');
  expect(within(multiCard).getAllByRole('button').map(button => button.props.accessibilityLabel)).toEqual([
    'Machine: Demo',
    'Project: atlas-api',
    'Run in: Project folder',
  ]);
});

test('local Run in override uses WorktreeChoiceSheet, applies to sessions.create, never changes global default, and resets after send', async () => {
  const world = await launch();
  await openNew(world);
  await chooseProject(world, 'minicode');
  await sheet(world, 'Run in: Project folder');
  expect(screen.getByRole('header', { name: 'Run in' })).toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Project folder' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'New worktree' })).not.toBeChecked();
  await pick(world, 'radio', 'New worktree');

  expect(screen.getByRole('button', { name: 'Run in: New worktree' })).toBeOnTheScreen();
  expect(prefsSnapshot().prefs.newSession.checkout).toBe('current');

  await send(world, 'Build in worktree');
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(creates(world)[0]).toMatchObject({
    projectId: 'project-minicode',
    autoWorktreeBranch: worktreeCreates(world)[0]!.branch,
  });
  expect(prefsSnapshot().prefs.newSession.checkout).toBe('current');

  await act(async () => { navigationRef.navigate('NewSession', { machine: MOCK_MACHINE, projectId: 'project-minicode' }); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();
});

test('local Run in override to Project folder overrides a worktree global default without changing Settings', async () => {
  await act(async () => savePrefs(prefs => ({ newSession: { ...prefs.newSession, checkout: 'worktree' } })));
  const world = await launch();
  await openNew(world);
  await chooseProject(world, 'minicode');
  expect(screen.getByRole('button', { name: 'Run in: New worktree' })).toBeOnTheScreen();

  await chooseRunIn(world, 'Project folder');
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();
  expect(prefsSnapshot().prefs.newSession.checkout).toBe('worktree');

  await send(world, 'Run directly in repo');
  expect(worktreeCreates(world)).toHaveLength(0);
  expect(creates(world)[0]).toMatchObject({ projectId: 'project-minicode', worktreeCwd: '/Users/demo/code/minicode' });
  expect(creates(world)[0]).not.toHaveProperty('autoWorktreeBranch');
  expect(prefsSnapshot().prefs.newSession.checkout).toBe('worktree');
});

test('checkout override never leaks across projects or machines, preserves on filled draft switch, and clears on abandoned empty switch', async () => {
  const world = await launch({ gateway: true });
  await openNew(world);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep for atlas');
  await chooseRunIn(world, 'New worktree');

  await chooseProject(world, 'minicode');
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();

  await chooseRunIn(world, 'New worktree');
  await chooseProject(world, 'atlas-api');
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep for atlas');
  expect(screen.getByRole('button', { name: 'Run in: New worktree' })).toBeOnTheScreen();

  await chooseProject(world, 'minicode');
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();

  await sheet(world, 'Machine: Demo');
  await pick(world, 'radio', 'Gateway server');
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Machine: Gateway server' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();
});

test('Undo send preserves a local worktree override and creates a fresh worktree on resend', async () => {
  updatePrefs({ undoSend: true });
  const world = await launch();
  const stop = world.source.onClientRequest('editorPreflight', async () => ({ blockers: [] }));
  await openNew(world);
  await chooseProject(world, 'minicode');
  await chooseRunIn(world, 'New worktree');
  await send(world, 'Undoable worktree task');

  expect(worktreeCreates(world)).toHaveLength(1);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(world.scheduler);

  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'NewSession', params: { projectId: 'project-minicode' } });
  expect(screen.getByRole('button', { name: 'Run in: New worktree' })).toBeOnTheScreen();
  expect(worktreeRemovals(world)).toHaveLength(1);

  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(2);
  expect(creates(world)[1]?.autoWorktreeBranch).toBe(worktreeCreates(world)[1]!.branch);
  expect(prefsSnapshot().prefs.newSession.checkout).toBe('current');
  stop();
});

test('Undo send preserves a local Project folder override over a worktree default', async () => {
  updatePrefs({ undoSend: true });
  await act(async () => savePrefs(prefs => ({ newSession: { ...prefs.newSession, checkout: 'worktree' } })));
  const world = await launch();
  await openNew(world);
  await chooseProject(world, 'minicode');
  await chooseRunIn(world, 'Project folder');
  await send(world, 'Stay in folder');

  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(world.scheduler);

  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'NewSession', params: { projectId: 'project-minicode' } });
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(0);
  expect(creates(world)[1]).not.toHaveProperty('autoWorktreeBranch');
});

test('an uncertain sessions.create locks Run in to its submitted checkout and Retry never creates a second worktree', async () => {
  let lose = true;
  const world = await launch({
    call: source => async (method, params, options) => {
      if (method === 'sessions.create' && lose) {
        lose = false;
        throw new HostError('Connection lost', { kind: 'disconnected', uncertain: true });
      }
      return source.call(method, params, options);
    },
  });
  await openNew(world);
  await chooseProject(world, 'minicode');
  await chooseRunIn(world, 'New worktree');
  await send(world, 'Start once');

  const runIn = screen.getByRole('button', { name: 'Run in: New worktree' });
  expect(runIn).toBeDisabled();
  expect(worktreeCreates(world)).toHaveLength(1);

  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  expect(creates(world)[0]?.autoWorktreeBranch).toBe(worktreeCreates(world)[0]!.branch);
});

test('switching from New worktree to Project folder after an uncertain worktrees.create warns once naming the branch without deleting it and sends cleanly into Project folder', async () => {
  updatePrefs({ undoSend: true });
  let loseWorktree = true;
  const world = await launch({
    call: source => async (method, params, options) => {
      const result = await source.call(method, params, options);
      if (method === 'worktrees.create' && loseWorktree) {
        loseWorktree = false;
        throw new HostError('Connection lost', { kind: 'disconnected', uncertain: true });
      }
      return result;
    },
  });
  await openNew(world);
  await chooseProject(world, 'minicode');
  await chooseRunIn(world, 'New worktree');
  await chooseRunIn(world, 'Project folder');
  expect(screen.queryByText(/may still be on Demo/)).not.toBeOnTheScreen();

  await chooseRunIn(world, 'New worktree');
  await send(world, 'Fallback to folder');
  expect(worktreeCreates(world)).toHaveLength(1);
  const branch = worktreeCreates(world)[0]!.branch;

  await chooseRunIn(world, 'Project folder');
  expect(screen.getByText(`Worktree ${branch} may still be on Demo.`)).toBeOnTheScreen();
  expect(worktreeRemovals(world)).toEqual([]);

  await act(async () => { jest.advanceTimersByTime(2000); });
  expect(screen.queryByText(`Worktree ${branch} may still be on Demo.`)).not.toBeOnTheScreen();
  await chooseRunIn(world, 'New worktree');
  await chooseRunIn(world, 'Project folder');
  expect(screen.queryByText(`Worktree ${branch} may still be on Demo.`)).not.toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(creates(world)[0]).toMatchObject({ projectId: 'project-minicode', worktreeCwd: '/Users/demo/code/minicode' });
  expect(creates(world)[0]).not.toHaveProperty('autoWorktreeBranch');

  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();
  expect(worktreeRemovals(world)).toEqual([]);
});

test('open keyboard lifts the content frame above the keyboard and long selector values truncate cleanly', async () => {
  const spy = jest.spyOn(KeyboardControllerModule, 'useReanimatedKeyboardAnimation').mockReturnValue({
    height: { value: -301, get: () => -301, set: () => {} } as never,
    progress: { value: 1, get: () => 1, set: () => {} } as never,
  });
  try {
    const longMachine = 'Studio MacBook Pro 16-inch Engineering Workstation';
    const world = await launch({ gateway: true, machineName: longMachine });
    await openNew(world);
    const area = screen.getByTestId('new-session-area');
    const baseBottom = StyleSheet.flatten(area.props.style).bottom as number;
    expect(baseBottom).toBeGreaterThan(250);
    await fireEvent(screen.getByLabelText('Message'), 'focus', { nativeEvent: {} });
    await fireEvent.changeText(screen.getByLabelText('Message'), 'Typed draft');
    expect(StyleSheet.flatten(screen.getByTestId('new-session-area').props.style).bottom).toBe(baseBottom + 42);
    await fireEvent(screen.getByLabelText('Message'), 'blur', { nativeEvent: {} });
    expect(StyleSheet.flatten(screen.getByTestId('new-session-area').props.style).bottom).toBe(baseBottom);
    const titleText = screen.getByText('Machine');
    expect(StyleSheet.flatten(titleText.props.style).flexShrink).toBe(0);
    const valueText = screen.getByText(longMachine);
    expect(valueText.props.numberOfLines).toBe(1);
    expect(StyleSheet.flatten(valueText.props.style)).toMatchObject({ flex: 1, minWidth: 0, textAlign: 'right' });
  } finally {
    spy.mockRestore();
  }
});
