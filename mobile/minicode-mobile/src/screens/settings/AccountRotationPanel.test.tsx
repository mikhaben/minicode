import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { AccountProvider, AccountsSnapshot } from '@minicode/protocol';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { closeSheet } from '../../sheets/sheetContext';
import { presentSheets, settle } from '../../testing/home';
import { MOCK_MACHINE, serveMachines } from '../../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(async () => {
  await act(async () => closeSheet());
  disposeMachineData(MOCK_MACHINE); disposeMachineData('gateway');
  jest.runOnlyPendingTimers(); jest.useRealTimers();
});

async function launch(transform: (state: AccountsSnapshot, provider: AccountProvider) => AccountsSnapshot = state => state, fail = false, several = false) {
  const scheduler = createManualScheduler();
  const calls: { method: string; params: unknown; env?: string }[] = [];
  const handlers: SubscriptionHandlers<'accounts'>[] = [];
  let claude!: AccountsSnapshot;
  const sources = Object.fromEntries((several ? [MOCK_MACHINE, 'gateway'] : [MOCK_MACHINE]).map(env => {
    const source = createMockHost({ scenario: 'demo', scheduler, environmentId: env });
    const host: HostDataSource = Object.create(source);
    host.call = ((method, params, options) => {
      calls.push({ method, params, env: options?.env });
      if (fail && method === 'accounts.rotation.set') return Promise.reject(new Error('Rotation edit unavailable'));
      return source.call(method, params, options);
    }) as HostDataSource['call'];
    host.subscribe = ((topic, params, sink, options) => {
      if (topic !== 'accounts') return source.subscribe(topic, params, sink, options);
      const provider = (params as { provider: AccountProvider }).provider;
      const accounts = sink as SubscriptionHandlers<'accounts'>;
      if (provider === 'claude' && env === MOCK_MACHINE) handlers.push(accounts);
      const apply = (state: AccountsSnapshot) => {
        const next = transform(state, provider);
        if (provider === 'claude' && env === MOCK_MACHINE) claude = next;
        return next;
      };
      return source.subscribe('accounts', { provider }, { ...accounts,
        snapshot: (state, cursor) => accounts.snapshot(apply(state), cursor),
        event: (state, cursor) => accounts.event(apply(state), cursor),
      }, options);
    }) as HostDataSource['subscribe'];
    return [env, host];
  }));
  serveMachines(sources, several ? { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' } : { [MOCK_MACHINE]: 'Demo' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Accounts', { machine: MOCK_MACHINE }); });
  await settle(scheduler);
  return {
    scheduler, calls, snapshot: () => claude,
    async push(state: AccountsSnapshot) {
      await act(async () => { for (const handler of handlers) handler.event(state, '99'); });
      await settle(scheduler);
    },
  };
}
type World = Awaited<ReturnType<typeof launch>>;
async function openRotation(world: World) {
  await fireEvent.press(screen.getByRole('button', { name: 'Claude Code auto-rotate' }));
  await presentSheets(); await settle(world.scheduler);
}

// D14/Panel: the options are separate from full cards and retain identity/checks only.
test('two-account providers open a sheet with atomic switches and inclusion checks, without repeated badges or usage', async () => {
  const world = await launch();
  expect(screen.getByRole('header', { name: 'Auto-rotate' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Codex auto-rotate' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'OpenCode auto-rotate' })).not.toBeOnTheScreen();
  await openRotation(world);
  const checks = screen.getAllByRole('checkbox');
  expect(checks).toHaveLength(2);
  for (const check of checks) {
    expect(within(check).queryByText(/Weekly|\d+%|Max|Browser login|^claude$/)).not.toBeOnTheScreen();
  }
  await fireEvent.press(screen.getByRole('switch', { name: 'Claude Code auto-rotate' }));
  await settle(world.scheduler);
  expect(screen.getByRole('switch', { name: 'Claude Code auto-rotate' })).toBeChecked();
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Include Ada' }));
  await settle(world.scheduler);
  expect(screen.getByRole('checkbox', { name: 'Include Ada' })).not.toBeChecked();
  expect(screen.getAllByRole('checkbox')).toHaveLength(2);
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Include Ada' }));
  await settle(world.scheduler);
  expect(world.calls.filter(call => call.method === 'accounts.rotation.set')).toEqual([
    { method: 'accounts.rotation.set', params: { kind: 'provider', provider: 'claude', enabled: true }, env: MOCK_MACHINE },
    { method: 'accounts.rotation.set', params: { kind: 'account', provider: 'claude', accountId: 'parked', included: false }, env: MOCK_MACHINE },
    { method: 'accounts.rotation.set', params: { kind: 'account', provider: 'claude', accountId: 'parked', included: true }, env: MOCK_MACHINE },
  ]);
  expect(world.calls.filter(call => call.method === 'settings.set')).toEqual([]);
});

test('zero/one distinct account hides the entire section; excluded records count, and dropping to one closes the sheet without writes', async () => {
  let original!: AccountsSnapshot;
  const world = await launch((state, provider) => {
    if (provider !== 'claude') return { ...state, accounts: [] };
    original = structuredClone(state);
    const one = { ...state.accounts[0]!, placeIds: ['default', '@pi'] };
    return { ...state, accounts: [one] };
  });
  expect(screen.queryByRole('header', { name: 'Auto-rotate' })).not.toBeOnTheScreen();
  const two = { ...original, rotation: { enabled: true, excludedAccountIds: original.accounts.map(account => account.id), state: 'observing' as const } };
  await world.push(two);
  await openRotation(world);
  expect(screen.getAllByRole('checkbox')).toHaveLength(2);
  for (const check of screen.getAllByRole('checkbox')) expect(check).not.toBeChecked();
  await world.push({ ...two, accounts: [two.accounts[0]!] });
  await presentSheets(); await settle(world.scheduler);
  expect(screen.queryByRole('header', { name: 'Auto-rotate' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('checkbox')).not.toBeOnTheScreen();
  expect(world.calls.filter(call => call.method === 'accounts.rotation.set' || call.method === 'settings.set')).toEqual([]);
  await world.push(two);
  await openRotation(world);
  expect(screen.getByRole('switch', { name: 'Claude Code auto-rotate' })).toBeChecked();
});

test('failed edits preserve controls, daemon blockers/resume failures remain visible, and managed-elsewhere disables mutations', async () => {
  const world = await launch(state => state, true);
  await openRotation(world);
  await fireEvent.press(screen.getByRole('switch', { name: 'Claude Code auto-rotate' }));
  await settle(world.scheduler);
  expect(screen.getByText('Rotation edit unavailable')).toBeOnTheScreen();
  expect(screen.getByRole('switch', { name: 'Claude Code auto-rotate' })).not.toBeChecked();
  const snapshot = world.snapshot();
  await world.push({ ...snapshot, rotation: { enabled: true, excludedAccountIds: [], state: 'waiting', blockedSessions: [{ sessionId: 'child', reason: 'Tool executing' }] } });
  expect(screen.getAllByText('Waiting for tools')[0]).toBeOnTheScreen();
  expect(screen.getByText('child: Tool executing')).toBeOnTheScreen();
  await world.push({ ...snapshot, rotation: { enabled: true, excludedAccountIds: [], state: 'resuming', nextResumeAt: Date.now() + 10_000, error: 'Switched but resume failed' } });
  expect(screen.getByText(/^Next attempt at /)).toBeOnTheScreen();
  expect(screen.getByText('Switched but resume failed')).toBeOnTheScreen();
  await world.push({ ...snapshot, manager: { status: 'managedElsewhere', namespace: 'dev' } });
  expect(screen.getByText('Credentials managed by dev')).toBeOnTheScreen();
  expect(screen.getByRole('switch', { name: 'Claude Code auto-rotate' })).toBeDisabled();
  const before = world.calls.length;
  await fireEvent.press(screen.getByRole('switch', { name: 'Claude Code auto-rotate' }));
  expect(world.calls).toHaveLength(before);
});

test('an open rotation sheet stays pinned to its machine when the Accounts route changes', async () => {
  const world = await launch(state => state, false, true);
  await openRotation(world);
  await act(async () => { navigationRef.navigate('Accounts', { machine: 'gateway' }); });
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('switch', { name: 'Claude Code auto-rotate' }));
  await settle(world.scheduler);
  expect(world.calls.filter(call => call.method === 'accounts.rotation.set')).toEqual([
    { method: 'accounts.rotation.set', params: { kind: 'provider', provider: 'claude', enabled: true }, env: MOCK_MACHINE },
  ]);
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await openRotation(world);
  expect(screen.getByRole('switch', { name: 'Claude Code auto-rotate' })).not.toBeChecked();
});
