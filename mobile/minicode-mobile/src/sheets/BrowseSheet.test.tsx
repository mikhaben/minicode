import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostDirectory, HostProject } from '@minicode/protocol';
import { savedMachines } from '../data/machineList';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { MotionProvider } from '../motion/MotionProvider';
import { counted, settle } from '../testing/home';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';
import { A_FILE_TEXT, BrowseSheet, NO_FOLDER_TEXT } from './BrowseSheet';
import { SHEETS } from './registry';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(MOCK_MACHINE); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

async function launch() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const recorded = counted(source);
  serveDemo(recorded.host as HostDataSource);
  const resolve = jest.fn<void, [HostProject]>();
  const start = () => SHEETS.browse.prefetch!({ machineKey: MOCK_MACHINE }) as Promise<HostDirectory>;
  const view = await render(<MotionProvider><BrowseSheet machineKey={MOCK_MACHINE} data={start()} resolve={resolve} /></MotionProvider>);
  await settle(scheduler);
  return { scheduler, source, resolve, view, start, ...recorded };
}
type World = Awaited<ReturnType<typeof launch>>;
const field = () => screen.getByLabelText('Folder path');
async function type(world: Pick<World, 'scheduler'>, text: string) {
  await fireEvent.changeText(field(), text);
  await settle(world.scheduler);
  await settle(world.scheduler);
}
const select = () => screen.getByRole('button', { name: /^(Select|Added)$/ });

// Root D30, E27. Defects: a typed path to a missing folder or a file that adds a project anyway,
// creates a folder, or loses the list the user was in.
test('a path to nothing never calls projects.add', async () => {
  const world = await launch();
  expect(field()).toHaveDisplayValue('/Users/demo');
  await type(world, '/Users/demo/nowhere/');
  expect(screen.getByText(NO_FOLDER_TEXT)).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Open code' })).toBeOnTheScreen();
  expect(select()).toBeDisabled();
  await type(world, '/Users/demo/code/minicode/README.md');
  expect(screen.getByText(A_FILE_TEXT)).toBeOnTheScreen();
  expect(select()).toBeDisabled();
  await fireEvent.press(select());
  await type(world, '/Users/demo/co');
  expect(screen.queryByText(NO_FOLDER_TEXT)).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Open code' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open writing' })).not.toBeOnTheScreen();
  expect(select()).toBeDisabled();
  expect(world.called('projects.add')).toEqual([]);
  expect(world.called('files.create')).toEqual([]);
});

// Root D30. Defects: Select adding the folder the user typed past or a listed row instead of the
// one shown, a folder that already is a project offered again, or the next browse opening at home
// or inside the project just added instead of among its siblings.
test('Select adds the folder you are in and the next browse starts in the folder it was added from', async () => {
  const world = await launch();
  await fireEvent.press(screen.getByRole('button', { name: 'Open code' }));
  await settle(world.scheduler);
  expect(field()).toHaveDisplayValue('/Users/demo/code');
  await fireEvent.press(screen.getByRole('button', { name: 'Open minicode' }));
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Added' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Back' }));
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Open minicode-worktrees' }));
  await settle(world.scheduler);
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Select' })); });
  await settle(world.scheduler);
  expect(world.called('projects.add').map(call => call.params)).toEqual([{ cwd: '/Users/demo/code/minicode-worktrees' }]);
  expect(world.resolve).toHaveBeenCalledWith(expect.objectContaining({ cwd: '/Users/demo/code/minicode-worktrees' }));
  expect(savedMachines().find(machine => machine.environmentId === MOCK_MACHINE)?.lastAddFolder).toBe('/Users/demo/code');
  await expect(world.start()).resolves.toMatchObject({ path: '/Users/demo/code' });
});

// Root D30. Defect: a typed `~` sent to the machine as is, which refuses it as not absolute.
test("a typed ~ path opens under the machine's home folder", async () => {
  const world = await launch();
  await type(world, '~/code/');
  expect(screen.getByRole('button', { name: 'Open minicode' })).toBeOnTheScreen();
  await type(world, '~/wri');
  expect(screen.getByRole('button', { name: 'Open writing' })).toBeOnTheScreen();
  await type(world, '~');
  expect(screen.getByRole('button', { name: 'Open code' })).toBeOnTheScreen();
  const paths = world.called('projects.browse').map(call => (call.params as { path?: string }).path);
  expect(paths.filter(path => path?.startsWith('~'))).toEqual([]);
  expect(paths).toContain('/Users/demo/code');
});

// Defects: dot folders crowding the list by default, Show hidden folders not bringing them back, or a
// typed name that starts with a dot unable to reach one.
test('folders whose name starts with a dot stay out until Settings shows them or a typed name starts with a dot', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  const home: HostDirectory = { path: '/Users/demo', parent: '/Users', truncated: false, entries: [
    { name: '.config', path: '/Users/demo/.config' }, { name: 'code', path: '/Users/demo/code' },
  ] };
  await render(<MotionProvider><BrowseSheet machineKey={MOCK_MACHINE} data={Promise.resolve(home)} resolve={jest.fn()} /></MotionProvider>);
  await settle(scheduler);
  const hidden = () => screen.queryByRole('button', { name: 'Open .config' });
  expect(screen.getByRole('button', { name: 'Open code' })).toBeOnTheScreen();
  expect(hidden()).not.toBeOnTheScreen();
  await type({ scheduler }, '/Users/demo/.c');
  expect(hidden()).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open code' })).not.toBeOnTheScreen();
  await type({ scheduler }, '/Users/demo');
  expect(hidden()).not.toBeOnTheScreen();
  await act(async () => { updatePrefs({ showHiddenFolders: true }); });
  expect(hidden()).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Open code' })).toBeOnTheScreen();
});

// Plan D8. Defect: a folder the machine registered for an agent's work reads "Added", so the user
// can never add it, or adding it forks a second project.
test('a folder registered for work can be added, under the id it has', async () => {
  const world = await launch();
  const work = await world.source.call('projects.open', { cwd: '/Users/demo/code/minicode-worktrees' });
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Open code' }));
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Open minicode-worktrees' }));
  await settle(world.scheduler);
  expect(select()).toHaveAccessibleName('Select');
  await act(async () => { fireEvent.press(select()); });
  await settle(world.scheduler);
  expect(world.resolve).toHaveBeenCalledWith({ id: work.id, cwd: work.cwd, name: work.name });
  expect((await world.source.call('projects.list', {})).filter(project => project.cwd === work.cwd)).toHaveLength(1);
});
