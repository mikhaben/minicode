import { act, fireEvent, render, within } from '@testing-library/react-native';
import { AppState, StyleSheet } from 'react-native';
import { settleSheets } from '@minicode/modals/testing';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { MachineAccess } from '@minicode/client';
import type { HostModelCatalog, McpServers, PermissionsReport, SkillList } from '@minicode/protocol';
import { createLiveRuntime } from '../app/source';
import { FACE_COLORS, SHAPES } from '@minicode/minibot';
import { LiveApp } from './LiveApp';

type Served = { 'backend.permissions'?: PermissionsReport | Error; mcp?: McpServers; skills?: SkillList };
async function fixture({ synthetic = false, served = {}, onboarded = true, files = {}, antigravityError }: { synthetic?: boolean; served?: Served; onboarded?: boolean; files?: Record<string, string>; antigravityError?: string } = {}) {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile' });
  scheduler.advance(0);
  // An access that isn't the machine's new-chat default, so a configure that drops the home's own shows.
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'auto-accept-edits' });
  await host.call('minibot.profile.update', { onboarded });
  const reads: { topic: string; params: unknown; env: string }[] = [], listEnds: ((reason: 'failed') => void)[] = [];
  const modelChanges = new Set<() => void>();
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => {
    reads.push({ topic, params, env });
    if (topic === 'sessions.list') listEnds.push(reason => handlers.end?.(reason, undefined));
    const value = (served as Record<string, unknown>)[topic];
    if (value === undefined) {
      const subscription = host.subscribe(topic, params, handlers, { ...options, env });
      if (topic !== 'models.changed') return subscription;
      const changed = () => (handlers.event as (value: { harnesses: string[] }, cursor: string) => void)({ harnesses: ['antigravity'] }, '1');
      modelChanges.add(changed);
      return { ...subscription, close() { modelChanges.delete(changed); subscription.close(); } };
    }
    queueMicrotask(() => { if (value instanceof Error) handlers.error?.({ code: 'unavailable', message: value.message, retryable: true, uncertain: false }); else (handlers.snapshot as (value: unknown, cursor: string) => void)(value, '1'); });
    return { close() {}, restart() {}, input() {} };
  } };
  const actual = host.call.bind(host), calls = jest.spyOn(host, 'call');
  let failure: { method: string; error: Error } | undefined;
  calls.mockImplementation((async (method, params, options) => {
    if (failure?.method === method) { const error = failure.error; failure = undefined; throw error; }
    const file = method === 'files.readText' ? files[(params as { path: string }).path] : undefined;
    if (file !== undefined) return { content: file } as never;
    if (method === 'models.list' && antigravityError && (params as { harnesses?: string[] }).harnesses?.includes('antigravity')) {
      return { models: {}, errors: { antigravity: antigravityError } };
    }
    const value = await actual(method, params, options);
    // A second Claude model, so the home's model can change within its harness.
    const catalog = value as HostModelCatalog;
    if (method !== 'models.list' || !catalog.models.claude) return value;
    return { ...catalog, models: { ...catalog.models, claude: [...catalog.models.claude, { id: 'claude:sonnet-5', harness: 'claude', name: 'Claude Sonnet 5', settings: [{ id: 'effort', label: 'Reasoning', kind: 'select', value: 'low', options: [{ value: 'low', label: 'Low' }, { value: 'high', label: 'High' }] }] }] } };
  }) as typeof host.call);
  const runtime = createLiveRuntime({ host, machines, synthetic, preference: { read: async () => null, write: async () => {} },
    machineList: { getSnapshot: () => machineSnapshot, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  async function flush() { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); }
  await flush(); await flush();
  return { view, runtime, host, scheduler, home, calls, reads, listEnds, flush,
    recoverAntigravity() { antigravityError = undefined; for (const change of modelChanges) change(); },
    fail(method: string, error: Error) { failure = { method, error }; } };
}
type Fixture = Awaited<ReturnType<typeof fixture>>;
const machineSnapshot = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

async function navigationSettled() { await act(async () => jest.advanceTimersByTime(1000)); }
async function openSettings(f: Fixture) { await fireEvent.press(f.view.getByRole('button', { name: 'Settings' })); await navigationSettled(); }
async function settings(f: Fixture, page: string) {
  await openSettings(f);
  await fireEvent.press(f.view.getByRole('button', { name: page })); await navigationSettled(); await f.flush();
}
const PREVIEW_PAGES = ['Memory', 'Approvals'];

// R5. Defect: a live machine shows settings that save nothing, as if they were real.
test('live settings list only the pages a machine serves and render no preview marks on them', async () => {
  const f = await fixture();
  await openSettings(f);
  for (const name of ['Routines', 'MCP servers', 'Skills', 'Chats', 'Appearance', 'Engine', 'Accounts', 'Machines']) expect(f.view.getByRole('button', { name })).toBeOnTheScreen();
  for (const name of [...PREVIEW_PAGES, 'Plugins', 'Permissions']) expect(f.view.queryByRole('button', { name })).toBeNull();
  await f.view.unmount();
  for (const name of ['Customize Mini', 'Routines', 'MCP servers', 'Skills', 'Chats', 'Engine', 'Accounts', 'Machines']) {
    const page = await fixture();
    await settings(page, name);
    expect({ name, marks: [...page.view.queryAllByText(/Not saved/), ...page.view.queryAllByLabelText(/preview/i)].length }).toEqual({ name, marks: 0 });
    if (name === 'Chats') expect(page.view.queryByText('Cards')).toBeNull();
    await page.view.unmount();
  }
});
// Defect: the Appearance toggle writes nothing, or reads off on a source that keeps no choice.
test('Appearance turns Show model picker off and on', async () => {
  const f = await fixture();
  let shown = true;
  Object.assign(f.runtime, { modelPicker: { shown: () => shown, set(next: boolean) { shown = next; }, subscribe: () => () => {} } });
  await settings(f, 'Appearance');
  expect(f.view.getByRole('switch', { name: 'Show model picker' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('switch', { name: 'Show model picker' }));
  expect(shown).toBe(false);
  await f.view.unmount();
});
test('a synthetic source still shows every preview page and control', async () => {
  const f = await fixture({ synthetic: true });
  await openSettings(f);
  for (const name of PREVIEW_PAGES) expect(f.view.getByRole('button', { name })).toBeOnTheScreen();
  await f.view.unmount();
  for (const [name, control] of [['Memory', 'Learn from our chats'], ['Chats', 'Summarize older messages'], ['Chats', 'Cards']]) {
    const page = await fixture({ synthetic: true });
    await settings(page, name);
    expect(page.view.getAllByText(/Not saved/).length).toBeGreaterThan(0);
    expect(page.view.getAllByText(control).length).toBeGreaterThan(0);
    await page.view.unmount();
  }
});

const servers: McpServers = { checkedAt: 1, servers: [
  { provider: 'claude', name: 'docs', scope: 'project', configPath: '/synthetic/project/.mcp.json', transport: 'stdio', enabled: true },
  { provider: 'claude', name: 'calendar', scope: 'user', configPath: '/synthetic/.claude.json', transport: 'http', enabled: true, health: { state: 'needsAuth', status: '! Needs authentication' } },
  { provider: 'codex', name: 'calendar', scope: 'user', configPath: '/synthetic/.codex/config.toml', transport: 'stdio', enabled: true },
] };
test("MCP servers lists only the engine's user servers without harness labels or marks", async () => {
  const f = await fixture({ served: { mcp: servers } });
  await settings(f, 'MCP servers');
  expect(f.reads.filter(read => read.topic === 'mcp')).toEqual([{ topic: 'mcp', params: { cwd: f.home.cwd }, env: 'a' }]);
  expect(f.view.queryByText('docs')).toBeNull();
  expect(f.view.getAllByText('calendar')).toHaveLength(1);
  expect(f.view.getByText('http')).toBeOnTheScreen();
  expect(f.view.queryByText(/Claude Code ·|Codex ·/)).toBeNull();
  expect(f.view.queryByLabelText('Claude Code')).toBeNull();
  expect(f.view.getByText('Needs sign-in')).toBeOnTheScreen();
  expect(f.view.queryByText('Enabled')).toBeNull();
  expect(f.view.queryByText('Connected')).toBeNull();
  expect(f.view.queryByRole('button', { name: /Allow|Add/ })).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Refresh' })); await f.flush();
  expect(f.calls.mock.calls.filter(([method]) => method === 'mcp.refresh').map(([, params, options]) => [params, options])).toEqual([[{ cwd: f.home.cwd }, { env: 'a' }]]);
  await act(async () => { await f.host.call('sessions.configure', { sessionId: f.home.sessionId, harness: 'codex', model: 'codex:test', runtimeMode: 'supervised' }); }); await f.flush();
  expect(f.view.getByText('stdio')).toBeOnTheScreen();
  expect(f.view.queryByText('Needs sign-in')).toBeNull();
  await act(async () => { await f.host.call('minibot.profile.update', { onboarded: false }); }); await f.flush();
  expect(f.view.getAllByText('calendar')).toHaveLength(2);
  expect(f.view.getByText('Claude Code · http')).toBeOnTheScreen();
  expect(f.view.getByText('Codex · stdio')).toBeOnTheScreen();
  await f.view.unmount();
});
// R2. Defect: an empty machine reads as still loading, or a list the daemon cut short reads as complete.
test('MCP servers and Skills say when a machine has none, and when its skill list was cut short', async () => {
  const f = await fixture();
  await settings(f, 'MCP servers');
  expect(f.view.getByText('No MCP servers')).toBeOnTheScreen();
  await f.view.unmount();
  const skills: SkillList = { truncated: true, maxSkills: 2, skills: [
    { name: 'review', description: 'Review changes.', path: '/synthetic/.agents/skills/review/SKILL.md', scope: 'user', harnesses: ['claude', 'codex', 'pi'] },
    { name: 'pi-only', description: '', path: '/synthetic/pi/only/SKILL.md', scope: 'user', harnesses: ['pi'] },
  ] };
  const g = await fixture({ served: { skills } });
  await settings(g, 'Skills');
  expect(g.view.getByText('review')).toBeOnTheScreen();
  expect(g.view.queryByText(/Claude Code ·|Codex · Pi/)).toBeNull();
  expect(g.view.queryByText('pi-only')).toBeNull();
  expect(g.view.getByText('Showing the first 2 skills')).toBeOnTheScreen();
  await act(async () => { await g.host.call('sessions.configure', { sessionId: g.home.sessionId, harness: 'pi', model: 'pi:test', runtimeMode: 'supervised' }); }); await g.flush();
  expect(g.view.getByText('pi-only')).toBeOnTheScreen();
  expect(g.view.queryByText('Claude Code · Codex · Pi')).toBeNull();
  await g.view.unmount();
});
test('a skill row shows its name and description and opens its SKILL.md from its machine', async () => {
  const path = '/synthetic/.agents/skills/review/SKILL.md';
  const skills: SkillList = { truncated: false, skills: [{ name: 'review', description: 'Review changes.', path, scope: 'user', harnesses: ['claude', 'codex'] }] };
  const f = await fixture({ served: { skills }, files: { [path]: '---\nname: review\ndescription: Read the diff first.\nmodel: opus\n---\n# Steps\n\nCheck the tests.\n' } });
  await settings(f, 'Skills');
  await act(async () => { await f.host.call('minibot.profile.update', { onboarded: false }); }); await f.flush();
  expect(f.view.getByText('Review changes.')).toBeOnTheScreen();
  expect(f.view.queryByText('Claude Code · Codex')).toBeNull();
  f.fail('files.readText', new Error('Synthetic read failed'));
  await fireEvent.press(f.view.getByRole('button', { name: 'review' })); await sheetOpened(); await f.flush();
  expect(f.calls.mock.calls.filter(([method]) => method === 'files.readText').map(([, params, options]) => [params, options?.env])).toEqual([[{ path }, 'a']]);
  expect(f.view.getByText('Couldn’t read review: Synthetic read failed')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Try again' })); await f.flush();
  expect(f.view.queryByText(/Synthetic read failed/)).toBeNull();
  expect(f.view.getByText('Claude Code · Codex')).toBeOnTheScreen();
  expect(f.view.getByText('Read the diff first.')).toBeOnTheScreen();
  expect(f.view.getByText('model: opus')).toBeOnTheScreen();
  expect(f.view.getByText('Steps')).toBeOnTheScreen();
  expect(f.view.getByText('Check the tests.')).toBeOnTheScreen();
  expect(f.view.queryByText(/name: review/)).toBeNull();
  await f.view.unmount();
});
test('an MCP server row opens what its machine reports about that server', async () => {
  const f = await fixture({ served: { mcp: servers } });
  await settings(f, 'MCP servers');
  await act(async () => { await f.host.call('minibot.profile.update', { onboarded: false }); }); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: 'calendar, Enabled' })); await sheetOpened(); await f.flush();
  for (const text of ['Status', 'Provider', 'Codex', 'Scope', 'user', 'Transport', 'Config', '/synthetic/.codex/config.toml']) expect(f.view.getAllByText(text).length).toBeGreaterThan(0);
  expect(f.view.queryByText('/synthetic/.claude.json')).toBeNull();
  expect(f.view.queryByText('Checked')).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Close' })); await act(async () => settleSheets());
  await fireEvent.press(f.view.getByRole('button', { name: 'calendar, Needs sign-in' })); await sheetOpened(); await navigationSettled();
  expect(f.view.getByText('/synthetic/.claude.json')).toBeOnTheScreen();
  expect(f.view.getByText('Checked')).toBeOnTheScreen();
  expect(f.view.getAllByText('Needs sign-in').length).toBeGreaterThan(1);
  await f.view.unmount();
});
// R1. Defect: a phone has no way to see why a Mac's agents can't start until a turn fails, or tells the owner to open Minicode.
test("Permissions shows a Mac's Full Disk Access, its helper and path, with instructions and no opener", async () => {
  const f = await fixture({ served: { 'backend.permissions': { platform: 'darwin', executable: '/Synthetic/Helper Apps/Minicode Host.app/Contents/MacOS/minicode-host', listedAs: 'Minicode Host', fullDiskAccess: 'off' } } });
  await settings(f, 'Permissions');
  expect(f.view.getByText('Minicode Host')).toBeOnTheScreen();
  expect(f.view.getByText('Off')).toBeOnTheScreen();
  expect(f.view.getByText(/Minicode Host doesn’t have Full Disk Access on Synthetic Mac/)).toBeOnTheScreen();
  expect(f.view.getByText('/Synthetic/Helper Apps/Minicode Host.app')).toBeOnTheScreen();
  expect(f.view.queryByText(/open Minicode/i)).toBeNull();
  expect(f.view.queryByRole('button', { name: 'Open System Settings' })).toBeNull();
  await f.view.unmount();
});
test("a failed reread of a Mac's permissions reads unknown, keeping the helper and path but no denial", async () => {
  const returned: ((state: string) => void)[] = [];
  jest.spyOn(AppState, 'addEventListener').mockImplementation((event, listener) => { if (event === 'change') returned.push(listener as (state: string) => void); return { remove() {} }; });
  const served: Served = { 'backend.permissions': { platform: 'darwin', executable: '/Synthetic/Helper Apps/Minicode Host.app/Contents/MacOS/minicode-host', listedAs: 'Minicode Host', fullDiskAccess: 'off' } };
  const f = await fixture({ served });
  await settings(f, 'Permissions');
  expect(f.view.getByText(/Minicode Host doesn’t have Full Disk Access on Synthetic Mac/)).toBeOnTheScreen();
  served['backend.permissions'] = new Error('Permissions unavailable');
  await act(async () => { for (const listener of returned) listener('active'); });
  await navigationSettled();
  expect(f.view.getByText('Permissions unavailable')).toBeOnTheScreen();
  expect(f.view.getByText('Unknown')).toBeOnTheScreen();
  expect(f.view.queryByText('Off')).toBeNull();
  expect(f.view.queryByText(/doesn’t have Full Disk Access/)).toBeNull();
  expect(f.view.getByText('Minicode Host')).toBeOnTheScreen();
  expect(f.view.getByText('/Synthetic/Helper Apps/Minicode Host.app')).toBeOnTheScreen();
  await f.view.unmount();
});

async function sheetOpened() { await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets()); }

test('Delete all archived waits for the danger confirmation and Cancel keeps every chat', async () => {
  const f = await fixture();
  const ids: string[] = [];
  for (const title of ['Archived one', 'Archived two']) {
    const row = await f.host.call('sessions.create', { projectId: f.home.projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
    ids.push(row.sessionId);
    await f.host.call('sessions.send', { sessionId: row.sessionId, text: 'Real request' });
    await f.host.call('sessions.cancel', { sessionId: row.sessionId });
    await f.host.call('sessions.update', { projectId: f.home.projectId, sessionId: row.sessionId, title, archived: true });
  }
  await settings(f, 'Chats');
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete all on Synthetic Mac' })); await sheetOpened();
  expect(f.view.getByText('Delete all archived chats?')).toBeOnTheScreen();
  expect(f.view.getByText('They’re gone for good. This can’t be undone.')).toBeOnTheScreen();
  expect(f.calls.mock.calls.filter(([method]) => method === 'sessions.delete')).toEqual([]);
  await fireEvent.press(f.view.getByRole('button', { name: 'Cancel' })); await act(async () => settleSheets()); await f.flush();
  expect(f.view.getByText('Archived one')).toBeOnTheScreen();
  expect(f.view.getByText('Archived two')).toBeOnTheScreen();
  expect(f.calls.mock.calls.filter(([method]) => method === 'sessions.delete')).toEqual([]);
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete all on Synthetic Mac' })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete all' })); await act(async () => settleSheets()); await f.flush();
  expect(f.view.queryByText('Archived one')).toBeNull();
  expect(f.view.queryByText('Archived two')).toBeNull();
  expect(f.calls.mock.calls.filter(([method]) => method === 'sessions.delete').map(([, params]) => (params as { sessionId: string }).sessionId).sort()).toEqual([...ids].sort());
  await f.view.unmount();
});

test('a chat list the machine ends is the island with Retry, which loads it again (Defects: the raw end reason printed on Chats, nothing said, or no way to load it again)', async () => {
  const f = await fixture();
  const row = await f.host.call('sessions.create', { projectId: f.home.projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await f.host.call('sessions.send', { sessionId: row.sessionId, text: 'Real request' });
  await f.host.call('sessions.cancel', { sessionId: row.sessionId });
  await f.host.call('sessions.update', { projectId: f.home.projectId, sessionId: row.sessionId, title: 'Archived one', archived: true });
  await settings(f, 'Chats');
  const before = f.listEnds.length;
  await act(async () => { f.listEnds.at(-1)!('failed'); });
  await f.flush();
  expect(f.view.getByText('Couldn’t load chats from Synthetic Mac')).toBeOnTheScreen();
  expect(f.view.getByText('The machine hit an error.')).toBeOnTheScreen();
  expect(f.view.queryByText(/unavailable|failed/)).toBeNull();
  expect(f.view.getByText('Archived one')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry' }));
  await f.flush(); await f.flush();
  expect(f.listEnds.length).toBe(before + 1);
  expect(f.view.queryByText('Couldn’t load chats from Synthetic Mac')).toBeNull();
  await f.view.unmount();
});

const configures = (f: Fixture) => f.calls.mock.calls.filter(([method]) => method === 'sessions.configure').map(([, params]) => params);
async function pickModel(f: Fixture, row: RegExp, tab: string, model: string) {
  await fireEvent.press(f.view.getByRole('button', { name: row })); await sheetOpened(); await f.flush();
  await fireEvent.press(f.view.getByRole('tab', { name: tab }));
  await fireEvent.press(f.view.getByRole('radio', { name: model })); await act(async () => jest.advanceTimersByTime(250)); await act(async () => settleSheets()); await f.flush();
}
async function switchTo(f: Fixture, answer: 'Switch' | 'Cancel') {
  await pickModel(f, /^Model: /, 'Codex', 'GPT-5.4');
  expect(f.view.getByText('Switch Mini to Codex?')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: answer })); await act(async () => jest.advanceTimersByTime(250)); await f.flush();
}

test('a failed CLI is omitted from the model sheet until the machine rediscovers it', async () => {
  const message = "Antigravity isn't signed in on this machine.";
  const f = await fixture({ antigravityError: message });
  await settings(f, 'Engine');
  expect(f.view.queryByText(message)).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' }));
  await sheetOpened(); await f.flush();
  expect(f.view.getByRole('radio', { name: 'Claude Opus 5.5' })).toBeOnTheScreen();
  await act(async () => f.host.simulateReconnect());
  expect(f.view.getByRole('radio', { name: 'Claude Opus 5.5' })).toBeOnTheScreen();
  await f.flush();
  expect(f.view.getByRole('radio', { name: 'Claude Opus 5.5' })).toBeOnTheScreen();
  expect(f.view.queryByText(message)).toBeNull();
  expect(f.view.queryByRole('tab', { name: 'Antigravity' })).toBeNull();
  await act(async () => f.recoverAntigravity());
  await f.flush();
  expect(f.view.getByRole('tab', { name: 'Antigravity' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('tab', { name: 'Claude Code' }));
  expect(f.view.queryByText(message)).toBeNull();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Claude Sonnet 5' }));
  await act(async () => jest.advanceTimersByTime(250)); await act(async () => settleSheets()); await f.flush();
  expect(configures(f)).toEqual([expect.objectContaining({ harness: 'claude', model: 'claude:sonnet-5' })]);
  await f.view.unmount();
});

test("a different agent's catalog failure does not block sending in a Claude chat", async () => {
  const message = "Antigravity isn't signed in on this machine.";
  const f = await fixture({ antigravityError: message });
  expect(f.view.queryByText(message)).toBeNull();
  await fireEvent.changeText(f.view.getByTestId('live-composer'), 'Send from Claude');
  await act(async () => f.host.simulateReconnect());
  expect(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  await f.flush();
  expect(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Send' })).toBeEnabled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' }));
  await f.flush();
  expect(f.calls.mock.calls.filter(([method]) => method === 'sessions.send')).toEqual([
    ['sessions.send', expect.objectContaining({ sessionId: f.home.sessionId, text: 'Send from Claude' }), expect.anything()],
  ]);
  await f.view.unmount();
});

// R6, composer mock 10 · Grows. Defects: the configure drops the home's access, targets another session, a harness
// switch goes through unasked, or leaves the home titled "<harness> · <title>".
test('Engine reconfigures the home from the model sheet and Effort, asking before another harness', async () => {
  const f = await fixture();
  await settings(f, 'Engine');
  expect(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Effort: High' })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Low' })); await act(async () => settleSheets()); await f.flush();
  expect(f.view.getByRole('button', { name: 'Effort: Low' })).toBeOnTheScreen();
  await pickModel(f, /^Model: /, 'Claude Code', 'Claude Sonnet 5');
  expect(f.view.getByRole('button', { name: 'Model: Claude Sonnet 5' })).toBeOnTheScreen();
  expect(configures(f)).toEqual([
    { sessionId: f.home.sessionId, harness: 'claude', model: 'claude:opus-5-5', modelSettings: { effort: 'low' }, runtimeMode: 'auto-accept-edits' },
    { sessionId: f.home.sessionId, harness: 'claude', model: 'claude:sonnet-5', modelSettings: { effort: 'low' }, runtimeMode: 'auto-accept-edits' },
  ]);
  await switchTo(f, 'Cancel');
  expect(configures(f)).toHaveLength(2);
  await switchTo(f, 'Switch');
  expect(f.view.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  expect(configures(f)[2]).toEqual({ sessionId: f.home.sessionId, harness: 'codex', model: 'codex:gpt-5.4', modelSettings: {}, runtimeMode: 'auto-accept-edits' });
  const writes = f.calls.mock.calls.filter(([method]) => method === 'sessions.configure' || method === 'minibot.profile.update').map(([method, params]) => [method, params]);
  expect(writes.slice(-2)).toEqual([['sessions.configure', configures(f)[2]], ['minibot.profile.update', { name: 'Mini' }]]);
  await f.view.unmount();
});
test('Engine shows a refused change inline and keeps the home agent', async () => {
  const f = await fixture();
  await settings(f, 'Engine');
  f.fail('sessions.configure', new Error('1 background task is running; this change restarts the agent. Stop them or wait.'));
  await switchTo(f, 'Switch');
  expect(f.view.getByText('1 background task is running; this change restarts the agent. Stop them or wait.')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  expect(f.calls.mock.calls.filter(([method]) => method === 'minibot.profile.update')).toEqual([]);
  await f.view.unmount();
});
// Backend D358. Defects: side chats get their own model while "Same as Mini" is on, the switch saves nothing, the own
// model keeps Mini's settings across harnesses, or turning the switch back on leaves the old agent stored.
test('Engine keeps side chats on Mini until Same as Mini is off, then on their own model', async () => {
  const f = await fixture();
  await settings(f, 'Engine');
  expect(f.view.queryByRole('button', { name: /^Side chat model: / })).toBeNull();
  await fireEvent.press(f.view.getByRole('switch', { name: 'Side chats use the same model as Mini' })); await f.flush();
  await pickModel(f, /^Side chat model: /, 'Codex', 'GPT-5.4');
  expect(f.view.getByRole('button', { name: 'Side chat model: GPT-5.4' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('switch', { name: 'Side chats use the same model as Mini' })); await f.flush();
  expect(f.view.queryByRole('button', { name: /^Side chat model: / })).toBeNull();
  expect(updates(f)).toEqual([
    { sideChatAgent: { harness: 'claude', model: 'claude:opus-5-5', modelSettings: {} } },
    { sideChatAgent: { harness: 'codex', model: 'codex:gpt-5.4', modelSettings: {} } },
    { sideChatAgent: null },
  ]);
  expect(configures(f)).toEqual([]);
  await f.view.unmount();
});

test('Engine shows an available side chat model without replacing the stored preference', async () => {
  const f = await fixture({ antigravityError: 'Provider unavailable' });
  const sideChatAgent = { harness: 'antigravity', model: 'antigravity:gemini-3.5-pro', modelSettings: {} };
  await act(async () => { await f.host.call('minibot.profile.update', { sideChatAgent }); });
  await settings(f, 'Engine');
  expect(f.view.getByRole('button', { name: 'Side chat model: Claude Opus 5.5' })).toBeOnTheScreen();
  expect(updates(f)).toEqual([{ sideChatAgent }]);
  await act(async () => f.recoverAntigravity());
  await f.flush();
  expect(f.view.getByRole('button', { name: 'Side chat model: Gemini 3.5 Pro' })).toBeOnTheScreen();
  expect(updates(f)).toEqual([{ sideChatAgent }]);
  expect(configures(f)).toEqual([]);
  await f.view.unmount();
});

// Backend model-fallback plan D400. Defects: Add saves nothing the machine's turns fall back to, a removal saves the
// wrong list, or the list is kept on this phone instead of the machine.
test('Engine adds and removes the machine backup models', async () => {
  const f = await fixture();
  await settings(f, 'Engine');
  const saves = () => f.calls.mock.calls.filter(([method, params]) => method === 'settings.set' && (params as { key: string }).key === 'models.fallbacks').map(([, params, options]) => [params, options]);
  await pickModel(f, /^Add backup model/, 'Codex', 'GPT-5.4');
  expect(f.view.getByRole('button', { name: 'Backup 1: GPT-5.4' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Backup 1: GPT-5.4' })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Remove' })); await act(async () => settleSheets()); await f.flush();
  expect(f.view.queryByRole('button', { name: /^Backup 1: / })).toBeNull();
  expect(saves()).toEqual([
    [{ key: 'models.fallbacks', value: [{ harness: 'codex', model: 'codex:gpt-5.4' }] }, { env: 'a' }],
    [{ key: 'models.fallbacks', value: [] }, { env: 'a' }],
  ]);
  await f.view.unmount();
});

const updates = (f: Fixture) => f.calls.mock.calls.filter(([method]) => method === 'minibot.profile.update').map(([, params]) => params);
// The mock's default profile wears the squircle.
const OTHER_SHAPE = SHAPES.find(shape => shape.id !== 'squircle')!;
// R7. Defects: a selection that doesn't reach the profile, or a palette other than the one faces are drawn with.
test('the Mini page saves color, shape and personality on selection and the name with Save', async () => {
  const f = await fixture();
  await settings(f, 'Customize Mini');
  expect(FACE_COLORS.map(color => f.view.getByRole('button', { name: color.name }))).toHaveLength(FACE_COLORS.length);
  await fireEvent.press(f.view.getByRole('button', { name: 'Sky' })); await f.flush();
  expect(f.view.getByRole('button', { name: 'Sky' })).toBeSelected();
  await fireEvent.press(f.view.getByRole('button', { name: OTHER_SHAPE.name })); await f.flush();
  expect(f.view.getByRole('button', { name: OTHER_SHAPE.name })).toBeSelected();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Brief' })); await f.flush();
  expect(f.view.getByRole('radio', { name: 'Brief' })).toBeChecked();
  expect(f.view.queryByRole('button', { name: 'Save' })).toBeNull();
  await fireEvent.changeText(f.view.getByLabelText('Name'), 'Nova ');
  await fireEvent.press(f.view.getByRole('button', { name: 'Save' })); await f.flush();
  expect(f.view.queryByRole('button', { name: 'Save' })).toBeNull();
  expect(f.view.getByLabelText('Name')).toHaveDisplayValue('Nova');
  expect(updates(f)).toEqual([{ color: '#5AC8FF' }, { shape: OTHER_SHAPE.id }, { tone: 'brief' }, { name: 'Nova' }]);
  await f.view.unmount();
});
// Review B-F3. Defects: saving the name drops the unsaved "Always keep in mind" draft, or a name saved on another device
// never shows.
test('saving the name keeps an unsaved "Always keep in mind" draft', async () => {
  const f = await fixture();
  await settings(f, 'Customize Mini');
  await fireEvent.changeText(f.view.getByLabelText('Always keep in mind'), 'Call me Robin');
  await fireEvent.changeText(f.view.getByLabelText('Name'), 'Nova');
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Save' })[0]!); await f.flush();
  expect(f.view.getByLabelText('Name')).toHaveDisplayValue('Nova');
  expect(f.view.getByLabelText('Always keep in mind')).toHaveDisplayValue('Call me Robin');
  expect(updates(f)).toEqual([{ name: 'Nova' }]);
  await f.host.call('minibot.profile.update', { name: 'Orbit' }); await f.flush();
  expect(f.view.getByLabelText('Name')).toHaveDisplayValue('Orbit');
  expect(f.view.getByLabelText('Always keep in mind')).toHaveDisplayValue('Call me Robin');
  await f.view.unmount();
});
test('the Mini page shows a refused save', async () => {
  const f = await fixture();
  await settings(f, 'Customize Mini');
  f.fail('minibot.profile.update', new Error('color: #RRGGBB'));
  await fireEvent.press(f.view.getByRole('button', { name: 'Sky' })); await f.flush();
  expect(f.view.getByText('color: #RRGGBB')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Sky' })).not.toBeSelected();
  await f.view.unmount();
});
// R8. Defects: the text never reaches the profile, reopening loses it, the counter counts UTF-16 units, or a refusal is silent.
test('"Always keep in mind" saves to the profile, counts characters as the daemon does and shows its limit refusal', async () => {
  const f = await fixture();
  await settings(f, 'Customize Mini');
  await fireEvent.changeText(f.view.getByLabelText('Always keep in mind'), '😀'.repeat(4000) + '\n');
  expect(f.view.getByText('4,000 / 4,000')).toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('Always keep in mind'), 'Call me Robin');
  await fireEvent.press(f.view.getByRole('button', { name: 'Save' })); await f.flush();
  expect(f.view.queryByRole('button', { name: 'Save' })).toBeNull();
  expect(f.view.getByLabelText('Always keep in mind')).toHaveDisplayValue('Call me Robin');
  await f.view.unmount();
  // Opening the page again reads the stored text from the profile topic.
  const again = await fixture();
  await again.host.call('minibot.profile.update', { keepInMind: 'Call me Robin' }); await again.flush();
  await settings(again, 'Customize Mini');
  expect(again.view.getByLabelText('Always keep in mind')).toHaveDisplayValue('Call me Robin');
  await fireEvent.changeText(again.view.getByLabelText('Always keep in mind'), 'x'.repeat(4001));
  expect(again.view.getByText('4,001 / 4,000')).toBeOnTheScreen();
  await fireEvent.press(again.view.getByRole('button', { name: 'Save' })); await again.flush();
  expect(again.view.getByText('The MiniBot keep-in-mind text is too long. minibot_keep_in_mind_chars=4000, asked for 4001')).toBeOnTheScreen();
  expect(updates(f)).toEqual([{ keepInMind: 'Call me Robin' }]);
  await again.view.unmount();
});

test('a name past 64 characters stays editable, shows the limit and cannot save', async () => {
  const f = await fixture();
  await settings(f, 'Customize Mini');
  const name = '😀'.repeat(65);
  await fireEvent.changeText(f.view.getByLabelText('Name'), name);
  expect(f.view.getByLabelText('Name')).toHaveDisplayValue(name);
  expect(f.view.getByLabelText('Name').props.maxLength).toBeUndefined();
  expect(f.view.getByRole('alert')).toHaveTextContent(/minibot_name_chars=64, asked for 65/);
  expect(f.view.getByRole('button', { name: 'Save' })).toBeDisabled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Save' })); await f.flush();
  expect(updates(f)).toEqual([]);
  await fireEvent.changeText(f.view.getByLabelText('Name'), '');
  expect(f.view.queryByRole('alert')).toBeNull();
  expect(f.view.queryByRole('button', { name: 'Save' })).toBeNull();
  await fireEvent.changeText(f.view.getByLabelText('Name'), '😀'.repeat(64));
  expect(f.view.queryByRole('alert')).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Save' })); await f.flush();
  expect(updates(f)).toEqual([{ name: '😀'.repeat(64) }]);
  await f.view.unmount();
});

test('onboarding preserves an over-limit name and blocks Next until it fits', async () => {
  const f = await fixture({ onboarded: false });
  await fireEvent.press(f.view.getByRole('button', { name: 'Next' })); await f.flush();
  await fireEvent.changeText(f.view.getByLabelText('Name'), '😀'.repeat(65));
  expect(f.view.getByLabelText('Name')).toHaveDisplayValue('😀'.repeat(65));
  expect(f.view.getByLabelText('Name').props.maxLength).toBeUndefined();
  expect(f.view.getByRole('alert')).toHaveTextContent(/minibot_name_chars=64, asked for 65/);
  expect(f.view.getByRole('button', { name: 'Next' })).toBeDisabled();
  await fireEvent.changeText(f.view.getByLabelText('Name'), '😀'.repeat(64));
  expect(f.view.queryByRole('alert')).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Next' })); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: 'Done' })); await f.flush(); await f.flush();
  expect(updates(f)).toEqual([expect.objectContaining({ name: '😀'.repeat(64), onboarded: true })]);
  await f.view.unmount();
});

const ARCHIVE_KEY = 'sessions.autoArchiveDays.minibot';
const archiveSaves = (f: Fixture) => f.calls.mock.calls.filter(([method, params]) => method === 'settings.set' && String((params as { key: string }).key).startsWith('sessions.autoArchiveDays')).map(([, params, options]) => [params, options]);
async function pickArchive(f: Fixture, option: string) {
  await fireEvent.press(f.view.getByRole('button', { name: /^Archive finished sub-agents after: / })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('radio', { name: option })); await act(async () => jest.advanceTimersByTime(250)); await act(async () => settleSheets()); await f.flush();
}
// R5. Defects: the row shows a default instead of the machine's value, Off saves 0 or the Minicode key, a saved 14 drops
// out of the list, or a refused save reads as saved.
test("Chats sets how long the machine keeps finished sub-agents, from the machine's own value", async () => {
  const f = await fixture();
  await settings(f, 'Chats');
  expect(f.view.getByRole('button', { name: 'Archive finished sub-agents after: 7 days' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: /^Archive finished sub-agents after: / })); await sheetOpened();
  for (const option of ['Off', '1 day', '7 days', '30 days']) expect(f.view.getByRole('radio', { name: option })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Off' })); await act(async () => jest.advanceTimersByTime(250)); await act(async () => settleSheets()); await f.flush();
  expect(f.view.getByRole('button', { name: 'Archive finished sub-agents after: Off' })).toBeOnTheScreen();
  expect(archiveSaves(f)).toEqual([[{ key: ARCHIVE_KEY, value: null }, { env: 'a' }]]);

  await act(async () => { await f.host.call('settings.set', { key: ARCHIVE_KEY, value: 14 }); }); await f.flush();
  expect(f.view.getByRole('button', { name: 'Archive finished sub-agents after: 14 days' })).toBeOnTheScreen();
  f.fail('settings.set', new Error('auto_archive_days must be at most 3650'));
  await pickArchive(f, '30 days');
  expect(f.view.getByRole('alert')).toHaveTextContent('Not saved: auto_archive_days must be at most 3650');
  expect(f.view.getByRole('button', { name: 'Archive finished sub-agents after: 14 days' })).toBeOnTheScreen();
  await pickArchive(f, '30 days');
  expect(f.view.getByRole('button', { name: 'Archive finished sub-agents after: 30 days' })).toBeOnTheScreen();
  expect(f.view.queryByRole('alert')).toBeNull();
  expect((await f.host.call('settings.get', { keys: [ARCHIVE_KEY] })).values[0]!.value).toBe(30);
  await f.view.unmount();
});

async function archiveChats(f: Fixture, titles: readonly string[]) {
  for (const title of titles) {
    const row = await f.host.call('sessions.create', { projectId: f.home.projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
    await f.host.call('sessions.send', { sessionId: row.sessionId, text: 'Real request' });
    await f.host.call('sessions.cancel', { sessionId: row.sessionId });
    await f.host.call('sessions.update', { projectId: f.home.projectId, sessionId: row.sessionId, title, archived: true });
  }
}
type Node = ReturnType<Fixture['view']['getByTestId']>;
function hostNodes(node: Node, keep: (node: Node) => boolean): Node[] {
  return [...(keep(node) ? [node] : []), ...(node.children as (Node | string)[]).flatMap(child => typeof child === 'string' ? [] : hostNodes(child, keep))];
}
async function scrollPageToEnd(f: Fixture) {
  const scroller = hostNodes(f.view.root as Node, node => typeof node.props.onContentSizeChange === 'function' && typeof node.props.onScroll === 'function').at(-1)!;
  await act(async () => {
    scroller.props.onLayout({ nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 800 } } });
    scroller.props.onContentSizeChange(390, 4000);
    scroller.props.onScroll({ nativeEvent: { contentOffset: { x: 0, y: 3200 }, contentSize: { width: 390, height: 4000 }, layoutMeasurement: { width: 390, height: 800 } } });
  });
}
const archivePages = (f: Fixture) => [...new Set(f.calls.mock.calls.filter(([method]) => method === 'sessions.archive').map(([, params]) => JSON.stringify(params)))].map(page => JSON.parse(page) as { offset: number; limit: number });
const archiveCalls = (f: Fixture) => f.calls.mock.calls.filter(([method]) => method === 'sessions.archive').length;

test('an archived chat is one line of title with its time at the end, with no inline actions, and Delete all heads its machine (defects: wrapped titles, a date under them, Restore/Delete buttons on every row, Delete all as a slab under the list)', async () => {
  const f = await fixture();
  await archiveChats(f, ['A long archived chat title that would wrap onto a second line on a phone', 'Second archived chat']);
  await settings(f, 'Chats');
  const rows = f.view.getAllByTestId('archived-chat');
  expect(rows).toHaveLength(2);
  for (const row of rows) {
    const texts = hostNodes(row, node => node.type === 'Text');
    expect(texts).toHaveLength(2);
    expect(texts.map(text => text.props.numberOfLines)).toEqual([1, 1]);
    expect(StyleSheet.flatten(row.props.style)).toMatchObject({ flexDirection: 'row', justifyContent: 'space-between' });
  }
  expect(f.view.queryByRole('button', { name: 'Restore' })).toBeNull();
  expect(f.view.queryByRole('button', { name: 'Delete' })).toBeNull();
  const all = f.view.getByRole('button', { name: 'Delete all on Synthetic Mac' });
  const head = all.parent!;
  expect(hostNodes(head, node => node.type === 'Text').map(text => text.props.children)).toEqual(['Synthetic Mac', 'Delete all']);
  const order = hostNodes(f.view.root as Node, node => node.props.testID === 'archived-chat' || node.props.accessibilityLabel === 'Delete all on Synthetic Mac');
  expect(order[0]!.props.accessibilityLabel).toBe('Delete all on Synthetic Mac');
  await f.view.unmount();
});

test('a long press opens Restore and Delete in the row action sheet and Delete still confirms (defect: the sheet skips the confirmation)', async () => {
  const f = await fixture();
  await archiveChats(f, ['Pressed chat']);
  await settings(f, 'Chats');
  f.calls.mockClear();
  await fireEvent(f.view.getByTestId('archived-chat'), 'longPress'); await sheetOpened();
  const sheet = f.view.getByTestId('archived-chat-actions');
  expect(hostNodes(sheet, node => node.props.accessibilityRole === 'button').map(node => node.props.accessibilityLabel)).toEqual(['Restore', 'Delete']);
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete' })); await sheetOpened();
  expect(f.view.getByText('Delete archived conversation?')).toBeOnTheScreen();
  expect(f.calls.mock.calls.filter(([method]) => method === 'sessions.delete' || method === 'sessions.update')).toEqual([]);
  await fireEvent.press(f.view.getByRole('button', { name: 'Cancel' })); await act(async () => settleSheets()); await f.flush();
  expect(f.view.getByText('Pressed chat')).toBeOnTheScreen();
  expect(f.calls.mock.calls.filter(([method]) => method === 'sessions.delete')).toEqual([]);
  await f.view.unmount();
});

test('archives load 25 at a time from the machine, the next page at the end of the page, with a loading row and a Retry row on failure (defects: every archived chat loads at once, paging stalls, or a failed page leaves no way to continue)', async () => {
  const f = await fixture();
  await archiveChats(f, Array.from({ length: 55 }, (_, index) => `Archived ${String(index).padStart(2, '0')}`));
  await settings(f, 'Chats'); await f.flush();
  expect(archivePages(f)).toEqual([{ offset: 0, limit: 25 }]);
  expect(f.view.getAllByTestId('archived-chat')).toHaveLength(25);
  const serve = f.calls.getMockImplementation()!;
  let release = () => {};
  f.calls.mockImplementationOnce(((method, params, options) => new Promise(resolve => { release = () => resolve(serve(method, params, options)); })) as typeof f.host.call);
  await scrollPageToEnd(f);
  expect(f.view.getByTestId('archive-loading')).toBeOnTheScreen();
  expect(f.view.getByRole('progressbar', { name: 'Loading more archives on Synthetic Mac' })).toBeOnTheScreen();
  await act(async () => release()); await f.flush();
  expect(f.view.queryByTestId('archive-loading')).toBeNull();
  expect(archivePages(f)).toEqual([{ offset: 0, limit: 25 }, { offset: 25, limit: 25 }]);
  expect(f.view.getAllByTestId('archived-chat')).toHaveLength(50);
  f.fail('sessions.archive', new Error('Synthetic archive failure'));
  await scrollPageToEnd(f); await f.flush();
  expect(within(f.view.getByTestId('archive-error')).getByText('Synthetic archive failure')).toBeOnTheScreen();
  expect(f.view.getAllByTestId('archived-chat')).toHaveLength(50);
  const failed = archiveCalls(f);
  await scrollPageToEnd(f); await f.flush();
  expect(archiveCalls(f)).toBe(failed);
  await fireEvent.press(within(f.view.getByTestId('archive-error')).getByRole('button', { name: 'Retry' })); await f.flush();
  expect(archivePages(f).at(-1)).toEqual({ offset: 50, limit: 25 });
  expect(f.view.queryByTestId('archive-error')).toBeNull();
  expect(f.view.getAllByTestId('archived-chat')).toHaveLength(55);
  const done = archiveCalls(f);
  await scrollPageToEnd(f); await f.flush();
  expect(archiveCalls(f)).toBe(done);
  await f.view.unmount();
});
