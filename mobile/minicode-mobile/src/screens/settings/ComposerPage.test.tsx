import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource } from '@minicode/host';
import { forgetBackendSettings } from '@minicode/core';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { MOCK_MACHINE, serveMachines } from '../../testing/machines';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync, prefsSnapshot } from '../../data/prefs';
import { disposeSessionIndexes } from '../../data/sessionIndex';
import { settleSheets } from '@minicode/modals/testing';
import { sheetFrames } from '../../testing/hostWire';
import { describingHarnesses } from '../../testing/harnessAccess';

beforeEach(() => {
  forgetBackendSettings(MOCK_MACHINE);
  forgetBackendSettings('peer');
});
afterEach(() => disposeSessionIndexes());

function setup() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const methods: string[] = [];
  const recorded: HostDataSource = { ...source, call: (method, params, options) => { methods.push(method); return source.call(method, params, options); } };
  Object.defineProperty(recorded, 'status', { get: () => source.status });
  Object.defineProperty(recorded, 'outbox', { get: () => source.outbox });
  serveMachines({ [MOCK_MACHINE]: recorded }, { [MOCK_MACHINE]: 'Demo' });
  return { scheduler, methods, source };
}
async function openComposer(scheduler: ReturnType<typeof createManualScheduler>) {
  await act(async () => { navigationRef.navigate('SettingsPage', { page: 'composer' }); });
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
}

test('fixing a last-used default and picking a replacement never saves substitute values', async () => {
  const { scheduler, source } = setup();
  await source.call('settings.set', { key: 'models.defaults', value: {} });
  await source.call('settings.set', { key: 'models.lastUsed', value: { harness: 'claude', model: 'claude:retired', settingsByHarness: { claude: { effort: 'low' } }, runtimeMode: 'full-access' } });
  await render(<App />);
  await openComposer(scheduler);
  const stored = async () => (await source.call('settings.get', { keys: ['models.defaults'] })).values[0]?.value;
  await fireEvent.press(screen.getByRole('switch', { name: 'Reuse last used' }));
  await openComposer(scheduler);
  expect(await stored()).toMatchObject({ defaultHarness: 'claude', defaultModels: { claude: 'claude:retired' }, defaultModelSettings: { claude: { effort: 'low' } }, runtimeMode: 'full-access' });
  await fireEvent.press(screen.getByRole('button', { name: 'Model' }));
  await sheetFrames();
  await act(async () => { settleSheets(); });
  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'GPT-5.4, codex' }));
  await openComposer(scheduler);
  expect(await stored()).toMatchObject({ defaultHarness: 'codex', defaultModels: { codex: 'codex:gpt-5.4' }, runtimeMode: 'full-access' });
});

// Root D14. Defects: the follow-up choice or checkout written to a machine instead of this iPhone,
// or a choice lost on relaunch.
test('Chat keeps follow-up and checkout on this phone for every machine', async () => {
  const { scheduler, methods } = setup();
  await render(<App />);
  await openComposer(scheduler);
  expect(screen.getByRole('header', { name: 'Chat' })).toBeOnTheScreen();
  expect(screen.getByRole('header', { name: 'Sending' })).toBeOnTheScreen();
  expect(screen.getAllByRole('radio').slice(0, 2).map(node => node.props.accessibilityLabel)).toEqual(['Steer', 'Queue']);
  expect(screen.queryByRole('button', { name: 'Machine' })).not.toBeOnTheScreen();
  expect(screen.getByRole('switch', { name: 'Undo send' })).toBeChecked();
  await fireEvent.press(screen.getByRole('switch', { name: 'Undo send' }));
  expect(screen.getByRole('switch', { name: 'Undo send' })).not.toBeChecked();
  expect(screen.getByRole('radio', { name: 'Steer' })).toBeChecked();
  expect(screen.getByText('Queue sends after the turn ends; Steer joins it without stopping a tool')).toBeOnTheScreen();
  // Owner, 2026-10-13: the phone has no Anchor prompts to top.
  expect(screen.queryByText('Anchor prompts to top')).not.toBeOnTheScreen();
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Queue' })); });
  expect(screen.getByText('Queue sends after the turn ends; Steer joins it without stopping a tool')).toBeOnTheScreen();
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Worktree' })); });
  expect(prefsSnapshot().prefs).toMatchObject({ followUp: 'queue', newSession: { checkout: 'worktree' } });
  let reloaded!: ReturnType<typeof loadPrefsSync>;
  await act(async () => { reloaded = loadPrefsSync(); });
  expect(reloaded).toMatchObject({ followUp: 'queue', undoSend: false, newSession: { checkout: 'worktree' } });
  expect(methods).not.toContain('settings.set');
});

// Defect: the shared picker scopes only New chats, idle compaction writes phone prefs or another
// daemon, or switching machines leaves the first machine's subscription driving the toggle.
test('Idle compaction shares the New chats machine selection and never changes phone prefs', async () => {
  const scheduler = createManualScheduler();
  const home = createMockHost({ scenario: 'demo', scheduler });
  const peer = createMockHost({ scenario: 'demo', scheduler, environmentId: 'peer' });
  await peer.call('settings.set', { key: 'sessions.idleCompaction', value: false });
  await peer.call('settings.set', { key: 'models.defaults', value: { defaultModels: {}, defaultModelSettings: {} } });
  serveMachines({ [MOCK_MACHINE]: home, peer }, { [MOCK_MACHINE]: 'Home', peer: 'Peer' });
  await render(<App />);
  await openComposer(scheduler);
  const originalPrefs = prefsSnapshot().prefs;
  const toggle = () => screen.getByRole('switch', { name: 'Idle compaction' });
  const stored = async (source: typeof home) => (await source.call('settings.get', { keys: ['sessions.idleCompaction'] })).values[0]!.value;
  expect(toggle()).toBeChecked();
  expect(screen.getByRole('switch', { name: 'Reuse last used' })).not.toBeChecked();
  await fireEvent.press(toggle());
  await openComposer(scheduler);
  expect(await stored(home)).toBe(false);
  expect(await stored(peer)).toBe(false);
  expect(prefsSnapshot().prefs).toEqual(originalPrefs);

  expect(screen.queryByRole('button', { name: 'Machine' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Chat, machine Home' }));
  await sheetFrames();
  await act(async () => { settleSheets(); });
  await fireEvent.press(screen.getByRole('radio', { name: 'Peer' }));
  await openComposer(scheduler);
  expect(toggle()).not.toBeChecked();
  expect(screen.getByRole('switch', { name: 'Reuse last used' })).toBeChecked();
  await fireEvent.press(toggle());
  await openComposer(scheduler);
  expect(await stored(peer)).toBe(true);
  expect(await stored(home)).toBe(false);
  expect(prefsSnapshot().prefs).toEqual(originalPrefs);

  await act(async () => {
    await home.call('settings.set', { key: 'sessions.idleCompaction', value: true });
    await home.call('settings.set', { key: 'sessions.idleCompaction', value: false });
    scheduler.advance(0);
  });
  expect(toggle()).toBeChecked();
  await act(async () => { await peer.call('settings.set', { key: 'sessions.idleCompaction', value: false }); scheduler.advance(0); });
  expect(toggle()).not.toBeChecked();
});

test('Resume automatically at reset defaults off, follows machine selection, and never changes phone prefs', async () => {
  const scheduler = createManualScheduler();
  const home = createMockHost({ scenario: 'demo', scheduler });
  const peer = createMockHost({ scenario: 'demo', scheduler, environmentId: 'peer' });
  await peer.call('settings.set', { key: 'sessions.autoResumeAtReset', value: true });
  serveMachines({ [MOCK_MACHINE]: home, peer }, { [MOCK_MACHINE]: 'Home', peer: 'Peer' });
  await render(<App />);
  await openComposer(scheduler);
  const originalPrefs = prefsSnapshot().prefs;
  const toggle = () => screen.getByRole('switch', { name: 'Resume automatically at reset' });
  const stored = async (source: typeof home) => (await source.call('settings.get', { keys: ['sessions.autoResumeAtReset'] })).values[0]!.value;
  expect(toggle()).not.toBeChecked();
  await fireEvent.press(toggle());
  await openComposer(scheduler);
  expect(await stored(home)).toBe(true);
  expect(await stored(peer)).toBe(true);
  expect(prefsSnapshot().prefs).toEqual(originalPrefs);

  await fireEvent.press(screen.getByRole('button', { name: 'Chat, machine Home' }));
  await sheetFrames();
  await act(async () => { settleSheets(); });
  await fireEvent.press(screen.getByRole('radio', { name: 'Peer' }));
  await openComposer(scheduler);
  expect(toggle()).toBeChecked();
  await fireEvent.press(toggle());
  await openComposer(scheduler);
  expect(await stored(peer)).toBe(false);
  expect(await stored(home)).toBe(true);
  expect(prefsSnapshot().prefs).toEqual(originalPrefs);

  await act(async () => {
    await home.call('settings.set', { key: 'sessions.autoResumeAtReset', value: false });
    await home.call('settings.set', { key: 'sessions.autoResumeAtReset', value: true });
    scheduler.advance(0);
  });
  expect(toggle()).not.toBeChecked();
  await act(async () => { await peer.call('settings.set', { key: 'sessions.autoResumeAtReset', value: true }); scheduler.advance(0); });
  expect(toggle()).toBeChecked();
});

// D251 (owner 2026-10-14). Defects: New chats keeps its own phone copy instead of the machine's
// models.defaults, so the desktop disagrees; turning Reuse last used off saves nothing a new chat
// uses; a fixed access is lost; or turning it back on leaves a default behind.
test('New chats switches the machine between Reuse last used and a fixed model and access', async () => {
  const { scheduler, source } = setup();
  await source.call('settings.set', { key: 'models.defaults', value: { defaultModels: {}, defaultModelSettings: {} } });
  await render(<App />);
  await openComposer(scheduler);
  const reuse = () => screen.getByRole('switch', { name: 'Reuse last used' });
  const stored = async () => (await source.call('settings.get', { keys: ['models.defaults'] })).values[0]!.value;
  expect(reuse()).toBeChecked();
  expect(screen.queryByRole('button', { name: 'Model' })).not.toBeOnTheScreen();
  await act(async () => { fireEvent.press(reuse()); });
  await openComposer(scheduler);
  expect(await stored()).toMatchObject({ defaultHarness: 'claude', defaultModels: { claude: 'claude:opus-5-5' }, runtimeMode: 'supervised' });
  expect(screen.getByRole('button', { name: 'Model' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Effort' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Access' })).toBeOnTheScreen();
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Access' })); });
  await sheetFrames();
  await act(async () => { settleSheets(); });
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Full access' })); });
  await openComposer(scheduler);
  expect(await stored()).toMatchObject({ defaultHarness: 'claude', runtimeMode: 'full-access' });
  await act(async () => { fireEvent.press(reuse()); });
  await openComposer(scheduler);
  expect(await stored()).toEqual({ defaultModels: {}, defaultModelSettings: {} });
});

// Backend model-fallback plan D400, D401. Defects: the phone keeps its own copy of the list instead
// of the machine's, a move or removal saves the wrong order, or a full list disables Add silently.
test('Fallback models reorders and removes the machine list, and shows its limit', async () => {
  const { scheduler, source } = setup();
  const gpt = { harness: 'codex', model: 'codex:gpt-5.4' };
  const pi = { harness: 'pi', model: 'pi:default' };
  const hidden = { harness: 'pi', model: 'pi:retired' };
  await source.call('settings.set', { key: 'models.pickerHidden', value: ['codex'] });
  await source.call('settings.set', { key: 'models.fallbacks', value: [gpt, hidden, pi] });
  await render(<App />);
  await openComposer(scheduler);
  const stored = async () => (await source.call('settings.get', { keys: ['models.fallbacks'] })).values[0]!.value;
  const choose = async (row: RegExp, action: string) => {
    await act(async () => { fireEvent.press(screen.getByRole('button', { name: row })); });
    await sheetFrames();
    await act(async () => { settleSheets(); });
    await act(async () => { fireEvent.press(screen.getByRole('button', { name: action })); });
    await openComposer(scheduler);
  };
  expect(screen.getByRole('header', { name: 'Fallback models' })).toBeOnTheScreen();
  await act(async () => source.simulateReconnect());
  expect(screen.getByRole('button', { name: /^1\. Codex/ })).toBeOnTheScreen();
  await openComposer(scheduler);
  expect(screen.getByRole('button', { name: /^1\. Codex/ })).toBeOnTheScreen();
  await choose(/^1\. Codex/, 'Move down');
  expect(await stored()).toEqual([pi, hidden, gpt]);
  await choose(/^1\. Pi/, 'Remove');
  expect(await stored()).toEqual([hidden, gpt]);
  expect(screen.getByRole('button', { name: 'Add fallback model' })).toBeEnabled();
  const full = [gpt, pi, { harness: 'claude', model: 'claude:opus-5-5' },
    { harness: 'opencode', model: 'opencode:glm-5' }, { harness: 'antigravity', model: 'antigravity:gemini-3.5-pro' }];
  await act(async () => { await source.call('settings.set', { key: 'models.fallbacks', value: full }); scheduler.advance(0); });
  await openComposer(scheduler);
  expect(screen.getByRole('button', { name: 'Add fallback model' })).toBeDisabled();
  expect(screen.getByText('Up to 5 fallback models')).toBeOnTheScreen();
});

type Drawn = { type: unknown; props: { d?: string }; children: readonly (Drawn | string)[] };
const pathsIn = (node: Drawn | string): string[] => typeof node === 'string' ? [] : [...(node.props.d ? [node.props.d] : []), ...node.children.flatMap(pathsIn)];
const points = (d: string) => (d.match(/-?\d+(\.\d+)?/g) ?? []).map(Number);

test("a fallback row shows its effort, the sheet's Effort row saves that entry's effort, and the moves are a matching pair offered only where they move", async () => {
  const { scheduler, source } = setup();
  const opus = { harness: 'claude', model: 'claude:opus-5-5', modelSettings: { effort: 'high' } };
  const gpt = { harness: 'codex', model: 'codex:gpt-5.4' };
  await source.call('settings.set', { key: 'models.fallbacks', value: [opus, gpt] });
  await render(<App />);
  await openComposer(scheduler);
  const stored = async () => (await source.call('settings.get', { keys: ['models.fallbacks'] })).values[0]!.value;
  const open = async (row: RegExp) => {
    await act(async () => { fireEvent.press(screen.getByRole('button', { name: row })); });
    await sheetFrames();
    await act(async () => { settleSheets(); });
  };
  expect(screen.getByRole('button', { name: /^1\. Claude Code · .+ · High$/ })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: /^2\. Codex · GPT-5\.4$/ })).toBeOnTheScreen();
  await open(/^1\. Claude Code/);
  const rows = screen.getAllByRole('button').map(row => row.props.accessibilityLabel as string);
  expect(rows.slice(rows.indexOf('Change model'), rows.indexOf('Remove') + 1)).toEqual(['Change model', 'Reasoning: High', 'Move down', 'Remove']);
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Reasoning: High' })); });
  await sheetFrames();
  await act(async () => { settleSheets(); });
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Low' })); });
  await openComposer(scheduler);
  expect(await stored()).toEqual([{ ...opus, modelSettings: { effort: 'low' } }, gpt]);
  expect(screen.getByRole('button', { name: /^1\. Claude Code · .+ · Low$/ })).toBeOnTheScreen();
  await open(/^2\. Codex/);
  const labels = screen.getAllByRole('button').map(row => row.props.accessibilityLabel as string);
  expect(labels.slice(labels.indexOf('Change model'), labels.indexOf('Remove') + 1)).toEqual(['Change model', 'Move up', 'Remove']);
  const up = points(pathsIn(screen.getByRole('button', { name: 'Move up' }) as unknown as Drawn).join(' '));
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Move up' })); });
  await openComposer(scheduler);
  await open(/^1\. Codex/);
  const down = points(pathsIn(screen.getByRole('button', { name: 'Move down' }) as unknown as Drawn).join(' '));
  expect(up.length).toBeGreaterThan(0);
  expect(up).toHaveLength(down.length);
  up.forEach((value, at) => expect(value).toBeCloseTo(at % 2 === 0 ? down[at]! : 24 - down[at]!, 2));
});

test('New chats access shows the mode the default harness applies and offers only its modes', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const described: HostDataSource = Object.assign(Object.create(source) as HostDataSource, { call: describingHarnesses(source) });
  Object.defineProperty(described, 'status', { get: () => source.status });
  serveMachines({ [MOCK_MACHINE]: described }, { [MOCK_MACHINE]: 'Demo' });
  await source.call('settings.set', { key: 'models.defaults', value: { defaultHarness: 'pi', defaultModels: { pi: 'pi:default' }, defaultModelSettings: { pi: {} }, runtimeMode: 'auto' } });
  await render(<App />);
  await openComposer(scheduler);
  const stored = async () => (await source.call('settings.get', { keys: ['models.defaults'] })).values[0]?.value;
  const access = () => screen.getByRole('button', { name: 'Access' });
  expect(within(access()).getByText('Supervised')).toBeOnTheScreen();
  await act(async () => { fireEvent.press(access()); });
  await sheetFrames();
  await act(async () => { settleSheets(); });
  expect(screen.getAllByRole('radio').filter(row => ['Supervised', 'Auto-accept edits', 'Auto', 'Full access'].includes(row.props.accessibilityLabel)).map(row => row.props.accessibilityLabel))
    .toEqual(['Supervised', 'Auto-accept edits', 'Full access']);
  expect(screen.getByRole('radio', { name: 'Supervised' })).toBeChecked();
  await act(async () => { fireEvent.press(screen.getByRole('radio', { name: 'Supervised' })); });
  await openComposer(scheduler);
  expect(await stored()).toMatchObject({ defaultHarness: 'pi', runtimeMode: 'auto' });
  await fireEvent.press(screen.getByRole('button', { name: 'Model' }));
  await sheetFrames();
  await act(async () => { settleSheets(); });
  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'GPT-5.4, codex' }));
  await openComposer(scheduler);
  expect(await stored()).toMatchObject({ defaultHarness: 'codex', runtimeMode: 'auto' });
  expect(within(access()).getByText('Auto')).toBeOnTheScreen();
});
