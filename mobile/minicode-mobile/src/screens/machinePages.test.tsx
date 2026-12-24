import 'expo';
import '../app/runtime';
import { act, fireEvent, screen } from '@testing-library/react-native';
import { CONNECTING_SHOWN_AFTER_MS, RECONNECT_GRACE_MS } from '@minicode/core';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { DEMO } from '../testing/chat';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/**
 * The rule every page of one machine follows (Lane B, 2026-11-02): what the page holds stays
 * readable under the machine's banner, a control that would send to it is disabled while it cannot
 * answer, and the page takes changes again in place once it is back.
 */
async function open(world: ChatWorld, name: string, params?: object) {
  await act(async () => { (navigationRef.navigate as (name: string, params?: object) => void)(name, params); });
  await settle(world.scheduler);
}
/** The connection drops and the grace runs out: the machine is offline. */
async function offline(world: ChatWorld) {
  await act(async () => { world.drop(); });
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
}
async function back(world: ChatWorld) {
  await act(async () => { world.online(); });
  await settle(world.scheduler);
}
const banner = () => screen.queryByLabelText(/^Demo is offline/);
const button = (name: string | RegExp) => screen.getByRole('button', { name });

// Defects: a project's Name, Icon or Archive sends to a machine that cannot answer, the page keeps
// no banner to say why, or it stays read-only (or navigates away) once the machine is back.
test("a project's page reads under the banner while its machine is offline, and edits again in place once it is back", async () => {
  const world = await launchChat();
  await open(world, 'Project', { machine: DEMO, projectId: 'project-atlas' });
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  for (const name of [/^Name/, /^Icon/, 'Archive project']) expect(button(name)).toBeDisabled();
  await back(world);
  expect(banner()).not.toBeOnTheScreen();
  for (const name of [/^Name/, /^Icon/, 'Archive project']) expect(button(name)).toBeEnabled();
  expect(navigationRef.getCurrentRoute()?.name).toBe('Project');
});

// Defects: the archive vanishes behind the offline state, or Unarchive fires at a machine that cannot answer.
test('Archived keeps its rows under the banner while the machine is offline, without Unarchive', async () => {
  const world = await launchChat();
  await open(world, 'Archived');
  const rows = screen.getAllByRole('button', { name: 'Unarchive' }).length;
  expect(rows).toBeGreaterThan(0);
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(screen.queryByTestId('empty-unreachable')).not.toBeOnTheScreen();
  const unarchive = screen.getAllByRole('button', { name: 'Unarchive' });
  expect(unarchive).toHaveLength(rows);
  for (const each of unarchive) expect(each).toBeDisabled();
});

// Defects: a machine's New chats or Sessions settings change while it cannot save them, or this
// iPhone's own choices lock with it.
test("Chat settings keep this iPhone's choices and lock only the machine's while it is offline", async () => {
  const world = await launchChat();
  await open(world, 'SettingsPage', { page: 'composer' });
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(screen.getByRole('switch', { name: 'Idle compaction' })).toBeDisabled();
  expect(screen.getByRole('switch', { name: 'Resume automatically at reset' })).toBeDisabled();
  expect(screen.getByRole('switch', { name: 'Reuse last used' })).toBeDisabled();
  expect(screen.getByRole('switch', { name: 'Undo send' })).toBeEnabled();
});

// Defects: the logins on screen vanish behind the offline state, or Add account opens a flow the machine cannot run.
test('Accounts keeps its logins under the banner while the machine is offline, without Add account', async () => {
  const world = await launchChat();
  await open(world, 'Accounts', { machine: DEMO });
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(screen.queryByTestId('empty-unreachable')).not.toBeOnTheScreen();
  expect(button('Add account')).toBeDisabled();
});

// Defect: the skills read this run vanish behind the offline state.
test('Skills keeps the skills it read under the banner while the machine is offline', async () => {
  const world = await launchChat();
  await open(world, 'SettingsPage', { page: 'skills' });
  const skills = screen.getAllByRole('button').filter(node => node.props.accessibilityLabel?.includes('claude')).length;
  expect(skills).toBeGreaterThan(0);
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(screen.getAllByRole('button').filter(node => node.props.accessibilityLabel?.includes('claude'))).toHaveLength(skills);
});

// Defects: a note opens for editing on a machine that cannot save it, the page has no banner, or a
// note this iPhone never read shows a spinner forever instead of saying why.
test('a note reads under the banner without Edit while its machine is offline; one never read says why', async () => {
  const world = await launchChat();
  await open(world, 'Note', { machine: DEMO, noteId: 'note-architecture' });
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(button('Edit')).toBeDisabled();
  await open(world, 'Note', { machine: DEMO, noteId: 'note-never-read' });
  expect(screen.getByTestId('empty-unreachable')).toBeOnTheScreen();
});

// Defects: an automation's switch or Delete sends to a machine that cannot answer, or the page has no banner.
test('an automation reads under the banner without its switch or Delete while its machine is offline', async () => {
  const world = await launchChat();
  await open(world, 'Automation', { machine: DEMO, id: 'daily-review' });
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(screen.getByRole('switch', { name: 'Enabled' })).toBeDisabled();
  await fireEvent.press(button('More actions'));
  await presentSheets();
  expect(button('Delete automation')).toBeDisabled();
});

test("Runs says why it is empty when opened offline, lists the history once back, and keeps it through the next drop", async () => {
  const world = await launchChat();
  await offline(world);
  await open(world, 'AutomationRuns', { machine: DEMO, id: 'daily-review' });
  expect(screen.getByTestId('empty-unreachable')).toBeOnTheScreen();
  await back(world);
  expect(screen.getByText(/Scheduled · 1m$/)).toBeOnTheScreen();
  await offline(world);
  expect(banner()).toBeOnTheScreen();
  expect(screen.getByText(/Scheduled · 1m$/)).toBeOnTheScreen();
});

// Chat's rule (offline.test.tsx) on a new session. Defects: a blip locks the draft and says
// "Offline", or past the grace the field stays editable with nothing saying why.
test('a new session keeps its draft editable through the grace, then says the machine is offline', async () => {
  const world = await launchChat();
  await open(world, 'NewSession', { machine: DEMO, projectId: 'project-minicode' });
  const field = () => screen.getByLabelText('Message');
  await fireEvent.changeText(field(), 'Start here');
  await act(async () => { world.drop(); });
  expect(field().props.editable).toBe(true);
  expect(field().props.placeholder).not.toBe('Offline. Your draft stays here.');
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(field().props.editable).toBe(false);
  expect(field()).toHaveDisplayValue('Start here');
  expect(banner()).toBeOnTheScreen();
});

// Ruling 6 and the shared words. Defects: a blip reads "Demo is offline" at once, or past the grace
// the page has no Retry; the sections do not come back in place.
test('the monitor says it is reconnecting inside the grace, offers Retry past it, and reads again once back', async () => {
  const world = await launchChat();
  await open(world, 'MachineMonitor', { machineId: DEMO });
  await act(async () => { world.drop(); });
  expect(screen.queryByText('Demo is offline')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByText('Reconnecting to Demo')).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(button('Retry')).toBeOnTheScreen();
  await back(world);
  expect(screen.queryByTestId('empty-unreachable')).not.toBeOnTheScreen();
  expect(navigationRef.getCurrentRoute()?.name).toBe('MachineMonitor');
});
