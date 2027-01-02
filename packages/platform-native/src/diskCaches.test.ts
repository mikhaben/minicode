import type { SavedLists } from '@minicode/client';
import type { HostProject, HostSessionSummary } from '@minicode/protocol';
import { createDiskCaches, DISK_WRITE_DELAY_MS, LIST_CACHE_BYTES } from './diskCaches';
import { fakeFileSystem } from './testing/fakeFileSystem';

jest.mock('expo-file-system', () => require('./testing/fakeFileSystem').expoFileSystemModule);

const CACHE = fakeFileSystem.roots.cache;
const project: HostProject = { id: 'project-a', name: 'alpha', cwd: '/synthetic/alpha' };
const summary = (id: string, title: string): HostSessionSummary => ({
  id, projectId: project.id, title, cwd: project.cwd, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised',
  status: 'idle', revision: 3, createdAt: 1, updatedAt: 2, draft: true, latestTurn: { runId: 'run', state: 'settled' },
});
const lists = (title: string, savedAt = 5): SavedLists => ({
  savedAt, projects: [project], lists: { [project.id]: { summaries: [summary('same', title)], cursor: 'cursor-1', pinned: ['same'], build: 'build-1' } },
});
function appState() {
  const listeners = new Set<(state: string) => void>();
  const value = { currentState: 'active', addEventListener: (_event: 'change', listener: (state: string) => void) => { listeners.add(listener); return { remove: () => listeners.delete(listener) }; } };
  return { value, set(state: string) { value.currentState = state; for (const listener of listeners) listener(state); } };
}
const draftEnvironment = (key: string) => { const at = key.indexOf(':'); return at > 0 ? key.slice(0, at) : undefined; };
const listFiles = () => fakeFileSystem.files().filter(uri => uri.startsWith(`${CACHE}lists/`));
const moves = () => fakeFileSystem.operations().filter(entry => entry.op === 'move').length;
function onDisk(write: (caches: ReturnType<typeof createDiskCaches>) => void) {
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  write(caches); caches.dispose();
  return createDiskCaches({ appState: appState().value, draftEnvironment });
}
beforeEach(() => { fakeFileSystem.reset(); jest.useFakeTimers(); });
afterEach(() => { jest.clearAllTimers(); jest.useRealTimers(); });

test('a burst of saves reaches disk once, two seconds after its first save, with the latest lists', () => {
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  for (let round = 0; round < 50; round++) { caches.lists.write('one', lists(`Title ${round}`, round)); jest.advanceTimersByTime(DISK_WRITE_DELAY_MS / 100); }
  expect(moves()).toBe(0);
  expect(caches.lists.read('one')!.lists[project.id]!.summaries[0]!.title).toBe('Title 49');
  jest.advanceTimersByTime(DISK_WRITE_DELAY_MS / 2);
  expect(moves()).toBe(1);
  jest.advanceTimersByTime(DISK_WRITE_DELAY_MS * 5);
  expect(moves()).toBe(1);
  expect(createDiskCaches({ appState: appState().value, draftEnvironment }).lists.read('one')).toEqual(lists('Title 49', 49));
});

test('saves still waiting reach disk as soon as the app leaves the foreground', () => {
  const state = appState(), caches = createDiskCaches({ appState: state.value, draftEnvironment });
  caches.lists.write('one', lists('Waiting'));
  caches.values.write('one', 'settings:{}', { value: { revision: 1 }, savedAt: 9 });
  state.set('inactive');
  expect(moves()).toBe(2);
  state.set('background');
  expect(moves()).toBe(2);
  const reopened = createDiskCaches({ appState: appState().value, draftEnvironment });
  expect(reopened.lists.read('one')!.lists[project.id]!.summaries[0]!.title).toBe('Waiting');
  expect(reopened.values.read('one', 'settings:{}')).toEqual({ value: { revision: 1 }, savedAt: 9 });
  caches.dispose();
});

test('a change to one project encodes that project alone, and the file still holds every project', () => {
  const encodes: string[] = [];
  const tracked = (id: string, title: string) => Object.defineProperty(summary(id, title), 'toJSON', { value(this: HostSessionSummary) { encodes.push(this.id); return { ...this }; } });
  const list = (id: string, title: string) => ({ summaries: [tracked(id, title)], cursor: undefined, pinned: [] });
  const projects = [project, { ...project, id: 'project-b' }];
  const first: SavedLists = { savedAt: 1, projects, lists: { [project.id]: list('a', 'A'), 'project-b': list('b', 'B') } };
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  caches.lists.write('one', first); caches.flush();
  expect(encodes.sort()).toEqual(['a', 'b']);
  encodes.length = 0;
  caches.lists.write('one', { ...first, savedAt: 2, lists: { ...first.lists, 'project-b': list('b', 'Changed') } }); caches.flush();
  expect(encodes).toEqual(['b']);
  const reopened = createDiskCaches({ appState: appState().value, draftEnvironment }).lists.read('one');
  expect(reopened).toEqual({ savedAt: 2, projects, lists: { [project.id]: { summaries: [summary('a', 'A')], pinned: [] }, 'project-b': { summaries: [summary('b', 'Changed')], pinned: [] } } });
  caches.dispose();
});

test('two machines with the same session ids never read each other\'s lists', () => {
  const caches = onDisk(disk => { disk.lists.write('one', lists('On one')); disk.lists.write('two', lists('On two')); });
  expect(caches.lists.read('one')!.lists[project.id]!.summaries[0]!.title).toBe('On one');
  expect(caches.lists.read('two')!.lists[project.id]!.summaries[0]!.title).toBe('On two');
  expect(caches.lists.read('three')).toBeUndefined();
});

test.each([
  ['torn JSON', () => '{"v":2,"savedAt":5,"environmentId":"one","pro'],
  ['the version that kept one build for the whole file', (text: string) => JSON.stringify({ ...JSON.parse(text), v: 1, build: 'build-1', lists: { [project.id]: { summaries: [summary('same', 'Saved')], pinned: [] } } })],
  ['a list whose build is not a string', (text: string) => JSON.stringify({ ...JSON.parse(text), build: 'build-1', lists: { [project.id]: { summaries: [summary('same', 'Saved')], pinned: [], build: 1 } } })],
  ['another machine', (text: string) => text.replace('"environmentId":"one"', '"environmentId":"other"')],
  ['a project without a folder', (text: string) => text.replace('"cwd":"/synthetic/alpha"', '"cwd":42')],
  ['a summary with a numeric title', (text: string) => text.replace('"title":"Saved"', '"title":42')],
  ['a summary whose turn has no state', (text: string) => text.replace('"state":"settled"', '"state":{}')],
  ['pins that are not ids', (text: string) => text.replace('"pinned":["same"]', '"pinned":[1]')],
])('a list file with %s is deleted and reads as no cache', (_case, damage) => {
  onDisk(disk => disk.lists.write('one', lists('Saved')));
  const [file] = listFiles();
  fakeFileSystem.writeText(file!, damage(fakeFileSystem.readText(file!)!));
  expect(createDiskCaches({ appState: appState().value, draftEnvironment }).lists.read('one')).toBeUndefined();
  expect(listFiles()).toEqual([]);
});

test('a write torn on disk leaves the previous file whole', () => {
  const caches = onDisk(disk => disk.lists.write('one', lists('Before')));
  caches.lists.write('one', lists('After'));
  fakeFileSystem.fail('write', { uri: /\.tmp$/, torn: true });
  caches.flush();
  expect(createDiskCaches({ appState: appState().value, draftEnvironment }).lists.read('one')!.lists[project.id]!.summaries[0]!.title).toBe('Before');
  expect(listFiles()).toHaveLength(1);
});

test('list files of all machines share 64 MiB and the one saved longest ago goes first, never the one just written', () => {
  const half = Math.ceil(LIST_CACHE_BYTES / 2);
  fakeFileSystem.writeText(`${CACHE}lists/0000000a.json`, `{"v":1,"savedAt":100,"pad":"${'x'.repeat(half)}"}`);
  fakeFileSystem.writeText(`${CACHE}lists/0000000b.json`, `{"v":1,"savedAt":200,"pad":"${'x'.repeat(half)}"}`);
  onDisk(disk => disk.lists.write('now', lists('Now', 300)));
  expect(fakeFileSystem.readText(`${CACHE}lists/0000000a.json`)).toBeUndefined();
  expect(fakeFileSystem.readText(`${CACHE}lists/0000000b.json`)).toBeDefined();
  expect(listFiles()).toHaveLength(2);
});

test('forgetting a machine deletes its file and its unsaved lists, and nothing of another machine', () => {
  const caches = onDisk(disk => { disk.lists.write('one', lists('One')); disk.lists.write('two', lists('Two')); });
  caches.lists.write('one', lists('Unsaved'));
  caches.forget('one');
  caches.flush();
  expect(caches.lists.read('one')).toBeUndefined();
  expect(listFiles()).toHaveLength(1);
  expect(createDiskCaches({ appState: appState().value, draftEnvironment }).lists.read('two')).toBeDefined();
});

test('the launch sweep deletes every list file of a machine that is not paired, leftovers of an interrupted write included', () => {
  onDisk(disk => { disk.lists.write('kept', lists('Kept')); disk.lists.write('gone', lists('Gone')); });
  fakeFileSystem.writeText(`${CACHE}lists/0000000c.json.tmp`, '{');
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  caches.sweepMachineData(['kept']);
  expect(listFiles()).toHaveLength(1);
  expect(caches.lists.read('gone')).toBeUndefined();
  expect(caches.lists.read('kept')!.lists[project.id]!.summaries[0]!.title).toBe('Kept');
});

const catalogKey = (projectId: string) => `models.list:{"harnesses":["claude"],"projectId":"${projectId}"}`;

test("one machine's values are never read for another, and a value file of another version reads as none", () => {
  onDisk(disk => { disk.values.write('one', 'settings:{}', { value: 'on one', savedAt: 1 }); disk.values.write('two', 'settings:{}', { value: 'on two', savedAt: 2 }); });
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  expect(caches.values.read('one', 'settings:{}')?.value).toBe('on one');
  expect(caches.values.read('two', 'settings:{}')?.value).toBe('on two');
  expect(caches.values.read('three', 'settings:{}')).toBeUndefined();
  const file = fakeFileSystem.files().find(uri => uri.startsWith(`${CACHE}values/`) && fakeFileSystem.readText(uri)!.includes('"one"'))!;
  fakeFileSystem.writeText(file, fakeFileSystem.readText(file)!.replace('"v":1', '"v":2'));
  expect(createDiskCaches({ appState: appState().value, draftEnvironment }).values.read('one', 'settings:{}')).toBeUndefined();
  expect(fakeFileSystem.files()).not.toContain(file);
});

test('values of a project the machine no longer lists are dropped, machine-wide values and listed projects kept', () => {
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  caches.values.write('one', catalogKey('kept'), { value: 'kept', savedAt: 1 });
  caches.values.write('one', catalogKey('gone'), { value: 'gone', savedAt: 1 });
  caches.values.write('one', 'settings:{}', { value: 'machine', savedAt: 1 });
  caches.values.retainProjects('one', new Set(['kept']));
  caches.flush();
  const reopened = createDiskCaches({ appState: appState().value, draftEnvironment });
  expect(reopened.values.read('one', catalogKey('gone'))).toBeUndefined();
  expect(reopened.values.read('one', catalogKey('kept'))?.value).toBe('kept');
  expect(reopened.values.read('one', 'settings:{}')?.value).toBe('machine');
});

test('forgetting a machine and the launch sweep delete its values with its lists', () => {
  onDisk(disk => {
    for (const id of ['kept', 'forgotten', 'unpaired']) { disk.values.write(id, 'settings:{}', { value: id, savedAt: 1 }); disk.lists.write(id, lists(id)); }
  });
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  caches.forget('forgotten');
  caches.sweepMachineData(['kept', 'forgotten']);
  expect(fakeFileSystem.files().filter(uri => uri.startsWith(`${CACHE}values/`))).toHaveLength(1);
  expect(listFiles()).toHaveLength(1);
  expect(caches.values.read('kept', 'settings:{}')?.value).toBe('kept');
  expect(caches.values.read('unpaired', 'settings:{}')).toBeUndefined();
});

const DOCUMENTS = fakeFileSystem.roots.document;

test('drafts live in the documents directory, outlast a relaunch, and an emptied draft is gone', () => {
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  caches.drafts.write('one:session', { text: 'Unsent', mcpTags: [{ token: '@github' }], automations: [{ id: 'a', name: 'Nightly' }] });
  caches.drafts.write('one:new:project', { text: 'New session words' });
  caches.flush();
  expect(fakeFileSystem.files()).toEqual([`${DOCUMENTS}drafts.json`]);
  const reopened = createDiskCaches({ appState: appState().value, draftEnvironment });
  expect(reopened.drafts.read()).toEqual({ 'one:session': { text: 'Unsent', mcpTags: [{ token: '@github' }], automations: [{ id: 'a', name: 'Nightly' }] }, 'one:new:project': { text: 'New session words' } });
  reopened.drafts.write('one:session', undefined);
  reopened.flush();
  expect(Object.keys(createDiskCaches({ appState: appState().value, draftEnvironment }).drafts.read())).toEqual(['one:new:project']);
});

test("forgetting a machine deletes its drafts from disk at once, and the launch sweep deletes those of machines not paired", () => {
  onDisk(disk => { for (const key of ['kept:a', 'forgotten:a', 'unpaired:a', 'no-machine']) disk.drafts.write(key, { text: key }); });
  const caches = createDiskCaches({ appState: appState().value, draftEnvironment });
  caches.forget('forgotten');
  expect(Object.keys(JSON.parse(fakeFileSystem.readText(`${DOCUMENTS}drafts.json`)!).drafts)).toEqual(['kept:a', 'unpaired:a', 'no-machine']);
  caches.sweepMachineData(['kept']);
  expect(Object.keys(JSON.parse(fakeFileSystem.readText(`${DOCUMENTS}drafts.json`)!).drafts)).toEqual(['kept:a']);
});

test('a torn drafts file is deleted and reads as no drafts', () => {
  fakeFileSystem.writeText(`${DOCUMENTS}drafts.json`, '{"v":1,"drafts":{"one:a":{"te');
  expect(createDiskCaches({ appState: appState().value, draftEnvironment }).drafts.read()).toEqual({});
  expect(fakeFileSystem.files()).toEqual([]);
});
