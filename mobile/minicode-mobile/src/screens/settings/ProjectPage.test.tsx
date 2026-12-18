import 'expo';
import '../../app/runtime';
import { processColor, StyleSheet } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { projectMascot, projectTitle, resolveProjectAppearance } from '@minicode/core';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { presentSheets, settle } from '../../testing/home';
import { serveDemo } from '../../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

type Call = { method: string; params: unknown; env?: string };
/** The demo machine with every call recorded; `refuse` makes it refuse a method. */
async function launch(refuse?: string) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const calls: Call[] = [];
  serveDemo(Object.create(source, { call: { value: ((method, params, options) => {
    calls.push({ method, params, env: options?.env });
    return method === refuse ? Promise.reject(new HostError('Project store is read-only')) : source.call(method, params, options);
  }) as HostDataSource['call'] } }) as HostDataSource);
  await render(<App />);
  await settle(scheduler);
  return { scheduler, source, calls };
}
const go = (name: string, params?: object) => act(async () => { (navigationRef.navigate as (name: string, params?: object) => void)(name, params); });

// Root D16, R11. Defects: a rename kept on this phone or written as anything but the project's
// label on its machine; the folder editable or cut to one line; a Machine row with one machine.
test('Name saves the label on the project, and the folder is read-only', async () => {
  const { scheduler, calls } = await launch();
  await go('SettingsPage', { page: 'projects' });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'atlas-api' }));
  await settle(scheduler);
  expect(screen.getByRole('header', { name: 'atlas-api' })).toBeOnTheScreen();
  expect(screen.getByText('/Users/demo/code/atlas-api')).toBeOnTheScreen();
  // Defect: the path sits in the value slot, one line, squeezing the label to "F..".
  expect(screen.getByText('/Users/demo/code/atlas-api').props.numberOfLines).toBeUndefined();
  expect(screen.queryByRole('button', { name: 'Folder' })).not.toBeOnTheScreen();
  expect(screen.queryByText('Machine')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Name' }));
  await presentSheets();
  await fireEvent.changeText(screen.getByLabelText('Project name'), 'Atlas');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(calls.filter(call => call.method === 'projects.update')).toEqual([{ method: 'projects.update', params: { projectId: 'project-atlas', label: 'Atlas' }, env: 'mock-local' }]);
  expect(screen.getByRole('header', { name: 'Atlas' })).toBeOnTheScreen();
});

// Root E25, E26 (C-I-SETTINGS). Defects: Archive project asking first, the project or its sessions
// staying on Home, or Archived not listing it.
test('archiving a project hides it from Home and lists it in Archived', async () => {
  const { scheduler, source } = await launch();
  expect(screen.getByRole('button', { name: 'atlas-api, 3 sessions' })).toBeOnTheScreen();
  await go('Project', { machine: 'mock-local', projectId: 'project-atlas' });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Archive project' }));
  await settle(scheduler);
  expect((await source.call('projects.list', {})).find(project => project.id === 'project-atlas')?.archived).toBe(true);
  await go('Home');
  await settle(scheduler);
  expect(screen.queryByRole('button', { name: 'atlas-api, 3 sessions' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Review atlas-api/ })).not.toBeOnTheScreen();
  await go('Archived');
  await settle(scheduler);
  expect(screen.getByRole('header', { name: 'Projects' })).toBeOnTheScreen();
  expect(screen.getByLabelText('atlas-api')).toBeOnTheScreen();
});

// Root E25. Defect: a refused archive reported as done, with the page closed as if the project were
// archived.
test('a refused archive says so and keeps the project page', async () => {
  const { scheduler, source } = await launch('projects.update');
  await go('Project', { machine: 'mock-local', projectId: 'project-atlas' });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Archive project' }));
  await settle(scheduler);
  expect(screen.getByText(/^Couldn't save the project: /)).toBeOnTheScreen();
  expect(screen.queryByText('Archived atlas-api')).not.toBeOnTheScreen();
  expect(navigationRef.getCurrentRoute()?.name).toBe('Project');
  expect((await source.call('projects.list', {})).find(project => project.id === 'project-atlas')?.archived).toBeUndefined();
});

// Owner ruling (2026-10-13), reversing part 3 I3.5's name-only rows. Defects: a row without its
// mascot, or one drawn from the name hash instead of the mascot and color saved on the machine.
test("Settings › Projects rows show each project's mascot in its color", async () => {
  const { scheduler, source } = await launch();
  const listed = (await source.call('projects.list', {})).filter(project => !project.archived);
  expect(listed.length).toBeGreaterThan(1);
  for (const project of listed) await source.call('projects.update', { projectId: project.id, identity: 'mascot' });
  await source.call('projects.update', { projectId: 'project-atlas', mascot: 'crab', customColor: '#fbbf24' });
  await go('SettingsPage', { page: 'projects' });
  await settle(scheduler);
  const projects = (await source.call('projects.list', {})).filter(project => !project.archived);
  for (const project of projects) {
    const { mascot, color } = resolveProjectAppearance(project.cwd, project);
    const rest = within(screen.getByRole('button', { name: projectTitle(project) })).getByTestId('mascot-rest', { includeHiddenElements: true });
    expect(rest.props).toMatchObject({ d: mascot.restPath, fill: { payload: processColor(color) } });
  }
  const atlas = within(screen.getByRole('button', { name: 'atlas-api' })).getByTestId('mascot-rest', { includeHiddenElements: true });
  expect(atlas.props).toMatchObject({ d: projectMascot('atlas-api', 'crab').restPath, fill: { payload: processColor('#fbbf24') } });
});

test('Settings › Projects reserves no icon space for a project without a mark', async () => {
  const { scheduler, source } = await launch();
  await source.call('projects.update', { projectId: 'project-atlas', identity: 'mascot' });
  const plain = (await source.call('projects.list', {})).find(project => !project.archived && project.id !== 'project-atlas' && !project.identity)!;
  await go('SettingsPage', { page: 'projects' });
  await settle(scheduler);
  const first = (name: string) => {
    const node = screen.getByRole('button', { name }).children[0];
    if (!node || typeof node === 'string') throw new Error(`${name} has no styled first child`);
    return StyleSheet.flatten(node.props.style);
  };
  expect(first(projectTitle(plain))).toMatchObject({ flex: 1 });
  expect(first('atlas-api')).toMatchObject({ width: 22 });
});

test('the Icon sheet offers Mascot, Icon and Color blocks with the desktop’s ten icons, and an icon pick saves its identity', async () => {
  const { scheduler, calls } = await launch();
  await go('Project', { machine: 'mock-local', projectId: 'project-atlas' });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Icon' }));
  await presentSheets();
  const labels = screen.getAllByRole('header').map(item => item.props.children as string);
  expect(labels.slice(labels.indexOf('Mascot'))).toEqual(['Mascot', 'Icon', 'Color']);
  const icons = ['Code', 'Globe', 'Rocket', 'Book', 'Terminal', 'Package', 'Test tube', 'Database', 'Phone', 'Paint'];
  for (const name of icons) expect(screen.getByRole('radio', { name })).toBeOnTheScreen();
  expect(screen.getAllByTestId(/^icon-choice:/)).toHaveLength(10);
  await fireEvent.press(screen.getByRole('radio', { name: 'Rocket' }));
  await settle(scheduler);
  expect(calls.filter(call => call.method === 'projects.update').at(-1)?.params).toEqual({ projectId: 'project-atlas', identity: 'icon', icon: 'rocket' });
  expect(screen.getByRole('radio', { name: 'Rocket' })).toBeChecked();
});

test("a project's logo on its machine draws in Settings › Projects and on Home from the wire revision, and a new revision replaces it", async () => {
  const { scheduler, source, calls } = await launch();
  const svg = (fill: string) => Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="${fill}"/></svg>`).toString('base64');
  await source.call('projects.logo.set', { projectId: 'project-atlas', contentType: 'image/svg+xml', data: svg('#7c5cff') });
  await settle(scheduler);
  expect(within(screen.getByRole('button', { name: 'atlas-api, 3 sessions' })).getByTestId('project-logo:svg', { includeHiddenElements: true })).toBeOnTheScreen();
  await go('SettingsPage', { page: 'projects' });
  await settle(scheduler);
  const logo = () => within(screen.getByRole('button', { name: 'atlas-api' })).getByTestId('project-logo:svg', { includeHiddenElements: true });
  expect(calls.filter(call => call.method === 'projects.logo.get')).toHaveLength(1);
  await source.call('projects.logo.set', { projectId: 'project-atlas', contentType: 'image/svg+xml', data: svg('#22c55e') });
  await settle(scheduler);
  expect(logo()).toBeOnTheScreen();
  expect(calls.filter(call => call.method === 'projects.logo.get')).toHaveLength(2);
  await source.call('projects.logo.clear', { projectId: 'project-atlas' });
  await settle(scheduler);
  expect(within(screen.getByRole('button', { name: 'atlas-api' })).queryByTestId(/^project-logo:/, { includeHiddenElements: true })).toBeNull();
});

test("a logo of an image type this phone doesn't know draws the failed mark instead of an image", async () => {
  const { scheduler, source } = await launch();
  const call = source.call.bind(source) as HostDataSource['call'];
  jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'projects.logo.get'
    ? call(method, params, options).then(logo => ({ ...(logo as object), contentType: 'image/avif' }))
    : call(method, params, options)) as HostDataSource['call']);
  const svg = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"/>').toString('base64');
  await source.call('projects.logo.set', { projectId: 'project-atlas', contentType: 'image/svg+xml', data: svg });
  await settle(scheduler);
  const row = within(screen.getByRole('button', { name: 'atlas-api, 3 sessions' }));
  expect(row.getByTestId('project-logo:failed', { includeHiddenElements: true })).toBeOnTheScreen();
  expect(row.queryByTestId(/^project-logo:(svg|image)$/, { includeHiddenElements: true })).toBeNull();
});

test('a failed logo is read again when the projects feed changes, not each time its mark mounts', async () => {
  const { scheduler, source, calls } = await launch();
  const call = source.call.bind(source) as HostDataSource['call'];
  let refuse = true;
  jest.spyOn(source, 'call').mockImplementation(((method, params, options) => method === 'projects.logo.get' && refuse
    ? Promise.reject(new HostError('Logo store unavailable'))
    : call(method, params, options)) as HostDataSource['call']);
  const svg = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"/>').toString('base64');
  await source.call('projects.logo.set', { projectId: 'project-atlas', contentType: 'image/svg+xml', data: svg });
  await settle(scheduler);
  const reads = () => calls.filter(entry => entry.method === 'projects.logo.get').length;
  expect(within(screen.getByRole('button', { name: 'atlas-api, 3 sessions' })).getByTestId('project-logo:failed', { includeHiddenElements: true })).toBeOnTheScreen();
  expect(reads()).toBe(1);
  await go('SettingsPage', { page: 'projects' });
  await settle(scheduler);
  const mark = () => within(screen.getByRole('button', { name: 'atlas-api' }));
  expect(mark().getByTestId('project-logo:failed', { includeHiddenElements: true })).toBeOnTheScreen();
  expect(reads()).toBe(1);
  refuse = false;
  await source.call('projects.update', { projectId: 'project-atlas', mascot: 'ghost' });
  await settle(scheduler);
  expect(reads()).toBe(2);
  expect(mark().getByTestId('project-logo:svg', { includeHiddenElements: true })).toBeOnTheScreen();
});
