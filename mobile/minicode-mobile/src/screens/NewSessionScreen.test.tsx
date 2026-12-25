import 'expo';
import '../app/runtime';
import { AppState, Keyboard, StyleSheet } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as DocumentPicker from 'expo-document-picker';
import { HostError, type HostDataSource, type HostStatus, type SubscriptionHandlers } from '@minicode/host';
import { HARNESSES } from '@minicode/core';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostModelCatalog, HostSession, McpServer, McpServers, ModelDefaults, SessionSync, WorktreesCreateParams } from '@minicode/protocol';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { savePrefs } from '../data/savePrefs';
import { closeSheet, openSheet } from '../sheets/sheetContext';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { shownDraft } from '../testing/chat';
import { counted, presentSheets, settle } from '../testing/home';
import { swipeBack } from '../testing/navigation';
import { describingHarnesses } from '../testing/harnessAccess';
import { chooseProject, creates, openNew, pick, send, sheet } from '../testing/newSession';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(async () => {
  await act(async () => closeSheet());
  // Each machine's settings, including a model pick still being written, start over in the next test.
  for (const machine of [MOCK_MACHINE, 'gateway']) disposeMachineData(machine);
  jest.runOnlyPendingTimers(); jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', mockedCurrentState);
});

type Mock = ReturnType<typeof createMockHost>;
const WORKTREE_ROOT = '/Users/demo/.minicode/worktrees/';
/**
 * The demo daemon on the app, recording each call with the route it was made from; `call` may
 * stand in front of the mock's. `gateway` pairs a second machine, "Gateway server", whose one
 * project is api-gateway, connected or offline.
 */
async function launch({ call, gateway, gatewayDefaults, holdSkills = false, mcpServers = [] }: { call?: (source: Mock) => HostDataSource['call']; gateway?: 'online' | 'offline'; gatewayDefaults?: ModelDefaults; holdSkills?: boolean; mcpServers?: McpServer[] } = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler, clientKind: 'mobile' });
  const routes: { method: string; route?: string }[] = [];
  const inner = call?.(source) ?? source.call;
  const recorded = counted(source, (method, params, options) => { routes.push({ method, route: navigationRef.isReady() ? navigationRef.getCurrentRoute()?.name : undefined }); return inner(method, params, options); });
  let status: HostStatus | undefined;
  let modelsChanged: SubscriptionHandlers<'models.changed'> | undefined;
  const statusListeners = new Set<(status: HostStatus) => void>();
  const host: HostDataSource = Object.assign(Object.create(recorded.host) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'models.changed') modelsChanged = handlers as SubscriptionHandlers<'models.changed'>;
      if (topic === 'skills' && holdSkills) return recorded.host.subscribe('skills', params as never, { ...handlers, snapshot: () => {} } as SubscriptionHandlers<'skills'>, options);
      if (topic === 'mcp' && mcpServers.length) {
        const shown = handlers as SubscriptionHandlers<'mcp'>;
        const add = (value: McpServers): McpServers => ({ ...value, servers: [...value.servers, ...mcpServers] });
        return recorded.host.subscribe('mcp', params as never, { ...shown, snapshot: (value, cursor) => shown.snapshot(add(value), cursor), event: (value, cursor) => shown.event(add(value), cursor) }, options);
      }
      return recorded.host.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
    onStatus: (listener: (status: HostStatus) => void) => { statusListeners.add(listener); const off = source.onStatus(listener); return () => { statusListeners.delete(listener); off(); }; },
  });
  const machines: Record<string, HostDataSource> = { [MOCK_MACHINE]: host };
  let remote: Mock | undefined;
  if (gateway) {
    remote = createMockHost({ scenario: 'empty', scheduler, environmentId: 'gateway' });
    await remote.call('projects.add', { cwd: '/home/demo/src/api-gateway' });
    if (gatewayDefaults) await remote.call('settings.set', { key: 'models.defaults', value: gatewayDefaults });
    machines.gateway = gateway === 'online' ? remote : Object.create(remote, {
      status: { value: { kind: 'failed', reason: 'stopped', message: 'Offline' } satisfies HostStatus },
      onStatus: { value: () => () => {} },
    }) as HostDataSource;
  }
  Object.defineProperty(host, 'status', { get: () => status ?? source.status });
  serveMachines(machines, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway server' });
  const view = await render(<App />);
  await settle(scheduler);
  return {
    scheduler, source, gateway: remote, routes, view, ...recorded,
    modelsChanged(harnesses: string[]) { modelsChanged!.event({ harnesses }, 'changed'); },
    offline() { status = { kind: 'failed', reason: 'stopped', message: 'Offline' }; for (const listener of statusListeners) listener(status); },
    /** The connection drops and redials: the machine stays reachable, so open sheets stay (root E02). */
    drop() { status = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'stopped', message: 'Offline' }, nextRetryAt: null }; for (const listener of statusListeners) listener(status); },
    online() { status = undefined; for (const listener of statusListeners) listener(source.status); },
  };
}
type World = Awaited<ReturnType<typeof launch>>;

async function worktreeByDefault() {
  await act(async () => savePrefs(prefs => ({ newSession: { ...prefs.newSession, checkout: 'worktree' } })));
}

test('returning from settings resumes the chosen project draft', async () => {
  const world = await launch();
  await openNew(world);
  await chooseProject(world, 'minicode');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep this draft');
  await swipeBack();
  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  await swipeBack();
  await openNew(world);
  expect(screen.getByRole('button', { name: 'Project: minicode' })).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep this draft');
});

test('an empty abandoned selection keeps the last created project as the default', async () => {
  const world = await launch();
  await openNew(world);
  const initialProject = screen.getByRole('button', { name: /^Project: / }).props.accessibilityLabel.replace('Project: ', '');
  await chooseProject(world, 'minicode');
  await send(world, 'Create here');
  await swipeBack();
  await openNew(world);
  expect(screen.getByRole('button', { name: 'Project: minicode' })).toBeOnTheScreen();
  await chooseProject(world, initialProject);
  await swipeBack();
  await openNew(world);
  expect(screen.getByRole('button', { name: 'Project: minicode' })).toBeOnTheScreen();
});
const worktreeCreates = (world: World) => world.called('worktrees.create').map(call => call.params as WorktreesCreateParams);
async function sessionOf(world: World, sessionId: string) {
  let value: HostSession | undefined;
  const subscription = world.source.subscribe('session', { sessionId }, { snapshot(sync) { if (sync.kind === 'snapshot') value = sync.value; }, event() {} });
  world.scheduler.advance(0);
  subscription.close();
  return value;
}

test('the FAB reuses the warmed default project models and asks only for branches before the page opens, once', async () => {
  const world = await launch();
  const warmed = new Set(world.called('models.list').map(call => (call.params as { projectId?: string }).projectId));
  expect(warmed.size).toBeGreaterThanOrEqual(1);
  expect(warmed.size).toBeLessThan((await world.source.call('projects.list', {})).length);
  const before = world.routes.length;
  await openNew(world);
  const reads = world.routes.slice(before).filter(entry => ['models.list', 'worktrees.list', 'git.branches'].includes(entry.method));
  expect(reads).toEqual([{ method: 'git.branches', route: 'Home' }]);
  expect(screen.getByRole('header', { name: 'New session' })).toBeOnTheScreen();
  expect(screen.getByRole('header', { name: 'What are we building?' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Project: atlas-api' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Run in: Project folder' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Branch: / })).not.toBeOnTheScreen(); expect(screen.queryByText('Demo')).not.toBeOnTheScreen();
});

test('the worktree default starts the session in a worktree made from the current branch, with the first message and its file, and lands in the chat', async () => {
  await worktreeByDefault();
  const world = await launch();
  await openNew(world);
  await chooseProject(world, 'minicode');
  fakeFileSystem.writeText('file:///fake/picked/plan.md', '# Plan');
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///fake/picked/plan.md', name: 'plan.md', size: 6, lastModified: 0 }] });
  await sheet(world, 'Attach');
  await pick(world, 'button', 'Files');
  await send(world, 'Tidy the sidebar');
  const [tree] = worktreeCreates(world);
  expect(tree).toMatchObject({ projectId: 'project-minicode', base: 'main', existing: false });
  expect(tree!.branch).toMatch(/^mc\/[a-z0-9]{8}$/);
  const [created] = creates(world);
  expect(created).toMatchObject({ projectId: 'project-minicode', harness: 'claude', runtimeMode: 'supervised', autoWorktreeBranch: tree!.branch, initialMessage: { text: 'Tidy the sidebar', attachments: [{ name: 'plan.md' }] } });
  expect(created!.worktreeCwd!.startsWith(WORKTREE_ROOT)).toBe(true);
  const listed = await world.source.call('worktrees.list', { projectId: 'project-minicode' });
  expect(listed.worktrees.map(item => item.path)).toContain(created!.worktreeCwd);
  const route = navigationRef.getCurrentRoute();
  expect(route?.name).toBe('Chat');
  expect((await sessionOf(world, (route!.params as { sessionId: string }).sessionId))?.session.worktreeCwd).toBe(created!.worktreeCwd);
  await swipeBack();
  expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
  await openNew(world);
  await chooseProject(world, 'minicode');
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(screen.queryByLabelText('plan.md')).not.toBeOnTheScreen();
});

test('a refused create removes the worktree its send made, and the next send makes a new one', async () => {
  await worktreeByDefault();
  let refuse: HostError | undefined = new HostError('Create refused', { wire: { code: 'internal', message: 'Create refused', retryable: false, uncertain: false } });
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'sessions.create' && refuse) { const error = refuse; refuse = undefined; throw error; }
    return source.call(method, params, options);
  } });
  await openNew(world);
  await chooseProject(world, 'minicode');
  await send(world, 'Try once');
  expect(screen.getByText('Create refused')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Try once');
  const [made] = worktreeCreates(world);
  const removals = () => world.called('worktrees.remove').map(call => call.params);
  expect(removals()).toEqual([{ projectId: creates(world)[0]!.projectId, path: creates(world)[0]!.worktreeCwd, force: false, keepSessions: false }]);
  await settle(world.scheduler);
  expect((await world.source.call('worktrees.list', { projectId: creates(world)[0]!.projectId })).worktrees.some(tree => tree.branch === made!.branch)).toBe(false);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(2);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  expect(removals()).toHaveLength(1);
});

test('a create whose answer was lost keeps its worktree for the retry', async () => {
  await worktreeByDefault();
  let lose = true;
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'sessions.create' && lose) { lose = false; throw new HostError('Connection lost', { kind: 'disconnected', uncertain: true }); }
    return source.call(method, params, options);
  } });
  await openNew(world);
  await chooseProject(world, 'minicode');
  await send(world, 'Start here');
  expect(world.called('worktrees.remove')).toEqual([]);
  expect(worktreeCreates(world)).toHaveLength(1);
});

// D75. Defect: a worktree created while its answer was lost is created again under the same branch.
test('a worktree whose answer was lost is found by its kept branch instead of created again', async () => {
  await worktreeByDefault();
  let lose = true;
  const world = await launch({ call: source => async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'worktrees.create' && lose) { lose = false; throw new HostError('Connection lost', { kind: 'disconnected', uncertain: true }); }
    return result;
  } });
  await openNew(world);
  await chooseProject(world, 'minicode');
  await send(world, 'Start here');
  expect(screen.getByText('Connection lost')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(1);
  const [created] = creates(world);
  expect(created).toMatchObject({ autoWorktreeBranch: worktreeCreates(world)[0]!.branch });
  expect(created!.worktreeCwd!.startsWith(WORKTREE_ROOT)).toBe(true);
});

// R6, owner 2026-10-12 (shot 01). Defects: a folder without Git shows Git's error with Retry
// (`worktrees.list` fails there with Git's message and no reason, as the daemon answers), offers a
// checkout or a branch, cannot send, or starts somewhere else, even when new sessions default to a
// worktree; the first message keeping its surrounding blank lines; the project picker showing All
// projects or missing a project.
test('a project without Git shows no error and no checkout or branch, and starts in its folder', async () => {
  await worktreeByDefault();
  const world = await launch();
  await openNew(world);
  await sheet(world, 'Project: atlas-api');
  expect(screen.queryByRole('radio', { name: 'All projects' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Add a project' })).toBeOnTheScreen();
  await pick(world, 'radio', 'field-notes');
  expect(screen.getByRole('header', { name: 'What are we building?' })).toBeOnTheScreen();
  expect(screen.queryByText(/not a git repository/)).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Run in: / })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Branch: / })).not.toBeOnTheScreen();
  await send(world, '\n  Outline the chapter\n\n');
  expect(worktreeCreates(world)).toHaveLength(0);
  expect(creates(world)).toEqual([expect.objectContaining({ projectId: 'project-notes', worktreeCwd: '/Users/demo/writing/field-notes', initialMessage: { text: 'Outline the chapter' } })]);
  expect(creates(world)[0]).not.toHaveProperty('autoWorktreeBranch');
});

test("the project picker leads only marked projects and counts no sessions", async () => {
  const world = await launch();
  const atlas = (await world.source.call('projects.list', {})).find(project => project.name === 'atlas-api')!;
  await act(async () => { await world.source.call('projects.update', { projectId: atlas.id, identity: 'mascot' }); });
  await settle(world.scheduler);
  await openNew(world);
  await sheet(world, /^Project: /);
  expect(within(screen.getByRole('radio', { name: 'atlas-api' })).getByTestId('sheet-row-lead')).toBeOnTheScreen();
  expect(within(screen.getByRole('radio', { name: 'field-notes' })).queryByTestId('sheet-row-lead')).not.toBeOnTheScreen();
  for (const row of screen.getAllByRole('radio')) expect(within(row).queryByText(/^\d+$/)).not.toBeOnTheScreen();
});

// Owner 2026-10-12. Defects: the page names no model until its own catalog read answers, or names
// the default model until the machine's settings arrive, so the composer's values change under the
// eye; both were read when the machine connected.
test("New session names the machine's last used model and its effort from its first frame", async () => {
  let hold = false;
  const world = await launch({ call: source => (method, params, options) => method === 'models.list' && hold ? new Promise<never>(() => {}) : source.call(method, params, options) });
  await world.source.call('settings.set', { key: 'models.lastUsed', value: { harness: 'claude', model: 'claude:opus-5-5', settingsByHarness: { claude: { effort: 'low' } } } });
  await settle(world.scheduler);
  hold = true;
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Reasoning: Low' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Access: Supervised' })).toBeOnTheScreen();
});

// Owner, 2026-10-13: the pill over the field clears it, and free space puts the keyboard away.
// Defects: Clear hiding the keyboard or leaving the draft, the page's free space keeping the
// keyboard up, or that space taking the tap from a button inside it.
test('Clear empties the first message and keeps the keyboard; a tap on free space hides it, and Retry there keeps its tap', async () => {
  let fail = true;
  const dismiss = jest.spyOn(Keyboard, 'dismiss');
  try {
    const world = await launch({ call: source => async (method, params, options) => {
      if (method === 'git.branches' && fail) { fail = false; throw new Error('Branches unavailable'); }
      return source.call(method, params, options);
    } });
    await openNew(world);
    await fireEvent(screen.getByLabelText('Message'), 'focus', { nativeEvent: {} });
    expect(screen.queryByRole('button', { name: 'Clear' })).not.toBeOnTheScreen();
    await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the build');
    await fireEvent.press(screen.getByRole('button', { name: 'Clear' }));
    await settle(world.scheduler);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
    expect(screen.queryByRole('button', { name: 'Clear' })).not.toBeOnTheScreen();
    expect(dismiss).not.toHaveBeenCalled();
    await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
    await settle(world.scheduler);
    expect(screen.queryByText('Branches unavailable')).not.toBeOnTheScreen();
    expect(dismiss).not.toHaveBeenCalled();
    await fireEvent.press(screen.getByTestId('new-session-space'));
    expect(dismiss).toHaveBeenCalledTimes(1);
  } finally { dismiss.mockRestore(); }
});

// D18, D24. Defects: the new session's model or access sheets differing from chat's, or their
// choice not reaching sessions.create.
test('model and access open the chat sheets and their choices start the session', async () => {
  const world = await launch();
  await openNew(world);
  await sheet(world, 'Access: Supervised');
  await pick(world, 'radio', 'Full access');
  await sheet(world, 'Model: Claude Opus 5.5');
  await pick(world, 'radio', 'Codex');
  await pick(world, 'radio', 'GPT-5.4, codex');
  await send(world, 'Go');
  expect(creates(world)[0]).toMatchObject({ harness: 'codex', runtimeMode: 'full-access' });
});

test('new session access shows the mode the harness applies and keeps the last used mode across a harness switch', async () => {
  const world = await launch({ call: describingHarnesses });
  await world.source.call('settings.set', { key: 'models.lastUsed', value: { harness: 'opencode', model: 'opencode:glm-5', settingsByHarness: {}, runtimeMode: 'auto' } });
  await settle(world.scheduler);
  await openNew(world);
  await sheet(world, 'Access: Auto-accept edits');
  expect(screen.queryByRole('radio', { name: 'Auto' })).not.toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Auto-accept edits' })).toBeChecked();
  await pick(world, 'radio', 'Auto-accept edits');
  expect((await world.source.call('settings.get', { keys: ['models.lastUsed'] })).values[0]?.value).toMatchObject({ runtimeMode: 'auto' });
  await sheet(world, 'Model: GLM 5');
  await pick(world, 'radio', 'Claude Code');
  await pick(world, 'radio', /^Claude Opus 5\.5/);
  expect(screen.getByRole('button', { name: 'Access: Auto' })).toBeOnTheScreen();
  await send(world, 'Go');
  expect(creates(world)[0]).toMatchObject({ harness: 'claude', runtimeMode: 'auto' });
});

// Owner ruling (2026-10-13). Defects: a new session's MCP tools listing another folder's or
// harness's servers, or its first message without the picked server's context line.
test("a new session's first message names the MCP server picked from its project's servers", async () => {
  const world = await launch({ mcpServers: [{ provider: 'claude', name: 'sentry', scope: 'user', configPath: '/Users/demo/.claude.json', transport: 'http', enabled: true }] });
  await openNew(world);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Check');
  await sheet(world, 'Attach');
  await pick(world, 'button', 'MCP tools');
  await presentSheets(); await settle(world.scheduler);
  expect(world.subscribes.filter(entry => entry.topic === 'mcp').map(entry => entry.params)).toEqual([{ cwd: '/Users/demo/code/atlas-api' }]);
  expect(screen.getByRole('button', { name: 'reference' })).toBeDisabled();
  await pick(world, 'button', 'sentry');
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Check @mcp/sentry ');
  await pick(world, 'button', 'Send');
  expect(creates(world).map(create => create.initialMessage?.text)).toEqual(['MCP context: Use the configured server "sentry" (claude) when relevant to this request.\n\nCheck @mcp/sentry']);
});

// D249, D107. Defects: a new chat can't take Operator before its first message, turning it on or
// off skips the question, the chat is created without it so its first turn runs in Orchestrate,
// or turning it off leaves it on.
test('Operator chosen before the first message asks first and starts the chat in it', async () => {
  const world = await launch();
  await openNew(world);
  await sheet(world, 'Attach');
  await sheet(world, 'Operator');
  expect(screen.getByText('Turn on Operator?')).toBeTruthy();
  await sheet(world, 'Turn on');
  expect(screen.getByLabelText('Operator is on')).toBeTruthy();
  await sheet(world, 'Attach');
  await sheet(world, 'Operator, on');
  expect(screen.getByText('Turn off Operator?')).toBeTruthy();
  await sheet(world, 'Turn off');
  expect(screen.queryByLabelText('Operator is on')).toBeNull();
  await sheet(world, 'Attach');
  await sheet(world, 'Operator');
  await sheet(world, 'Turn on');
  expect(screen.getByLabelText('Operator is on')).toBeTruthy();
  await send(world, 'Tidy every project');
  expect(creates(world)[0]).toMatchObject({ agentMode: 'operator', initialMessage: { text: 'Tidy every project' } });
  expect(world.called('sessions.setAgentMode')).toEqual([]);
  const route = navigationRef.getCurrentRoute();
  expect((await sessionOf(world, (route!.params as { sessionId: string }).sessionId))?.agentMode).toBe('operator');
});

// D107. Defects: the draft's objectives can't be listed, edited or deleted before the session
// starts, the clear pill leaves them, or the first session misses them.
test('draft objectives are listed, edited, deleted and cleared from Attach, and reach the first session', async () => {
  const world = await launch();
  await openNew(world);
  await sheet(world, 'Attach');
  await sheet(world, 'Objective');
  expect(navigationRef.getCurrentRoute()?.name).toBe('Objective');
  await fireEvent.changeText(screen.getByLabelText('Objective'), 'Clear this goal');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(world.scheduler);
  expect(screen.getByText('1 objective')).toBeTruthy();
  await fireEvent.press(screen.getByRole('button', { name: 'Clear objectives' }));
  expect(screen.queryByText('1 objective')).toBeNull();

  // With none, Objective opens the editor; with some, their sheet, which leads with New objective.
  async function write(text: string) {
    await fireEvent.changeText(screen.getByLabelText('Objective'), text);
    await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
    await settle(world.scheduler);
  }
  await sheet(world, 'Attach');
  await sheet(world, 'Objective');
  await write('Keep context');
  await sheet(world, 'Attach');
  await sheet(world, 'Objective');
  await pick(world, 'button', 'New objective');
  await write('Drop me');
  expect(screen.getByText('2 objectives')).toBeTruthy();
  await sheet(world, 'Attach');
  await sheet(world, 'Objective');
  await pick(world, 'button', 'Keep context');
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ index: 0 });
  await fireEvent.changeText(screen.getByLabelText('Objective'), 'Keep the context');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(world.scheduler);
  await sheet(world, 'Attach');
  await sheet(world, 'Objective');
  await pick(world, 'button', 'Drop me');
  await pick(world, 'button', 'Delete');
  expect(screen.getByText('1 objective')).toBeTruthy();
  await send(world, 'First message');
  expect(creates(world)[0]).toMatchObject({ objectives: ['Keep the context'], initialMessage: { text: 'First message' } });
});

// R12, D12, root D29. Defects: an offline machine that sends or drops the draft; an unreachable
// machine offered in the machine picker.
test('offline blocks creation and keeps the draft; unreachable machines are disabled in the picker', async () => {
  const world = await launch({ gateway: 'offline' });
  await openNew(world);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Later');
  await sheet(world, 'Machine: Demo');
  expect(screen.getByRole('radio', { name: 'Gateway server' })).toBeDisabled();
  expect(screen.getByText('Offline')).toBeOnTheScreen();
  await act(async () => closeSheet());
  await act(async () => world.offline());
  expect(screen.getByLabelText('Message').props.placeholder).toBe('Offline. Your draft stays here.');
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Later');
  expect(world.called('sessions.create')).toHaveLength(0);
});

test('an offline machine shows the floating banner and a notice naming it, never its environment id', async () => {
  let away = false;
  const world = await launch({ call: source => (method, params, options) => away
    ? Promise.reject(new HostError(`Environment ${MOCK_MACHINE} is offline`, { wire: { code: 'unavailable', message: `Environment ${MOCK_MACHINE} is offline`, reason: 'environment_offline', retryable: false, uncertain: false } }))
    : source.call(method, params, options) });
  away = true;
  await act(async () => world.offline());
  await openNew(world);
  expect(within(screen.getByTestId('banner-overlay')).getByText('Demo is offline')).toBeOnTheScreen();
  expect(within(screen.getByTestId('machine-offline')).getByRole('header')).toHaveTextContent('Demo is offline');
  expect(screen.getByLabelText('Message').props.placeholder).toBe('Offline. Your draft stays here.');
  expect(screen.getAllByRole('button', { name: /^Retry/ })).toHaveLength(1);
  expect(screen.queryByText(new RegExp(MOCK_MACHINE))).toBeNull();
});

// Root I-D2, D29. Defect: a machine switch that keeps the old machine's project or route.
test('the machine button switches to another machine and its project', async () => {
  const world = await launch({ gateway: 'online' });
  await openNew(world);
  await sheet(world, 'Machine: Demo');
  await pick(world, 'radio', 'Gateway server');
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Project: api-gateway' })).toBeOnTheScreen();
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ machine: 'gateway' });
});

test('switching machines keeps the matching project instead of the first project', async () => {
  const world = await launch({ gateway: 'online' });
  await act(async () => { await world.gateway!.call('projects.add', { cwd: '/home/demo/src/minicode' }); });
  await settle(world.scheduler);
  await openNew(world);
  await chooseProject(world, 'minicode');
  await sheet(world, 'Machine: Demo');
  await pick(world, 'radio', 'Gateway server');
  expect(screen.getByRole('button', { name: 'Project: minicode' })).toBeOnTheScreen();
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ machine: 'gateway' });
});

// Root D13. Defect: a new session's model read from the machine the page opened on, or from this
// iPhone, instead of the machine it starts on.
test("a new session on M1 starts with M1's default", async () => {
  const world = await launch({ gateway: 'online', gatewayDefaults: { defaultHarness: 'codex', defaultModels: {}, defaultModelSettings: {} } });
  await openNew(world);
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  await sheet(world, 'Machine: Demo');
  await pick(world, 'radio', 'Gateway server');
  expect(screen.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Reasoning/ })).not.toBeOnTheScreen();
  await send(world, 'Start on the gateway');
  const [project] = await world.gateway!.call('projects.list', {});
  const created = await world.gateway!.call('sessions.list', { projectId: project!.id });
  expect(JSON.stringify(created)).toContain('codex:gpt-5.4');
});

// Root D13: a composer pick is that machine's last used, never another's. Defects: the pick kept
// only in the chat, written to every machine, or written as the machine's explicit default.
test("a pick in a chat on M1 makes M1's next new chat start with it while another machine stays unchanged", async () => {
  const world = await launch({ gateway: 'online' });
  const session = await sessionOf(world, 'session-3');
  await act(async () => { navigationRef.navigate('Chat', { machine: MOCK_MACHINE, sessionId: 'session-3', projectId: session!.projectId }); });
  await settle(world.scheduler);
  await sheet(world, 'Model: Claude Opus 5.5');
  await pick(world, 'radio', 'Codex');
  await pick(world, 'radio', 'GPT-5.4, codex');
  expect((await world.source.call('settings.get', { keys: ['models.lastUsed', 'models.defaults'] })).values).toEqual([
    { key: 'models.lastUsed', value: { harness: 'codex', model: 'codex:gpt-5.4', settingsByHarness: { codex: {} } } },
    { key: 'models.defaults', value: { defaultModels: { claude: 'claude:opus-5-5' }, defaultModelSettings: {} } },
  ]);
  await act(async () => { navigationRef.navigate('NewSession', { machine: MOCK_MACHINE }); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  await sheet(world, 'Machine: Demo');
  await pick(world, 'radio', 'Gateway server');
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  expect((await world.gateway!.call('settings.get', { keys: ['models.lastUsed'] })).values).toEqual([{ key: 'models.lastUsed', value: { settingsByHarness: {} } }]);
});

// D29. Defect: a page opened while the machine was away keeps its first answers forever.
test('the page reads its catalogs again when the machine reconnects', async () => {
  const world = await launch();
  const homeCatalogs = world.called('models.list').length;
  expect(homeCatalogs).toBeGreaterThanOrEqual(HARNESSES.length);
  await openNew(world);
  expect(world.called('models.list')).toHaveLength(homeCatalogs);
  await act(async () => world.offline());
  await act(async () => world.online());
  await settle(world.scheduler);
  expect(world.called('models.list')).toHaveLength(homeCatalogs * 2);
  expect(world.called('git.branches')).toHaveLength(2);
});

test('two Send taps in one event turn create only one worktree and session', async () => {
  await worktreeByDefault();
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'worktrees.create') await held;
    return source.call(method, params, options);
  } });
  await openNew(world);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Start once');
  const button = screen.getByRole('button', { name: 'Send' });
  // RNTL 14 keeps composite handlers on the fiber, not the host-only parent tree.
  let target = button.unstable_fiber!;
  while (typeof target.memoizedProps?.onPress !== 'function' && target.return) target = target.return;
  await act(async () => { target.memoizedProps.onPress(); target.memoizedProps.onPress(); });
  await settle(world.scheduler);
  await act(async () => release());
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(creates(world)).toHaveLength(1);
});

// Parent, 2026-10-23. Defects: the page reads as a fresh draft while its first message is being
// created, so the sent text could be edited or sent again, or the draft outlives the accepted create.
test('while a first message is being created the page holds it, then opens empty', async () => {
  await worktreeByDefault();
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  const world = await launch({ call: source => async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'worktrees.create') await held;
    return result;
  } });
  await openNew(world);
  await send(world, 'First message');
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(creates(world)).toEqual([]);
  expect(screen.queryByRole('button', { name: 'Undo send' })).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(screen.getByLabelText('Message').props.editable).toBe(false);
  expect(screen.getByRole('button', { name: 'Attach' })).toBeDisabled();
  await act(async () => release());
  await settle(world.scheduler);
  expect(creates(world)[0]?.initialMessage).toEqual({ text: 'First message' });
  await swipeBack();
  await openNew(world);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
});

// Owner, 2026-10-23: a sent message is never taken back by leaving its page. Defects: leaving
// during worktree preparation drops the first message, creates twice, or opens the chat from Home.
test('leaving the page during worktree preparation still creates the session once, without opening it', async () => {
  await worktreeByDefault();
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  const world = await launch({ call: source => async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'worktrees.create') await held;
    return result;
  } });
  await openNew(world);
  await send(world, 'Go on without me');
  await swipeBack();
  await act(async () => release());
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(creates(world)).toEqual([expect.objectContaining({ initialMessage: expect.objectContaining({ text: 'Go on without me' }) })]);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
  await openNew(world);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
});

// Parent, 2026-10-23. Defects: a page reopened while its first message is still being created shows
// that message as a fresh draft, or a second Send there starts a second worktree or session.
test('a page reopened while its first message is being created shows it on its way and cannot send it again', async () => {
  await worktreeByDefault();
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  const world = await launch({ call: source => async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'worktrees.create') await held;
    return result;
  } });
  await openNew(world);
  await send(world, 'Only once');
  await swipeBack();
  await openNew(world);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(screen.getByLabelText('Message').props.editable).toBe(false);
  expect(within(screen.getByTestId(/^turn:user:/)).getByText('Only once')).toBeOnTheScreen();
  expect(screen.getByTestId('work-row')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await act(async () => release());
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(1);
  expect(creates(world)).toEqual([expect.objectContaining({ initialMessage: expect.objectContaining({ text: 'Only once' }) })]);
});

test.each([['Short first ask', '85%'], ['word '.repeat(70).trim(), '97%']])('the first message bubble is as wide as a chat bubble: %#', async (text, width) => {
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'sessions.create') await new Promise(() => {});
    return source.call(method, params, options);
  } });
  await openNew(world);
  await send(world, text);
  expect(StyleSheet.flatten(screen.getByTestId('first-bubble').props.style).maxWidth).toBe(width);
});

// Parity audit M4 (parent, 2026-10-23). Defect: the new session's "/" suggests nothing, though
// its placeholder promises commands and the page has already read the project's skills.
test('"/" on a new session suggests the project\'s skills, and a pick fills the field', async () => {
  const world = await launch();
  await openNew(world);
  await fireEvent(screen.getByLabelText('Message'), 'focus');
  await fireEvent.changeText(screen.getByLabelText('Message'), '/');
  await settle(world.scheduler);
  const strip = screen.getByTestId('slash-suggestions');
  const first = within(strip).getAllByRole('button')[0]!;
  const name = first.props.accessibilityLabel as string;
  await fireEvent.press(first);
  expect(shownDraft(screen.getByLabelText('Message'))).toBe(`${name} `);
  expect(screen.queryByTestId('slash-suggestions')).not.toBeOnTheScreen();
});

test.each(['model', 'commands'] as const)('%s catalog refetches when the connection reopens with its sheet still mounted', async kind => {
  const world = await launch();
  await openNew(world);
  if (kind === 'model') {
    await act(async () => world.drop()); expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
    await act(async () => world.online()); expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen(); await settle(world.scheduler);
  }
  if (kind === 'commands') {
    await sheet(world, 'Attach'); await pick(world, 'button', 'Skills');
    await presentSheets(); await settle(world.scheduler);
  } else { await sheet(world, 'Model: Claude Opus 5.5'); expect(screen.getByRole('radio', { name: 'Claude Opus 5.5, claude' })).toBeOnTheScreen(); }
  const count = () => kind === 'commands' ? world.subscribes.filter(entry => entry.topic === 'skills').length : world.called('models.list').length;
  const warmedProjects = new Set(world.called('models.list').map(call => (call.params as { projectId?: string }).projectId)).size;
  const before = count();
  await act(async () => world.drop()); if (kind === 'model') expect(screen.getByRole('radio', { name: 'Claude Opus 5.5, claude' })).toBeOnTheScreen();
  await act(async () => world.online()); if (kind === 'model') expect(screen.getByRole('radio', { name: 'Claude Opus 5.5, claude' })).toBeOnTheScreen();
  await settle(world.scheduler);
  expect(count()).toBe(before + (kind === 'model' ? warmedProjects * HARNESSES.length : 1));
});
test('a signed-out Antigravity catalog neither appears on a Claude draft nor stops its first message', async () => {
  const refusal = "not signed in: Antigravity isn't signed in on this machine. Choose Sign in, or sign in once with `agy` on this machine, then try again.";
  const world = await launch({ call: source => async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'models.list') {
      const { harnesses } = params as { harnesses: string[] };
      if (harnesses.includes('antigravity')) return { models: {}, errors: { antigravity: refusal } } as never;
      if (harnesses.includes('pi')) return { models: {}, errors: {} } as never;
      const catalog = result as HostModelCatalog;
      if (catalog.models.claude) return { ...catalog, models: { ...catalog.models, claude: catalog.models.claude.map(model => ({ ...model, name: 'Fable 5.2' })) } } as never;
    }
    return result;
  } });
  await openNew(world);
  expect(screen.getByText('What are we building?')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Model: Fable 5.2' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Reasoning: High' })).toBeOnTheScreen();
  const foreignErrorVisible = screen.queryByText(refusal) !== null;
  const retryVisible = screen.queryByRole('button', { name: 'Retry' }) !== null;
  await send(world, 'Start with Claude');
  expect({ foreignErrorVisible, retryVisible, creates: creates(world) }).toEqual({
    foreignErrorVisible: false, retryVisible: false,
    creates: [expect.objectContaining({ harness: 'claude', initialMessage: { text: 'Start with Claude' } })],
  });
});

test('a picked model is replaced while its CLI fails and returns without losing the draft', async () => {
  let fail = false;
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'models.list' && fail && (params as { harnesses: string[] }).harnesses.includes('codex')) {
      return { models: {}, errors: { codex: 'Models unavailable' } } as never;
    }
    return source.call(method, params, options);
  } });
  await openNew(world);
  await sheet(world, 'Model: Claude Opus 5.5');
  await pick(world, 'radio', 'Codex');
  await pick(world, 'radio', 'GPT-5.4, codex');
  fail = true;
  await act(async () => world.modelsChanged(['codex']));
  await settle(world.scheduler);
  expect(screen.queryByText('Models unavailable')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep the typed message');
  expect((await world.source.call('settings.get', { keys: ['models.lastUsed'] })).values[0]?.value).toMatchObject({ harness: 'codex', model: 'codex:gpt-5.4' });
  await act(async () => { fail = false; world.modelsChanged(['codex']); }); await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep the typed message');
  await send(world, 'Keep the typed message');
  expect(creates(world)[0]).toMatchObject({ harness: 'codex', model: 'codex:gpt-5.4', initialMessage: { text: 'Keep the typed message' } });
});

test('an unavailable machine default sends with the available last-used model', async () => {
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'models.list' && (params as { harnesses: string[] }).harnesses.includes('claude')) return { models: {}, errors: { claude: 'Claude refused' } } as never;
    return source.call(method, params, options);
  } });
  await world.source.call('settings.set', { key: 'models.defaults', value: { defaultHarness: 'claude', defaultModels: { claude: 'claude:opus-5-5' }, defaultModelSettings: {} } });
  await world.source.call('settings.set', { key: 'models.lastUsed', value: { harness: 'pi', model: 'pi:default', settingsByHarness: {} } });
  await openNew(world);
  expect(screen.queryByText('Claude refused')).not.toBeOnTheScreen();
  await send(world, 'Use the last available model');
  expect(creates(world)[0]).toMatchObject({ harness: 'pi', model: 'pi:default' });
});

test('a draft without any available models names the failures and keeps Retry and the picker', async () => {
  let failed = true;
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'models.list' && failed) return { models: {}, errors: Object.fromEntries((params as { harnesses: string[] }).harnesses.filter(id => id === 'claude' || id === 'codex').map(id => [id, 'Sign in required'])) } as never;
    return source.call(method, params, options);
  } });
  await openNew(world);
  expect(screen.getByText(/Claude Code: Sign in required/)).toBeOnTheScreen();
  expect(screen.getByText(/Codex: Sign in required/)).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Retry' })).toBeOnTheScreen();
  await send(world, 'Do not start');
  expect(creates(world)).toEqual([]);
  await sheet(world, 'Choose model');
  expect(screen.queryByRole('radio', { name: 'Claude Code' })).not.toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Favorites' })).toBeOnTheScreen();
  await act(async () => closeSheet());
  await settle(world.scheduler);
  failed = false;
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
});

test('a chosen model removed from the catalog on reconnect falls back to an available model', async () => {
  let remove = false;
  const world = await launch({ call: source => async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'models.list' && remove) {
      const catalog = result as HostModelCatalog;
      return { ...catalog, models: { claude: catalog.models.claude } } as never;
    }
    return result;
  } });
  await openNew(world);
  await sheet(world, 'Model: Claude Opus 5.5');
  await pick(world, 'radio', 'Codex');
  await pick(world, 'radio', 'GPT-5.4, codex');
  remove = true;
  await act(async () => world.offline());
  await act(async () => world.online());
  await settle(world.scheduler);
  await send(world, 'Use an available model');
  expect(creates(world)[0]?.harness).toBe('claude');
});

// Owner 2026-10-12 (shot 06). Defects: the skills are asked for only when the sheet opens, so it
// fills in late; the sheet opens a second read; closing the sheet ends the page's read, so the next
// opening waits again; or leaving the page leaves its read open.
test("the page reads its skills when it opens, the sheet shows that read, and the read ends with the page", async () => {
  const world = await launch({ holdSkills: true });
  await openNew(world);
  expect(world.open('skills')).toBe(1);
  await sheet(world, 'Attach');
  await pick(world, 'button', 'Skills');
  await presentSheets();
  await settle(world.scheduler);
  expect(world.subscribes.filter(entry => entry.topic === 'skills')).toHaveLength(1);
  await act(async () => closeSheet());
  await settle(world.scheduler);
  expect(world.open('skills')).toBe(1);
  await swipeBack();
  expect(world.open('skills')).toBe(0);
});

test('a commands sheet cancelled before presentation closes its tap-time skills subscription', async () => {
  const world = await launch({ holdSkills: true });
  await act(async () => { void openSheet('commands', { machine: MOCK_MACHINE, projectId: 'project-atlas' }); closeSheet(); });
  await settle(world.scheduler);
  expect(world.open('skills')).toBe(0);
});

test('Clear sits at the end of the attachments row while the staged note leaves it room, and goes back above once the tiles fill the row', async () => {
  const world = await launch();
  await openNew(world);
  await sheet(world, 'Attach');
  await pick(world, 'button', 'Notes');
  await presentSheets();
  await settle(world.scheduler);
  await pick(world, 'button', 'Desktop architecture');
  await fireEvent(screen.getByLabelText('Message'), 'focus', { nativeEvent: {} });
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the build');
  await fireEvent(screen.getByTestId('new-session-clear'), 'layout', { nativeEvent: { layout: { x: 296, y: -42, width: 70, height: 34 } } });
  const row = screen.getByTestId('attachment-row');
  await fireEvent(row, 'layout', { nativeEvent: { layout: { x: -12, y: 0, width: 390, height: 72 } } });
  await fireEvent(row, 'contentSizeChange', 80, 72);
  expect(within(screen.getByTestId('attachment-row-end')).getByRole('button', { name: 'Clear' })).toBeOnTheScreen();
  expect(screen.queryByTestId('new-session-clear')).toBeNull();
  await fireEvent(row, 'contentSizeChange', 390 - 70, 72);
  expect(screen.queryByTestId('attachment-row-end')).toBeNull();
  expect(within(screen.getByTestId('new-session-clear')).getByRole('button', { name: 'Clear' })).toBeOnTheScreen();
});

test('unmounting the provider closes an unpresented commands subscription', async () => {
  const world = await launch({ holdSkills: true });
  await act(async () => { void openSheet('commands', { machine: MOCK_MACHINE, projectId: 'project-atlas' }); });
  expect(world.open('skills')).toBe(1);
  await world.view.unmount();
  expect(world.open('skills')).toBe(0);
});

test('a failed attachment-note list can be retried in the same sheet', async () => {
  let fail = true;
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'notes.list' && fail) { fail = false; throw new Error('Notes unavailable'); }
    return source.call(method, params, options);
  } });
  await openNew(world);
  await sheet(world, 'Attach');
  await pick(world, 'button', 'Notes');
  await presentSheets();
  await settle(world.scheduler);
  expect(screen.getByText('Notes unavailable')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  await pick(world, 'button', 'Desktop architecture');
  await send(world, 'With a note');
  expect(creates(world)[0]?.initialMessage?.presentation?.noteCard?.title).toBe('Desktop architecture');
});

test('a failed current-branch read is visible, blocks creation, and Retry clears it', async () => {
  let fail = true;
  const world = await launch({ call: source => async (method, params, options) => {
    if (method === 'git.branches' && fail) { fail = false; throw new Error('Branches unavailable'); }
    return source.call(method, params, options);
  } });
  await openNew(world);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Use the right base');
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  expect(screen.getByText('Branches unavailable')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(screen.queryByText('Branches unavailable')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
});

// Root E25. Defect: a new session without a picked project opens on the machine's first project
// even when it is archived, so the session lands where Home and Pinned hide it.
test('New session never starts in an archived project', async () => {
  const world = await launch();
  const first = (await world.source.call('projects.list', {}))[0]!;
  await world.source.call('projects.update', { projectId: first.id, archived: true });
  await settle(world.scheduler);
  await openNew(world);
  expect(screen.queryByRole('button', { name: `Project: ${first.name}` })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: /^Project: / })).toBeOnTheScreen();
  expect(world.called('models.list').at(-1)?.params).not.toEqual({ projectId: first.id });
});

// D251. Defects: a new session ignores the machine's fixed New chats choice or its access, keeps
// using this iPhone's own access, or an access pick isn't remembered as the machine's last used.
test("a new session starts with the machine's New chats harness, model and access, and remembers an access pick", async () => {
  const world = await launch();
  await world.source.call('settings.set', { key: 'models.defaults', value: { defaultHarness: 'codex', defaultModels: { codex: 'codex:gpt-5.4' }, defaultModelSettings: {}, runtimeMode: 'full-access' } });
  await settle(world.scheduler);
  await openNew(world);
  expect(screen.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Access: Full access' })).toBeOnTheScreen();
  await sheet(world, 'Access: Full access');
  await pick(world, 'radio', 'Auto');
  expect((await world.source.call('settings.get', { keys: ['models.lastUsed'] })).values[0]!.value).toMatchObject({ runtimeMode: 'auto' });
  await send(world, 'Start here');
  expect(creates(world).at(-1)).toMatchObject({ harness: 'codex', model: 'codex:gpt-5.4', runtimeMode: 'auto' });
});


/** Every `session` sync of `world` reads the messages its machine holds as refused, as at their window's end. */
function refuseHeld(world: World) {
  const original = world.source.subscribe;
  const refused = { code: 'unavailable' as const, message: 'The model is unavailable', retryable: false, uncertain: false };
  const mark = (sync: SessionSync): SessionSync => sync.kind !== 'snapshot' && sync.kind !== 'delta' ? sync
    : { ...sync, value: { ...sync.value, session: { ...sync.value.session, sending: sync.value.session.sending?.map(entry => ({ ...entry, refused })) } } } as SessionSync;
  world.source.subscribe = ((topic, params, handlers, options) => topic !== 'session' ? original(topic, params, handlers, options)
    : original(topic, params, { ...handlers, snapshot: (sync, cursor) => handlers.snapshot(mark(sync as SessionSync) as never, cursor), event: (sync, cursor) => handlers.event(mark(sync as SessionSync) as never, cursor) } as typeof handlers, options)) as typeof original;
}
/** Starts a first message in a new worktree, its window held by the machine. */
async function sendFirstInWorktree(world: World, text: string) {
  await worktreeByDefault();
  await openNew(world);
  await chooseProject(world, 'minicode');
  await send(world, text);
  const [created] = creates(world);
  expect(created?.initialMessage).toMatchObject({ text, undoMs: 2500 });
  return created!;
}
const removals = (world: World) => world.called('worktrees.remove').map(call => call.params);

// D9, D276. Defects: Undo of a first message the machine holds leaves the user on its empty chat,
// leaves the worktree this phone made for it, or restores a draft that would send into that removed worktree.
test('Undo of a held first message goes back to the New page with its draft and removes its new worktree', async () => {
  updatePrefs({ undoSend: true });
  const world = await launch();
  // Backend docs/protocol.md: a removal asks attached desktops for open editors and goes on with none;
  // the mock asks whichever client is attached, so this one answers that nothing is open.
  const stop = world.source.onClientRequest('editorPreflight', async () => ({ blockers: [] }));
  const created = await sendFirstInWorktree(world, 'Tidy the sidebar');
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.undoSend')).toHaveLength(1);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'NewSession', params: { projectId: 'project-minicode' } });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Tidy the sidebar');
  // Ruling 5: the machine deleted the session with its first message, so the worktree goes with no session to keep.
  expect(removals(world)).toEqual([{ projectId: 'project-minicode', path: created.worktreeCwd, force: false, keepSessions: false }]);
  const listed = await world.source.call('worktrees.list', { projectId: 'project-minicode' });
  expect(listed.worktrees.map(item => item.path)).not.toContain(created.worktreeCwd);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(worktreeCreates(world)).toHaveLength(2);
  expect(creates(world)[1]!.worktreeCwd).not.toBe(created.worktreeCwd);
  stop();
});

// D9, D276, ruling 4. Defects: a first message refused at its window's end vanishes or comes back on
// its own; Edit leaves the session and its worktree on the machine, or loses the draft.
test('a refused held first message stays as Not sent until Edit takes it back to the New page with its draft', async () => {
  updatePrefs({ undoSend: true });
  const world = await launch();
  const stop = world.source.onClientRequest('editorPreflight', async () => ({ blockers: [] }));
  refuseHeld(world);
  const created = await sendFirstInWorktree(world, 'Tidy the sidebar');
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  expect(screen.getByLabelText('Not sent')).toBeTruthy();
  expect(screen.getByText('The model is unavailable')).toBeTruthy();
  expect(world.called('sessions.undoSend')).toHaveLength(0);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
  await settle(world.scheduler);
  expect(world.called('sessions.undoSend')).toHaveLength(1);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'NewSession', params: { projectId: 'project-minicode' } });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Tidy the sidebar');
  expect(removals(world)).toEqual([{ projectId: 'project-minicode', path: created.worktreeCwd, force: false, keepSessions: false }]);
  stop();
});

// Ruling 3. Defects: a first message another device holds shows twice or not at all, offers Undo
// here, or locks this phone's composer.
test("another device's held first message shows once, as sending, with no Undo and no lock here", async () => {
  updatePrefs({ undoSend: true });
  const world = await launch();
  const { path } = await world.source.call('worktrees.create', { projectId: 'project-minicode', branch: 'mc/elsewhere', existing: false, base: 'HEAD' });
  const { sessionId } = await world.source.call('sessions.create', {
    projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', worktreeCwd: path, autoWorktreeBranch: 'mc/elsewhere',
    initialMessage: { text: 'Sent from the Mac', undoMs: 2500 },
  });
  await act(async () => { navigationRef.navigate('Chat', { machine: MOCK_MACHINE, sessionId, projectId: 'project-minicode' }); });
  await settle(world.scheduler);
  expect(screen.getAllByText('Sent from the Mac')).toHaveLength(1);
  expect(screen.queryByRole('button', { name: 'Undo send' })).toBeNull();
  expect(screen.getByLabelText('Message')).toHaveProp('editable', true);
});
