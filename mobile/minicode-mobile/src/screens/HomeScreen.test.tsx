import 'expo';
import '../app/runtime';
import { StyleSheet, type StyleProp, type ViewStyle } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { HostDataSource, HostStatus, SubscriptionHandlers } from '@minicode/host';
import type { HostProject } from '@minicode/protocol';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import * as hostRuntime from '../app/hostRuntime';
import { CONNECTING_SHOWN_AFTER_MS, RECONNECT_GRACE_MS } from '../app/hostRuntime';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { presentSheets, settle } from '../testing/home';
import { GROUP_LABEL_STYLE } from '../testing/groupLabel';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import { swipeBack } from '../testing/navigation';
import { openSheet } from '../sheets/sheetContext';
import { BLUR_INTENSITY } from '../ui/BlurBand';


type Scheduler = ReturnType<typeof createManualScheduler>;
/** A machine with projects shop and docs, a session in each, and the docs one pinned; ids repeat on every machine. */
async function world(scheduler: Scheduler, environmentId?: string) {
  // The mock names projects and sessions with random UUIDs; each world counts from the same start.
  let next = 0;
  const uuid = jest.spyOn(globalThis.crypto, 'randomUUID').mockImplementation(() => `00000000-0000-4000-8000-${String(++next).padStart(12, '0')}`);
  const source = createMockHost({ scenario: 'empty', scheduler, ...(environmentId === undefined ? {} : { environmentId }) });
  const shop = await source.call('projects.add', { cwd: '/work/shop' });
  const docs = await source.call('projects.add', { cwd: '/work/docs' });
  const start = async (projectId: string, text: string) => (await source.call('sessions.create', { projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', initialMessage: { text } })).sessionId;
  const cart = await start(shop.id, 'Ship the cart');
  const guide = await start(docs.id, 'Write the guide');
  scheduler.advance(1_000);
  await source.call('pins.set', { sessionId: guide, pinned: true });
  uuid.mockRestore();
  return { source, ids: [shop.id, docs.id, cart, guide] };
}
/** A machine whose connection the test can fail (it gives up) and restore, as the connector reports it. */
function failable(source: ReturnType<typeof createMockHost>) {
  let status: HostStatus | undefined;
  const listeners = new Set<(status: HostStatus) => void>();
  const host = Object.create(source, {
    status: { get: () => status ?? source.status },
    onStatus: { value: (listener: (status: HostStatus) => void) => { listeners.add(listener); const off = source.onStatus(listener); return () => { listeners.delete(listener); off(); }; } },
  }) as HostDataSource;
  const tell = () => { for (const listener of [...listeners]) listener(status ?? source.status); };
  return { host, fail() { status = { kind: 'failed', reason: 'stopped', message: 'Not reachable' }; tell(); },
    drop() { status = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'closed', message: 'Connection closed' }, nextRetryAt: null }; tell(); }, recover() { status = undefined; tell(); } };
}
/** Two paired machines, Demo and Gateway, with the same project and session ids; Gateway can fail. */
async function twoMachines(repositoryKeys = false) {
  const scheduler = createManualScheduler();
  const demo = await world(scheduler);
  const gateway = await world(scheduler, 'gateway');
  expect(gateway.ids).toEqual(demo.ids);
  const decorate = (source: HostDataSource): HostDataSource => repositoryKeys ? Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'projects') return source.subscribe(topic, params, handlers, options);
      const target = handlers as SubscriptionHandlers<'projects'>;
      const keyed = (projects: HostProject[]) => projects.map(project => ({ ...project, repositoryKey: `synthetic.invalid/owner/${project.name}` }));
      return source.subscribe('projects', {}, { ...target, snapshot: (value, cursor) => target.snapshot(keyed(value), cursor), event: (value, cursor) => target.event(keyed(value), cursor) }, options);
    }) as HostDataSource['subscribe'],
  }) : source;
  const connection = failable(gateway.source);
  serveMachines({ [MOCK_MACHINE]: decorate(demo.source), gateway: decorate(connection.host) }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  await settle(scheduler);
  return { scheduler, demo: demo.source, gateway: gateway.source, connection };
}
const rows = (title: string) => screen.queryAllByRole('button', { name: new RegExp(`^${title}, `) });
const headers = () => screen.queryAllByRole('button', { name: /, \d+ sessions?(?:,|$)/ }).map(header => (header.props.accessibilityLabel as string).match(/^.*?, \d+ sessions?/)![0]).sort();

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); });

test('machine marks reveal their name in a sheet rather than as Home row text', async () => {
  const { connection } = await twoMachines();
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  expect(screen.queryByText('Gateway')).not.toBeOnTheScreen();
  const marks = screen.getAllByRole('button', { name: 'Gateway, Offline' });
  await fireEvent.press(marks[0]!, { stopPropagation: jest.fn() });
  await presentSheets();
  expect(screen.getByText('Gateway')).toBeOnTheScreen();
  expect(screen.getByText('Offline')).toBeOnTheScreen();
});

test('Home consumes repository identities from both machines and its grouping switch separates them', async () => {
  updatePrefs({ groupAcrossMachines: true });
  await twoMachines(true);
  expect(headers()).toEqual(['Pinned, 2 sessions', 'shop, 2 sessions']);
  const toggle = screen.getByRole('switch', { name: 'Group across machines' });
  expect(toggle.props.accessibilityState.checked).toBe(true);
  await fireEvent.press(toggle);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(headers()).toEqual(['Pinned, 2 sessions', 'shop, 1 session', 'shop, 1 session']);
  expect(screen.getByRole('switch', { name: 'Group across machines' }).props.accessibilityState.checked).toBe(false);
});

test.each(['row', 'header'])('VoiceOver can open machine information from an accessible %s', async target => {
  const { connection } = await twoMachines();
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  const header = screen.getAllByRole('button', { name: /shop, .*Gateway, Offline/ })[0]!;
  expect(header.props.accessibilityActions).toContainEqual({ name: 'machine:gateway', label: 'Gateway, Offline' });
  const row = screen.getAllByRole('button', { name: /Gateway, Offline/ }).find(node => node.props.accessibilityActions?.some((action: { name: string }) => action.name === 'machine-info'))!;
  expect(row).toBeDefined();
  await fireEvent(target === 'row' ? row : header, 'accessibilityAction', { nativeEvent: { actionName: target === 'row' ? 'machine-info' : 'machine:gateway' } });
  await presentSheets();
  expect(screen.getByText('Gateway')).toBeOnTheScreen();
  expect(screen.getByText('Offline')).toBeOnTheScreen();
});

test('one machine has no machine marks or cross-machine grouping control', async () => {
  const scheduler = createManualScheduler();
  const demo = await world(scheduler);
  serveMachines({ [MOCK_MACHINE]: demo.source }, { [MOCK_MACHINE]: 'Demo' });
  await render(<App />);
  await settle(scheduler);
  expect(screen.queryByRole('button', { name: /^Demo(?:,|$)/ })).not.toBeOnTheScreen();
  expect(screen.queryByRole('switch', { name: 'Group across machines' })).not.toBeOnTheScreen();
});

// Root E36, I-D3. Defects: equal session or project ids on two machines collapse into one row or
// header, or a row opens its chat on the other machine.
test('two machines with equal session ids render both', async () => {
  const { scheduler } = await twoMachines();
  expect(headers()).toEqual(['Pinned, 2 sessions', 'shop, 1 session', 'shop, 1 session']);
  expect(rows('Ship the cart')).toHaveLength(2);
  expect(rows('Write the guide')).toHaveLength(2);
  const opened = new Set<unknown>();
  for (const position of [0, 1]) {
    await fireEvent.press(rows('Ship the cart')[position]!);
    await settle(scheduler);
    opened.add((navigationRef.getCurrentRoute()?.params as { machine?: string }).machine);
    await swipeBack();
    await settle(scheduler);
  }
  expect(opened).toEqual(new Set([MOCK_MACHINE, 'gateway']));
});

// Root D27. Defects: Pinned narrowed by the project or machine filter, or the picked project's rows
// reading as part of Pinned without their header.
test('Pinned ignores the project filter', async () => {
  await twoMachines();
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, All machines' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'Demo' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'shop' }));
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.getByRole('button', { name: 'shop, Demo' })).toBeOnTheScreen();
  expect(rows('Write the guide')).toHaveLength(2);
  expect(headers()).toEqual(['Pinned, 2 sessions', 'shop, 1 session']);
  expect(rows('Ship the cart')).toHaveLength(1);
});

test("an offline machine's rows stay on Home, read-only, under a banner with Retry", async () => {
  const { scheduler, connection } = await twoMachines();
  const retry = jest.spyOn(hostRuntime, 'reconnectMachine');
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  expect(rows('Write the guide')).toHaveLength(2);
  expect(rows('Ship the cart')).toHaveLength(2);
  expect(screen.getByRole('button', { name: 'Pinned, 2 sessions' })).toBeOnTheScreen();
  expect(screen.queryByText(/answering/)).not.toBeOnTheScreen();
  const banner = within(screen.getByTestId('banner-overlay')).getByLabelText(/^Gateway is offline/);
  expect(screen.queryByLabelText(/^Demo is offline/)).not.toBeOnTheScreen();
  expect(rows('Ship the cart').filter(row => row.props.accessibilityActions?.every((action: { name: string }) => action.name === 'machine-info'))).toHaveLength(1);
  await fireEvent.press(within(banner).getByRole('button', { name: 'Retry' }));
  expect(retry).toHaveBeenCalledWith('gateway');
  await act(async () => { connection.recover(); });
  await settle(scheduler);
  expect(rows('Write the guide')).toHaveLength(2);
  expect(rows('Ship the cart')).toHaveLength(2);
  expect(screen.queryByLabelText(/^Gateway is offline/)).not.toBeOnTheScreen();
});

type Drawn = { props: { style?: unknown; tint?: string; intensity?: number }; parent: Drawn | null; children: readonly (Drawn | string)[] };
const drawnOrder = (root: Drawn) => {
  const order: Drawn[] = [];
  const walk = (node: Drawn | string) => { if (typeof node === 'string') return; order.push(node); node.children.forEach(walk); };
  walk(root);
  return order;
};
const zIndexes = (node: Drawn) => {
  const found: number[] = [];
  for (let at: Drawn | null = node; at; at = at.parent) {
    const z = StyleSheet.flatten(at.props.style as StyleProp<ViewStyle>)?.zIndex;
    if (typeof z === 'number') found.push(z);
  }
  return found;
};

test('the floating banner draws over the search and sort row as frosted glass, and the list does not move for it', async () => {
  const { connection } = await twoMachines();
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  const overlay = screen.getByTestId('banner-overlay') as unknown as Drawn;
  const search = screen.getByLabelText('Search') as unknown as Drawn;
  const sort = screen.getByRole('switch', { name: 'Group by' }) as unknown as Drawn;
  const order = drawnOrder(screen.root as unknown as Drawn);
  expect(order.indexOf(overlay)).toBeGreaterThan(order.indexOf(search));
  expect(order.indexOf(overlay)).toBeGreaterThan(order.indexOf(sort));
  const above = StyleSheet.flatten(overlay.props.style as StyleProp<ViewStyle>).zIndex!;
  for (const z of [...zIndexes(search), ...zIndexes(sort)]) expect(z).toBeLessThan(above);
  expect(drawnOrder(overlay).some(node => node.props.tint === 'dark' && node.props.intensity === BLUR_INTENSITY)).toBe(true);
  const padding = () => StyleSheet.flatten(screen.getByTestId('home-list-scroll').props.contentContainerStyle as StyleProp<ViewStyle>).paddingTop as number;
  await fireEvent(overlay as never, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 120 } } });
  const bannered = padding();
  await act(async () => { connection.recover(); jest.advanceTimersByTime(16); });
  expect(screen.queryByTestId('banner-card')).not.toBeOnTheScreen();
  expect(padding()).toBe(bannered);
});

test('a reconnecting machine keeps its rows, gets a spinner pill after 2 s, then the offline warning after 10 s; a failed one keeps them too', async () => {
  const { gateway, connection } = await twoMachines();
  await act(async () => { gateway.simulateReconnect(); jest.advanceTimersByTime(16); });
  // 16 ms have passed since the drop.
  expect(screen.queryByLabelText('Reconnecting to Gateway')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 17); });
  expect(screen.queryByLabelText('Reconnecting to Gateway')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.getByLabelText('Reconnecting to Gateway')).toBeOnTheScreen();
  expect(screen.getByTestId('banner-spinner')).toBeOnTheScreen();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  expect(screen.queryByLabelText(/^Gateway is offline/)).not.toBeOnTheScreen();
  expect(rows('Write the guide')).toHaveLength(2);
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS - CONNECTING_SHOWN_AFTER_MS - 1); });
  expect(screen.queryByLabelText(/^Gateway is offline/)).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.getByLabelText(/^Gateway is offline\. Reconnecting/)).toBeOnTheScreen();
  expect(screen.queryByLabelText('Reconnecting to Gateway')).not.toBeOnTheScreen();
  expect(rows('Write the guide')).toHaveLength(2);
  expect(rows('Ship the cart')).toHaveLength(2);
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  expect(rows('Write the guide')).toHaveLength(2);
  expect(rows('Ship the cart')).toHaveLength(2);
});

// Root D27, mock projectsSheet. Defects: no machine tabs with two machines, an unreachable
// machine's projects offered under a heading that does not say why, or a machine heading without
// its icon or in a style other than the shared group label.
test('the projects sheet tabs the machines and lists an unreachable one as a quiet heading', async () => {
  const { connection } = await twoMachines();
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, All machines' }));
  await presentSheets();
  expect(screen.getByRole('radio', { name: 'All' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'Gateway' })).toBeDisabled();
  expect(screen.getByRole('header', { name: 'Demo' })).toHaveStyle(GROUP_LABEL_STYLE);
  expect(screen.getByRole('header', { name: 'Demo' }).parent!.queryAll(node => node.type === 'RNSVGSvgView')).toHaveLength(1);
  expect(screen.getByRole('header', { name: 'Gateway, Offline' })).toHaveStyle(GROUP_LABEL_STYLE);
  expect(screen.getByText('Gateway · Offline')).toBeOnTheScreen();
  expect(screen.getAllByRole('radio', { name: 'shop' })).toHaveLength(1);
});

// Plan D15. Defects: All projects leaves out pinned sessions or those of folders the user never
// added, which head no group, or counts a pinned session twice.
test('All projects counts every session once, pinned ones and those of folders the user never added included', async () => {
  const { scheduler, demo } = await twoMachines();
  const work = await demo.call('projects.open', { cwd: '/tmp/agent-work' });
  await demo.call('sessions.create', { projectId: work.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', initialMessage: { text: 'Build it' } });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, All machines' }));
  await presentSheets();
  expect(within(screen.getByRole('radio', { name: 'All projects' })).getByText('5')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Demo' }));
  expect(within(screen.getByRole('radio', { name: 'All projects' })).getByText('3')).toBeOnTheScreen();
  expect(screen.queryByRole('radio', { name: 'agent-work' })).not.toBeOnTheScreen();
});

// I2.3, root E25, D16. Defects: a project's label or archive from another app reaching Home only
// after a reconnect, or after another projects.list read.
test('a topic event changing only archived or label updates a mounted Home without reconnecting', async () => {
  const { scheduler, demo } = await twoMachines();
  const list = jest.spyOn(demo, 'call');
  const shop = (await demo.call('projects.list', {})).find(project => project.name === 'shop');
  list.mockClear();
  await demo.call('projects.update', { projectId: shop!.id, label: 'Storefront' });
  await settle(scheduler);
  expect(headers()).toEqual(['Pinned, 2 sessions', 'Storefront, 1 session', 'shop, 1 session']);
  await demo.call('projects.update', { projectId: shop!.id, archived: true });
  await settle(scheduler);
  expect(headers()).toEqual(['Pinned, 2 sessions', 'shop, 1 session']);
  expect(rows('Ship the cart')).toHaveLength(1);
  expect(list.mock.calls.filter(([method]) => method === 'projects.list')).toHaveLength(0);
});

// Root E26, D27. Defects: a pinned session whose project was archived staying in Pinned, or taking
// the other machine's equal session with it.
test('a pinned session of an archived project leaves Pinned', async () => {
  const { scheduler, demo } = await twoMachines();
  const docs = (await demo.call('projects.list', {})).find(project => project.name === 'docs')!;
  await demo.call('projects.update', { projectId: docs.id, archived: true });
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Pinned, 1 session' })).toBeOnTheScreen();
  expect(rows('Write the guide')).toHaveLength(1);
  expect(rows('Ship the cart')).toHaveLength(2);
});

// Root D27, E01. Defect: with a project picked, a machine that drops loses its rows (Pinned
// included) with no banner saying why.
// Owner rules 2026-11-02 (banners follow the scope). Defects: Home filtered to one machine warns
// about another whose rows it doesn't show, or stops warning about one whose Pinned rows it still lists.
test('with one machine picked, only the machines on screen get a banner', async () => {
  const { connection } = await twoMachines();
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, All machines' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'Demo' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'shop' }));
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.getByRole('button', { name: 'shop, Demo' })).toBeOnTheScreen();
  // Offline past its grace, Gateway keeps its Pinned row on screen, so its banner stays.
  await act(async () => { connection.drop(); jest.advanceTimersByTime(RECONNECT_GRACE_MS + 16); });
  expect(rows('Write the guide')).toHaveLength(2);
  expect(screen.getByLabelText(/^Gateway is offline/)).toBeOnTheScreen();
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  expect(rows('Write the guide')).toHaveLength(2);
  expect(screen.getByLabelText(/^Gateway is offline/)).toBeOnTheScreen();
});

// Root D19. Defect: a project sheet's machine rows (Notes, Automations, a note's scope) offer an
// unreachable machine, so a note moves there and fails on Done.
test("a project sheet's machine rows disable an unreachable machine", async () => {
  const { scheduler, connection } = await twoMachines();
  await act(async () => { connection.fail(); jest.advanceTimersByTime(16); });
  await act(async () => { (navigationRef.navigate as (name: string) => void)('Notes'); });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: /^All projects, / }));
  await presentSheets();
  expect(screen.getByRole('radio', { name: 'Gateway' })).toBeDisabled();
  expect(screen.getByRole('radio', { name: 'Demo' })).toBeEnabled();
});

// Root E02. Defect: a sheet acting on a machine stays open after that machine drops, so its next
// action fails without saying why.
test('a sheet for a machine closes with the reason when the machine drops', async () => {
  const { scheduler, gateway, connection } = await twoMachines();
  const shop = (await gateway.call('projects.list', {})).find(project => project.name === 'shop')!;
  await act(async () => { void openSheet('mascot', { machine: 'gateway', projectId: shop.id }); });
  await presentSheets();
  await settle(scheduler);
  expect(screen.getByRole('header', { name: 'Mascot' })).toBeOnTheScreen();
  await act(async () => { connection.fail(); });
  await presentSheets();
  expect(screen.queryByRole('header', { name: 'Mascot' })).not.toBeOnTheScreen();
  expect(screen.getByText('Closed: Gateway is offline')).toBeOnTheScreen();
});
