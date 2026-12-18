import 'expo';
import '../../app/runtime';
import { StyleSheet } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { EndReason, McpServer, McpServers } from '@minicode/protocol';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import * as machineList from '../../data/machineList';
import { loadPrefsSync, updatePrefs } from '../../data/prefs';
import { forgetSnapshots } from '../../data/machineSnapshots';
import { disposeMachineData } from '../../data/sourceData';
import { presentSheets, settle } from '../../testing/home';
import { serveDemo } from '../../testing/machines';
import { closeSheet } from '../../sheets/sheetContext';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/**
 * The demo machine, whose `mcp` topic for its home also lists an inline Claude server, a Claude
 * server that needs signing in, one that fails to connect, one awaiting approval and a project's
 * Claude server, with their health from the machine's listing as Claude prints it. With `holdHealth`, the pushes that bring health wait for `releaseHealth()`; `end(reason)`
 * ends the page's topic, as a machine that stops serving it.
 */
async function launch({ holdHealth = false } = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const calls: string[] = [];
  const inline: McpServer = { provider: 'claude', name: 'inline-tools', scope: 'inline', configPath: '', transport: 'stdio', enabled: true };
  const linear: McpServer = { provider: 'claude', name: 'linear', scope: 'user', configPath: '/Users/demo/.claude.json', transport: 'http', enabled: true };
  const tracker: McpServer = { provider: 'claude', name: 'tracker', scope: 'project', configPath: '/Users/demo/.mcp.json', transport: 'stdio', enabled: true };
  const sentry: McpServer = { provider: 'claude', name: 'sentry', scope: 'user', configPath: '/Users/demo/.claude.json', transport: 'http', enabled: true };
  const waiting: McpServer = { provider: 'claude', name: 'waiting', scope: 'user', configPath: '/Users/demo/.claude.json', transport: 'stdio', enabled: true };
  const listed = (value: McpServers): McpServers => ({ ...value, servers: [...value.servers,
    { ...inline, health: { state: 'connected', status: '✔ Connected' } }, { ...linear, health: { state: 'needsAuth', status: '! Needs authentication' } },
    { ...sentry, health: { state: 'failed', status: '✘ Failed to connect — HTTP 404' } },
    { ...waiting, health: { state: 'pending', status: '⏸ Pending approval (run `claude` to approve)' } }, tracker] });
  const held: (() => void)[] = [];
  let latest: SubscriptionHandlers<'mcp'> | undefined;
  serveDemo(Object.create(source, {
    call: { value: ((method, params, options) => { calls.push(method); return source.call(method, params, options); }) as HostDataSource['call'] },
    subscribe: { value: ((topic, params, handlers, options) => {
      if (topic !== 'mcp') return source.subscribe(topic, params, handlers, options);
      const mcp = handlers as unknown as SubscriptionHandlers<'mcp'>;
      latest = mcp;
      // The first answer is discovery's, before the machine's listing brings health.
      return source.subscribe('mcp', params as { cwd: string }, {
        ...mcp,
        snapshot: (value, cursor) => mcp.snapshot({ ...value, servers: [...value.servers, inline, linear, sentry, waiting, tracker] }, cursor),
        event: (value, cursor) => { if (holdHealth) held.push(() => mcp.event(listed(value), cursor)); else mcp.event(listed(value), cursor); },
      }, options);
    }) as HostDataSource['subscribe'] },
  }) as HostDataSource);
  await render(<App />);
  await settle(scheduler);
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page: 'mcp' }); });
  await settle(scheduler);
  return {
    scheduler, source, calls,
    releaseHealth: () => { holdHealth = false; for (const release of held.splice(0)) release(); },
    end: async (reason: EndReason) => { await act(async () => { latest?.end?.(reason); }); await settle(scheduler); },
  };
}
/** The open server sheet: from its title up to the view that holds its details. */
function sheetOf(name: string) {
  let node = screen.getByRole('header', { name });
  while (within(node).queryByText('Provider') === null) node = node.parent!;
  return within(node);
}
/** A server's row: the accessible element around its name. */
function rowOf(name: string) {
  let node = screen.getByText(name).parent!;
  while (node.props.accessible !== true && node.parent) node = node.parent;
  return within(node);
}

// Owner ruling (2026-10-13): the desktop manages MCP, the phone shows the machine's global servers;
// owner report (2026-10-13, no status for viky-voice or node_repl). Defects: a project's server
// listed as global, a row without a status (a Codex or OpenCode server has no health probe), the
// page title that disagrees with its Settings row, or a call that changes the machine.
test("lists the machine's global servers by provider, each with a status, under MCP servers", async () => {
  const { calls } = await launch();
  expect(screen.getByRole('header', { name: 'MCP servers' })).toBeOnTheScreen();
  expect(screen.getByText('Claude Code')).toBeOnTheScreen();
  expect(screen.getByText('Codex')).toBeOnTheScreen();
  expect(screen.getByText('OpenCode')).toBeOnTheScreen();
  expect(screen.queryByText('tracker')).not.toBeOnTheScreen();
  expect(screen.queryByText('docs')).not.toBeOnTheScreen();
  expect(rowOf('inline-tools').getByText('Connected')).toBeOnTheScreen();
  expect(rowOf('linear').getByText('Needs sign-in')).toBeOnTheScreen();
  expect(rowOf('reference').getByText('Enabled')).toBeOnTheScreen();
  expect(rowOf('issues').getByText('Disabled')).toBeOnTheScreen();
  expect(calls.filter(method => method.startsWith('mcp.'))).toEqual([]);
});

// Owner request (2026-10-13): "bring back the modal with details", no controls. Defects: a row
// that opens nothing, a sheet missing the status, provider, scope, transport or config file, or a
// sheet with Remove, Sign in or any other control.
test('a server opens a read-only sheet with its details and status', async () => {
  const world = await launch();
  await fireEvent.press(screen.getByRole('button', { name: 'linear, Needs sign-in' }));
  await presentSheets();
  await settle(world.scheduler);
  const sheet = sheetOf('linear');
  for (const text of ['Status', 'Needs sign-in', 'Provider', 'Claude Code', 'Scope', 'user', 'Transport', 'http', 'Config', '/Users/demo/.claude.json', 'Checked']) expect(sheet.getByText(text)).toBeOnTheScreen();
  expect(sheet.queryByText(/Needs authentication/)).not.toBeOnTheScreen();
  expect(sheet.queryAllByRole('button')).toEqual([]);
  expect(sheet.queryAllByRole('switch')).toEqual([]);
  expect(world.calls.filter(method => method.startsWith('mcp.'))).toEqual([]);
});

// Owner report (2026-10-13, MCP sat on its spinner) and backend 541159f3. Defects: the page waits
// for Claude's health before listing servers, or misses the health the machine pushes.
test("servers list from the machine's topic at once, and Claude's health arrives when pushed", async () => {
  const world = await launch({ holdHealth: true });
  expect(screen.queryByLabelText('Loading MCP servers')).not.toBeOnTheScreen();
  expect(screen.getByText('linear')).toBeOnTheScreen();
  expect(screen.getByText('reference')).toBeOnTheScreen();
  expect(screen.queryByText('Needs sign-in')).not.toBeOnTheScreen();
  await act(async () => { world.releaseHealth(); });
  await settle(world.scheduler);
  expect(screen.getByText('Needs sign-in')).toBeOnTheScreen();
});

// Merge of D53's kept data with the server sheet. Defects: an ended topic drops the health it had
// listed, so kept rows fall back to Checking, or a kept row stops opening its sheet.
test('an ended topic keeps each server with its status, and a kept row still opens its sheet', async () => {
  const world = await launch();
  await world.end('failed');
  expect(screen.getByText('MCP servers unavailable: the machine hit an error')).toBeOnTheScreen();
  expect(rowOf('linear').getByText('Needs sign-in')).toBeOnTheScreen();
  expect(rowOf('inline-tools').getByText('Connected')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'linear, Needs sign-in' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(sheetOf('linear').getByText('Needs sign-in')).toBeOnTheScreen();
});

// Owner (2026-10-13): "Double status in the MCP status modal, and 'Connected' with an emoji?"
// Defects: the status shown twice, as its label and as Claude's own words; the CLI's glyph shown;
// or a failure or a pending approval shown without what Claude said about it.
test("the sheet shows a server's status once, with what Claude added and no CLI glyph", async () => {
  const world = await launch();
  const open = async (name: string) => {
    await fireEvent.press(screen.getByRole('button', { name }));
    await presentSheets();
    await settle(world.scheduler);
  };
  await open('inline-tools, Connected');
  expect(sheetOf('inline-tools').getAllByText(/Connected/)).toHaveLength(1);
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await open('sentry, Failed');
  const failed = sheetOf('sentry');
  expect(failed.getByText('Failed')).toBeOnTheScreen();
  expect(failed.getByText('HTTP 404')).toBeOnTheScreen();
  expect(failed.queryByText(/Failed to connect/)).not.toBeOnTheScreen();
  expect(failed.queryByText(/[✔✓✘✗⚠]/)).not.toBeOnTheScreen();
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await open('waiting, Needs approval');
  const pending = sheetOf('waiting');
  expect(pending.getByText('run `claude` to approve')).toBeOnTheScreen();
  expect(pending.queryByText(/Pending approval|⏸/)).not.toBeOnTheScreen();
});

/** The scrolling page around `node`: whether it scrolls, and whether its content fills the space under the header. */
function pageOf(node: TestInstance) {
  let scroll: TestInstance | null = node;
  while (scroll && scroll.type !== 'RCTScrollView') scroll = scroll.parent;
  if (!scroll) throw new Error('not inside a scroll view');
  return { scrolls: scroll.props.scrollEnabled !== false, fills: StyleSheet.flatten(scroll.props.contentContainerStyle).flexGrow === 1 };
}
const setMachineState = (state: 'paired' | 'disconnected') => act(async () => { updatePrefs(prefs => ({ machines: prefs.machines.map(machine => ({ ...machine, state })) })); });

// Owner report (2026-10-13, iPhone, mac-pro disconnected): "another broken screen", a small
// "Disconnected from mac-pro / Sessions keep running on the machine. [Connect]" block at the top of
// Global MCP with empty space below. Defects: the offline state in a scrolling page instead of
// filling and holding it still, a sessions line on a page without sessions, or a second Connect.
test('a disconnected machine with no servers read is one centered state with Connect', async () => {
  await launch();
  const connect = jest.spyOn(machineList, 'connectMachine').mockImplementation(() => {});
  await setMachineState('disconnected');
  // The page opened again, with nothing read from the machine this run.
  await act(async () => { navigationRef.goBack(); forgetSnapshots('mock-local'); });
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page: 'mcp' }); });
  const state = screen.getByTestId('empty-unreachable');
  expect(pageOf(state)).toEqual({ scrolls: false, fills: true });
  expect(within(state).getByText('Disconnected from Demo')).toBeOnTheScreen();
  expect(screen.queryByText('Sessions keep running on the machine.')).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: 'Connect' })).toHaveLength(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Connect' }));
  expect(connect).toHaveBeenCalledWith('mock-local');
});

// Lane B rule (2026-11-02): a page that can still show cached data keeps it under its machine's
// banner and refreshes in place once the machine is back. Defects: the servers on screen vanish
// behind the offline state, the banner or its Connect is missing, or the page stays offline after.
test('servers on screen stay under the banner while the machine is disconnected, and the banner leaves once it is back', async () => {
  const { scheduler } = await launch();
  await setMachineState('disconnected');
  expect(screen.queryByTestId('empty-unreachable')).not.toBeOnTheScreen();
  expect(screen.getByLabelText(/^Disconnected from Demo/)).toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: 'Connect' })).toHaveLength(1);
  expect(pageOf(screen.getByRole('button', { name: /^linear, / }))).toEqual({ scrolls: true, fills: false });

  await setMachineState('paired');
  await settle(scheduler);
  expect(screen.queryByLabelText(/^Disconnected from Demo/)).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: /^linear, / })).toBeOnTheScreen();
});
