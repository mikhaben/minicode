import 'expo';
import '../app/runtime';
import { useEffect } from 'react';
import { act, render } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { PROJECT_COLORS } from '@minicode/core';
import { DEFAULT_APPEARANCE } from '@minicode/theme';
import { serveMachines } from '../testing/machines';
import { ToastHost } from '../ui/Toast';
import { projectMark, updateProject, useAppearanceEditor, useProjectAppearance } from './appearance';
import { loadPrefsSync, prefsSnapshot } from './prefs';

let editor!: ReturnType<typeof useAppearanceEditor>;
let resolved!: ReturnType<typeof useProjectAppearance>;
const mascots: string[][] = [[], [], []];
const cwd = '/Users/demo/code/minicode';
function Probe() {
  const current = useAppearanceEditor();
  const first = useProjectAppearance({ cwd, machine: 'atlas' });
  const second = useProjectAppearance({ cwd, machine: 'atlas' });
  const other = useProjectAppearance({ cwd, machine: 'borealis' });
  useEffect(() => { editor = current; resolved = first; });
  useEffect(() => { mascots[0].push(first.mascot.name); }, [first.mascot.name]);
  useEffect(() => { mascots[1].push(second.mascot.name); }, [second.mascot.name]);
  useEffect(() => { mascots[2].push(other.mascot.name); }, [other.mascot.name]);
  return null;
}
function setup() {
  for (const list of mascots) list.length = 0;
  const scheduler = createManualScheduler();
  const atlas = createMockHost({ scenario: 'demo', scheduler, environmentId: 'atlas' });
  const borealis = createMockHost({ scenario: 'demo', scheduler, environmentId: 'borealis' });
  scheduler.advance(0);
  serveMachines({ atlas, borealis });
  return { atlas, borealis, scheduler };
}
async function settle(scheduler: ReturnType<typeof createManualScheduler>) {
  // The session index tells its readers once per frame, which the test renderer runs as a timeout.
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
}
const mount = () => render(<><Probe /><ToastHost /></>);

// Root D17. Defect: the tint is written to a machine (so the phone's look depends on which machine
// answers), or it is lost on relaunch.
test('the tint is saved on this iPhone and survives a relaunch, and no machine is written', async () => {
  const { atlas, scheduler } = setup();
  await mount();
  expect(editor.appearance).toEqual(DEFAULT_APPEARANCE);
  await act(async () => { editor.update({ hue: 100 }); });
  await act(async () => { editor.update({ hue: 400 }); });
  await settle(scheduler);
  expect(editor.appearance).toMatchObject({ hue: 360 });
  await act(() => { editor.checkpoint(); });
  expect(loadPrefsSync().appearance).toMatchObject({ hue: 360 });
  expect((await atlas.call('client.document.get', { key: 'appearance.v1' })).value).toBeNull();
  await act(async () => { editor.reset(); });
  await act(() => { editor.apply(); });
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_APPEARANCE);
});

const projectOn = async (source: ReturnType<typeof createMockHost>) => (await source.call('projects.list', {})).find(project => project.cwd === cwd)!;

// Root D16, E36. Defects: a mascot pick that only the component which made it follows, one
// machine's pick showing on the same folder on another machine, or a cleared pick that stays.
test("a project's mascot comes from its fields on its machine, not another machine's, and clearing it restores the name hash", async () => {
  const { atlas, borealis, scheduler } = setup();
  await mount();
  await settle(scheduler);
  const initial = mascots[0][0];
  const other = initial === 'robot' ? 'cat' : 'robot';
  const project = await projectOn(atlas);
  await act(async () => { await updateProject('atlas', project.id, { mascot: other }); });
  await settle(scheduler);
  expect(mascots).toEqual([[initial, other], [initial, other], [initial]]);
  expect((await projectOn(borealis)).mascot).toBeUndefined();
  await act(async () => { await updateProject('atlas', project.id, { clearMascot: true }); });
  await settle(scheduler);
  expect(mascots[0]).toEqual([initial, other, initial]);
});

// Root D16. Defects: a custom color losing to an older palette pick, or a cleared color keeping the pick instead of the folder's.
test('a palette or custom color shows, and clearing it returns the folder color', async () => {
  const { atlas, scheduler } = setup();
  await mount();
  await settle(scheduler);
  const fallback = resolved.color;
  const project = await projectOn(atlas);
  await act(async () => { await updateProject('atlas', project.id, { colorIndex: 3 }); });
  await settle(scheduler);
  expect(resolved.color).toBe(PROJECT_COLORS[3]);
  await act(async () => { await updateProject('atlas', project.id, { customColor: '#abcdef' }); });
  await settle(scheduler);
  expect(resolved.color).toBe('#abcdef');
  await act(async () => { await updateProject('atlas', project.id, { clearColor: true }); });
  await settle(scheduler);
  expect(resolved.color).toBe(fallback);
});

// The desktop's `resolve_project_appearance`. Defects: an icon id the phone does not know draws
// nothing or crashes instead of the desktop's Code, or a mascot saved without a mascot identity, a
// logo or an unknown identity still draws a mark.
test("a project's mark follows the desktop's identity rule", () => {
  expect(projectMark({ identity: 'icon', icon: 'rocket' })).toEqual({ kind: 'icon', icon: 'rocket' });
  expect(projectMark({ identity: 'icon', icon: 'Rocket!' })).toEqual({ kind: 'icon', icon: 'code' });
  expect(projectMark({ identity: 'icon' })).toEqual({ kind: 'icon', icon: 'code' });
  expect(projectMark({ identity: 'mascot' })).toEqual({ kind: 'mascot' });
  for (const identity of [undefined, null, 'none', 'logo', 'unknown'] as const) expect(projectMark({ identity, icon: 'rocket' })).toEqual({ kind: 'none' });
  expect(projectMark(undefined)).toEqual({ kind: 'none' });
});

test('a logo identity draws its machine logo only once the machine reports a revision', () => {
  expect(projectMark({ identity: 'logo', id: 'p', logoRevision: '0123456789abcdef' })).toEqual({ kind: 'logo', projectId: 'p', revision: '0123456789abcdef' });
  expect(projectMark({ identity: 'logo', id: 'p' })).toEqual({ kind: 'none' });
  expect(projectMark({ identity: 'mascot', id: 'p', logoRevision: '0123456789abcdef' })).toEqual({ kind: 'mascot' });
});
