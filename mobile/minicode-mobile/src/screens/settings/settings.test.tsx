import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { StyleSheet, type ViewStyle } from 'react-native';
import { type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import type { HostProject } from '@minicode/protocol';
import { controlledConnection, MOCK_MACHINE, serveMachines } from '../../testing/machines';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync, prefsSnapshot } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { settleSheets } from '@minicode/modals/testing';
import { sheetFrames } from '../../testing/hostWire';
import { swipeBack } from '../../testing/navigation';
import { GROUP_LABEL_STYLE } from '../../testing/groupLabel';
import { space } from '../../theme/type';

afterEach(() => { disposeMachineData(MOCK_MACHINE); disposeMachineData(); });

it('a settings page keeps its content where it is while the floating banner shows over it', async () => {
  const { source, scheduler } = setup();
  const connection = controlledConnection(source);
  serveMachines({ [MOCK_MACHINE]: connection.source });
  await render(<App />);
  await settle(scheduler);
  await open(scheduler, 'SettingsPage', { page: 'worktrees' });
  const contentTop = () => {
    let node = screen.getByText('Delete merged worktrees').parent;
    while (node && node.type !== 'RCTScrollView') node = node.parent;
    return Number(StyleSheet.flatten(node!.props.contentContainerStyle).paddingTop);
  };
  const unbannered = contentTop();
  await act(async () => connection.setStatus({ kind: 'failed', reason: 'stopped', message: 'Offline' }));
  await settle(scheduler);
  await fireEvent(screen.getByTestId('banner-overlay'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 100 } } });
  expect(contentTop()).toBe(unbannered);
  await act(async () => connection.setStatus(source.status));
  await settle(scheduler);
  expect(contentTop()).toBe(unbannered);
});

it('on Settings › Chat a failed machine’s card floats just under the page header, outside the page content', async () => {
  const { source, scheduler } = setup();
  const connection = controlledConnection(source);
  serveMachines({ [MOCK_MACHINE]: connection.source });
  await render(<App />);
  await settle(scheduler);
  await open(scheduler, 'SettingsPage', { page: 'composer' });
  await act(async () => connection.setStatus({ kind: 'failed', reason: 'stopped', message: 'Offline' }));
  await settle(scheduler);
  const overlay = screen.getByTestId('banner-overlay');
  expect(within(overlay).getByTestId('banner-card')).toBeOnTheScreen();
  let band = screen.getByRole('header', { name: 'Chat' }).parent;
  const isBand = (style: ViewStyle | undefined) => style?.position === 'absolute' && style.top === 0 && typeof style.height === 'number';
  while (band && !isBand(StyleSheet.flatten(band.props.style))) band = band.parent;
  const bandHeight = Number(StyleSheet.flatten(band!.props.style).height);
  expect(bandHeight).toBeGreaterThan(0);
  expect(StyleSheet.flatten(overlay.props.style)).toMatchObject({ position: 'absolute', top: bandHeight + space.sm });
  const sending = screen.getByText('Sending');
  for (let node = overlay.parent; node; node = node.parent) expect(node.type).not.toBe('RCTScrollView');
  let page = sending.parent;
  while (page && page.type !== 'RCTScrollView') page = page.parent;
  expect(page).not.toBeNull();
  expect(within(page!).queryByTestId('banner-card')).toBeNull();
});

it('branch instructions keep multiline entry and day counts use a number pad', async () => {
  const { scheduler, source } = setup();
  await source.call('settings.set', { key: 'worktrees.branchNamingMode', value: 'custom' });
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'worktrees' });
  await openSheetRow('Branch naming instructions');
  expect(screen.getByRole('header', { name: 'Branch naming instructions' })).toBeOnTheScreen();
  const input = screen.getAllByLabelText('Branch naming instructions').find(node => typeof node.props.onChangeText === 'function')!;
  expect(input.props.multiline).toBe(true);
  await fireEvent.changeText(input, 'Use topic\nand issue');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('switch', { name: 'Delete inactive worktrees' }));
  await settle(scheduler);
  await openSheetRow('30 days');
  expect(screen.getByRole('header', { name: 'Delete inactive worktrees, days' })).toBeOnTheScreen();
  expect(screen.getAllByLabelText('Delete inactive worktrees, days').find(node => typeof node.props.onChangeText === 'function')!.props.keyboardType).toBe('number-pad');
});

it('Worktrees saves the picked machine policy and names ignored-file deletion', async () => {
  const { scheduler, calls, source } = setup();
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'worktrees' });
  await screen.findByLabelText('Delete merged worktrees');
  expect(screen.getByText('Normal')).toBeOnTheScreen();
  expect(screen.getByText('Advanced')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Advanced' })).toBeNull();
  expect(screen.getByRole('switch', { name: 'Keep worktrees with unpushed commits' })).toBeOnTheScreen();
  await act(async () => { fireEvent.press(screen.getByLabelText('Delete merged worktrees')); });
  await settle(scheduler);
  expect(calls.find(call => call.method === 'settings.set' && (call.params as { key?: string }).key === 'worktrees.deleteMerged'))
    .toMatchObject({ env: MOCK_MACHINE, params: { key: 'worktrees.deleteMerged', value: true } });
  expect((await source.call('settings.get', { keys: ['worktrees.deleteMerged'] })).values[0].value).toBe(true);
  const note = screen.getByText('Branches and session history are kept. Cleanup can delete ignored files, including .env.');
  const rowInset = (StyleSheet.flatten(screen.getByRole('button', { name: 'Keep worktrees with local changes' }).props.style) as { paddingHorizontal?: number }).paddingHorizontal;
  expect(rowInset).toBeGreaterThan(0);
  expect(StyleSheet.flatten(note.props.style)).toMatchObject({ paddingHorizontal: rowInset });
});

it('branch prefix saves through the rename sheet and keep-worktrees uses the custom choice sheet', async () => {
  const { scheduler, calls, source } = setup();
  await source.call('settings.set', { key: 'worktrees.branchNamingMode', value: 'static' });
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'worktrees' });
  await fireEvent.press(screen.getByRole('button', { name: 'Branch prefix' }));
  await sheetFrames();
  await act(async () => { settleSheets(); });
  expect(screen.getByRole('header', { name: 'Branch prefix' })).toBeOnTheScreen();
  await fireEvent.changeText(screen.getAllByLabelText('Branch prefix').find(node => typeof node.props.onChangeText === 'function')!, 'feature/');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(calls).toContainEqual({ method: 'settings.set', env: MOCK_MACHINE, params: { key: 'worktrees.branchPrefix', value: 'feature/' } });
  await fireEvent.press(screen.getByRole('button', { name: 'Keep worktrees with local changes' }));
  await sheetFrames();
  await act(async () => { settleSheets(); });
  expect(screen.getAllByRole('radio')).toHaveLength(3);
  await fireEvent.press(screen.getAllByRole('radio')[0]);
  await settle(scheduler);
  expect(calls.some(call => call.method === 'settings.set' && (call.params as { key: string }).key === 'worktrees.keepLocalChanges')).toBe(true);
});

it('Worktrees turns the inactive rule on with a switch that saves default days and shows them', async () => {
  const { scheduler, calls } = setup();
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'worktrees' });
  await screen.findByLabelText('Delete inactive worktrees');
  expect(screen.queryByLabelText('Delete inactive worktrees, days')).toBeNull();
  await act(async () => { fireEvent.press(screen.getByLabelText('Delete inactive worktrees')); });
  await settle(scheduler);
  expect(calls.find(call => call.method === 'settings.set' && (call.params as { key?: string }).key === 'worktrees.inactiveDays'))
    .toMatchObject({ params: { key: 'worktrees.inactiveDays', value: 30 } });
  expect(screen.getByRole('button', { name: '30 days' })).toBeOnTheScreen();
});

type Call = { method: string; params: unknown; env?: string };
/**
 * The demo mock as the one paired machine, with every call recorded; `before` may hold a call back
 * and `answer` replace its result. `others` are served beside it as more machines.
 */
function setup(before?: (call: Call) => Promise<void> | undefined, answer?: (call: Call) => unknown, others: (scheduler: ReturnType<typeof createManualScheduler>) => Record<string, HostDataSource> = () => ({})) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const calls: Call[] = [];
  const recorded: HostDataSource = {
    ...source,
    call: async (method, params, options) => {
      const call = { method, params, env: options?.env };
      calls.push(call);
      await before?.(call);
      const replaced = answer?.(call);
      return replaced === undefined ? source.call(method, params, options) : replaced as never;
    },
  };
  Object.defineProperty(recorded, 'status', { get: () => source.status });
  Object.defineProperty(recorded, 'outbox', { get: () => source.outbox });
  serveMachines({ [MOCK_MACHINE]: recorded, ...others(scheduler) }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  return { source, scheduler, calls };
}
async function settle(scheduler: ReturnType<typeof createManualScheduler>) {
  // The index batches its notifications on animation frames, which the test renderer runs as timeouts.
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
}
async function open(scheduler: ReturnType<typeof createManualScheduler>, name: string, params?: object) {
  await act(async () => { (navigationRef.navigate as (name: string, params?: object) => void)(name, params); });
  await settle(scheduler);
}
const adjust = (name: string, action: 'increment' | 'decrement') => act(async () => { fireEvent(screen.getByRole('adjustable', { name }), 'accessibilityAction', { nativeEvent: { actionName: action } }); });
/** What a relaunch reads back from the phone's preference files. */
async function reloaded() {
  let prefs!: ReturnType<typeof loadPrefsSync>;
  await act(async () => { prefs = loadPrefsSync(); });
  return prefs;
}
async function openSheetRow(name: string) {
  await act(async () => { fireEvent.press(screen.getByRole('button', { name })); });
  await sheetFrames();
  await act(async () => { settleSheets(); });
}

// D14, D80, root D28. Defects: a Notifications row that does nothing, a mockup row missing or out of
// its group, or a row that shows one machine's value on the root.
test('Settings lists the mockup rows with their values', async () => {
  const { scheduler } = setup();
  await render(<App />);
  await open(scheduler, 'Settings');
  expect(screen.getAllByRole('button').map(node => node.props.accessibilityLabel)).toEqual(['Machines', 'Accounts', 'Skills', 'Plugins', 'MCP servers', 'Projects', 'Worktrees', 'Chat', 'Notifications', 'Appearance', 'Archived']);
  expect(screen.queryByText('Feed')).not.toBeOnTheScreen();
  expect(screen.queryByRole('radio', { name: 'Projects' })).not.toBeOnTheScreen();
  expect(within(screen.getByRole('button', { name: 'Machines' })).queryByText('Demo')).not.toBeOnTheScreen();
  expect(screen.queryByText('Usage')).not.toBeOnTheScreen();
  expect(screen.queryByText('Steer')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'New sessions' })).not.toBeOnTheScreen();
  // D80: the mock scenario and unsent commands live on the machine pages.
  expect(screen.queryByRole('radio', { name: 'empty' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('header', { name: 'Unsent commands' })).not.toBeOnTheScreen();
});

// Root D21. Defects: an offline machine never badges the Machines row, the row names one machine,
// or the badge stays after Machines is opened.
test('Settings badges an offline machine until Machines is opened, without naming a machine', async () => {
  const { source, scheduler } = setup(undefined, undefined, scheduler => {
    const offline = Object.create(createMockHost({ scenario: 'empty', scheduler })) as HostDataSource;
    Object.defineProperty(offline, 'status', { value: { kind: 'failed', reason: 'stopped', message: 'Not reachable' } });
    Object.defineProperty(offline, 'onStatus', { value: () => () => {} });
    return { gateway: offline };
  });
  await render(<App />);
  await open(scheduler, 'Settings');
  expect(source.status.kind).toBe('open');
  const row = screen.getByRole('button', { name: 'Machines' });
  expect(within(row).queryByText('Gateway')).not.toBeOnTheScreen();
  expect(within(row).getByLabelText('Machines need attention')).toHaveStyle({ backgroundColor: deriveTheme(DEFAULT_APPEARANCE).needs });
  await fireEvent.press(row);
  await settle(scheduler);
  await swipeBack();
  expect(screen.queryByLabelText('Machines need attention')).not.toBeOnTheScreen();
});

// D08. Defect: the Home choice kept in memory only (lost on relaunch).
test('the Home choice is saved in the phone preferences', async () => {
  const { scheduler } = setup();
  await render(<App />);
  await settle(scheduler);
  expect(screen.getByRole('switch', { name: 'Group by' })).not.toBeChecked();
  expect(screen.getByRole('switch', { name: 'Group by' })).toHaveAccessibilityValue({ text: 'Project' });
  await fireEvent.press(screen.getByRole('switch', { name: 'Group by' }));
  expect(screen.getByRole('switch', { name: 'Group by' })).toBeChecked();
  expect(screen.getByRole('switch', { name: 'Group by' })).toHaveAccessibilityValue({ text: 'Priority' });
  expect(prefsSnapshot().prefs.homeView).toBe('priority');
  expect((await reloaded()).homeView).toBe('priority');
});

// Defects: previewing changes the whole app, or leaving loses the phone-local tint.
test('a slider previews on this page and applies the saved tint when leaving', async () => {
  const { scheduler, calls } = setup();
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'appearance' });
  expect(screen.getByTestId('appearance-page')).toHaveStyle({ backgroundColor: deriveTheme(DEFAULT_APPEARANCE).bg });
  await adjust('Hue', 'increment');
  await settle(scheduler);
  expect(screen.getByText('245')).toBeOnTheScreen();
  expect(screen.getByTestId('appearance-page')).toHaveStyle({ backgroundColor: deriveTheme({ ...DEFAULT_APPEARANCE, hue: 245 }).bg });
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_APPEARANCE);
  await adjust('Saturation', 'increment');
  await adjust('Background lightness', 'increment');
  await swipeBack();
  expect(prefsSnapshot().prefs.appearance).toEqual({ hue: 245, saturation: 5, lightness: 10, accent: null });
  expect((await reloaded()).appearance).toEqual({ hue: 245, saturation: 5, lightness: 10, accent: null });
  expect(calls.filter(call => call.method === 'client.document.set')).toEqual([]);
});

// D06. Defects: Reset leaves the accent or one knob, or only the saved tint and not the preview;
// swatches outside the shared picker grid's square cells.
test('the accent swatches save the tint and Reset restores DEFAULT_APPEARANCE', async () => {
  const { scheduler } = setup();
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'appearance' });
  expect(screen.getByRole('radio', { name: 'Accent default' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'Accent default' })).toHaveStyle({ flex: 1, aspectRatio: 1 });
  await adjust('Hue', 'decrement');
  await adjust('Saturation', 'increment');
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Accent #ec4899' })); });
  await settle(scheduler);
  expect((await reloaded()).appearance).toEqual({ hue: 235, saturation: 5, lightness: 9, accent: '#ec4899' });
  expect(screen.getByRole('radio', { name: 'Accent #ec4899' })).toBeChecked();
  await openSheetRow('Default');
  await fireEvent.press(screen.getByRole('button', { name: 'Yes' }));
  await act(async () => { settleSheets(); });
  expect((await reloaded()).appearance).toEqual(DEFAULT_APPEARANCE);
  expect(screen.getByRole('radio', { name: 'Accent default' })).toBeChecked();
  expect(screen.getByTestId('appearance-page')).toHaveStyle({ backgroundColor: deriveTheme(DEFAULT_APPEARANCE).bg });
});

// D08, D55. Defects: the background kind or strength not saved, or a strength outside 5-60%.
test('the chat background kind and strength are saved on this phone within 5 to 60 percent', async () => {
  const { scheduler } = setup();
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'appearance' });
  expect(screen.queryByRole('adjustable', { name: 'Strength' })).not.toBeOnTheScreen();
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Mascots' })); });
  expect(prefsSnapshot().prefs.chatBackground).toMatchObject({ kind: 'mascots', strength: 22 });
  for (let step = 0; step < 20; step++) await adjust('Strength', 'increment');
  await settle(scheduler);
  expect(screen.getByText('60%')).toBeOnTheScreen();
  expect(prefsSnapshot().prefs.chatBackground.strength).toBe(22);
  for (let step = 0; step < 40; step++) await adjust('Strength', 'decrement');
  await settle(scheduler);
  expect(screen.getByText('5%')).toBeOnTheScreen();
  expect((await reloaded()).chatBackground).toMatchObject({ kind: 'mascots', strength: 5 });
});

async function firstProject(source: ReturnType<typeof createMockHost>): Promise<HostProject> {
  return (await source.call('projects.list', {}))[0];
}

// Root D16. Defects: the pick saved anywhere but the project on its machine, a palette pick that
// keeps a stale custom color, the sheet not following the saved project, or mascots and colors
// outside the shared picker grid's square cells.
test('the Icon sheet saves the mascot and color on the project, and the sheet follows', async () => {
  const { source, scheduler } = setup();
  const project = await firstProject(source);
  await source.call('projects.update', { projectId: project.id, customColor: '#123456' });
  await render(<App />);
  await open(scheduler, 'Settings');
  await open(scheduler, 'SettingsPage', { page: 'projects' });
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: project.name })); });
  await settle(scheduler);
  await openSheetRow('Icon');
  for (const name of ['ghost', 'Color 3']) expect(screen.getByRole('radio', { name })).toHaveStyle({ flex: 1, aspectRatio: 1 });
  expect(screen.getByRole('header', { name: 'Color' })).toHaveStyle(GROUP_LABEL_STYLE);
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'ghost' })); });
  await settle(scheduler);
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Color 3' })); });
  await settle(scheduler);
  expect(await firstProject(source)).toMatchObject({ mascot: 'ghost', colorIndex: 3 });
  expect((await firstProject(source)).customColor).toBeUndefined();
  expect(screen.getByRole('radio', { name: 'ghost' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'Color 3' })).toBeChecked();
});

// Root D16. Defect: a second pick sent while the first is out overwrites it or is dropped.
test('rapid mascot and color picks keep both choices while the first write is delayed', async () => {
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  let first = true;
  const { source, scheduler } = setup(call => {
    if (call.method !== 'projects.update' || !first) return undefined;
    first = false;
    return held;
  });
  await render(<App />);
  await open(scheduler, 'SettingsPage', { page: 'projects' });
  const project = (await source.call('projects.list', {}))[0];
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: project.name })); });
  await settle(scheduler);
  await openSheetRow('Icon');
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'ghost' })); });
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Color 3' })); });
  await settle(scheduler);
  await act(async () => { release(); await held; });
  await settle(scheduler);
  expect(await firstProject(source)).toMatchObject({ mascot: 'ghost', colorIndex: 3 });
  expect(screen.getByRole('radio', { name: 'ghost' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'Color 3' })).toBeChecked();
});

// R9. Defect: the Archived row showing no count, or counting sessions that are not archived.
test('the Archived row shows how many sessions are archived on the machine', async () => {
  const { source, scheduler } = setup();
  const { sessionId } = await source.call('sessions.create', { projectId: 'project-notes', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await source.call('sessions.send', { sessionId, text: 'Archive me' });
  scheduler.advance(360);
  await source.call('sessions.update', { projectId: 'project-notes', sessionId, archived: true, stopWorking: true });
  scheduler.advance(10);
  // The demo fixture archives one session of its own; sessions without a turn never count (D62).
  const rows = (await Promise.all((await source.call('projects.list', {})).map(project => source.call('sessions.list', { projectId: project.id })))).flat();
  expect(rows.filter(row => row.archived && row.latestTurn).map(row => row.id).sort()).toEqual([sessionId, 'session-9'].sort());
  await render(<App />);
  await open(scheduler, 'Settings');
  expect(within(screen.getByRole('button', { name: 'Archived' })).getByText('2')).toBeOnTheScreen();
});

// Owner (2026-10-13): one group label across Settings. Defect: a page keeps a label of its own, at
// another size or color than the shared group label (a row title's size, the label color).
test('every Settings page labels its groups with the shared group label', async () => {
  const { scheduler } = setup();
  await render(<App />);
  await settle(scheduler);
  const pages: [string, object, string[]][] = [
    ['SettingsPage', { page: 'mcp' }, ['Codex', 'OpenCode']],
    ['SettingsPage', { page: 'projects' }, ['Add a project']],
    ['SettingsPage', { page: 'composer' }, ['Sending', 'New chats', 'Sessions']],
    ['SettingsPage', { page: 'appearance' }, ['Color', 'Chat background', 'Orb style']],
  ];
  for (const [route, params, labels] of pages) {
    await open(scheduler, route, params);
    for (const name of labels) expect(screen.getByRole('header', { name })).toHaveStyle(GROUP_LABEL_STYLE);
    await swipeBack(); await settle(scheduler);
  }
});
