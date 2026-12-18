import { Text } from 'react-native';
import { act, render, screen } from '@testing-library/react-native';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { applyPrefsCheckpoint, checkpointPrefs, DEFAULT_PREFS, loadPrefsSync, prefsSnapshot, subscribePrefs, updatePrefs, usePrefs, type Prefs } from './prefs';

const slot = (name: 'a' | 'b') => `${fakeFileSystem.roots.document}prefs-${name}.json`;
const record = (seq: number, prefs: Partial<Prefs>) => JSON.stringify({ v: 1, seq, ...DEFAULT_PREFS, ...prefs });

// Defect: checkpointing notifies subscribers, or a normal save reveals/discards the checkpoint.
test('silent checkpoints survive unrelated saves and apply once without another write', () => {
  loadPrefsSync();
  const notify = jest.fn();
  const stop = subscribePrefs(notify);
  const appearance = { ...DEFAULT_PREFS.appearance, hue: 125 };
  expect(checkpointPrefs({ appearance })).toBe(true);
  expect(notify).not.toHaveBeenCalled();
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_PREFS.appearance);
  updatePrefs(prefs => ({ undoSend: !prefs.undoSend }));
  expect(notify).toHaveBeenCalledTimes(1);
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_PREFS.appearance);
  const writes = fakeFileSystem.operations().filter(op => op.op === 'write').length;
  applyPrefsCheckpoint(['appearance']);
  applyPrefsCheckpoint(['appearance']);
  expect(notify).toHaveBeenCalledTimes(2);
  expect(prefsSnapshot().prefs.appearance).toEqual(appearance);
  expect(fakeFileSystem.operations().filter(op => op.op === 'write')).toHaveLength(writes);
  expect(loadPrefsSync()).toMatchObject({ appearance, undoSend: false });
  stop();
});

// Defect: a torn checkpoint destroys the last saved draft or publishes an unsaved one.
test('a failed silent checkpoint reports its error and preserves both applied and durable values', () => {
  loadPrefsSync();
  const notify = jest.fn();
  const stop = subscribePrefs(notify);
  const appearance = { ...DEFAULT_PREFS.appearance, saturation: 35 };
  checkpointPrefs({ appearance });
  fakeFileSystem.fail('write', { torn: true, error: new Error('disk full') });
  expect(checkpointPrefs({ appearance: { ...appearance, saturation: 40 } })).toBe("Couldn't save settings: disk full");
  expect(notify).not.toHaveBeenCalled();
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_PREFS.appearance);
  expect(loadPrefsSync().appearance).toEqual(appearance);
  stop();
});

test('startup adopts the valid slot with the higher seq, and defaults when neither is valid', () => {
  expect(loadPrefsSync()).toEqual(DEFAULT_PREFS);
  fakeFileSystem.writeText(slot('a'), record(4, { homeView: 'priority' }));
  fakeFileSystem.writeText(slot('b'), record(3, { undoSend: false }));
  expect(loadPrefsSync()).toMatchObject({ homeView: 'priority', undoSend: true });
  fakeFileSystem.writeText(slot('b'), record(5, { undoSend: false }));
  expect(loadPrefsSync()).toMatchObject({ homeView: 'projects', undoSend: false });
  fakeFileSystem.writeText(slot('a'), '{"v":1,"seq":9,"homeView":"prio');
  fakeFileSystem.writeText(slot('b'), JSON.stringify({ v: 2, seq: 10, homeView: 'priority' }));
  expect(loadPrefsSync()).toEqual(DEFAULT_PREFS);
});

// Defect: old or malformed preferences disable Undo, or a saved opt-out is lost at restart.
test('Undo send defaults on and persists an explicit opt-out', () => {
  expect(loadPrefsSync().undoSend).toBe(true);
  expect(updatePrefs({ undoSend: false })).toBe(true);
  expect(loadPrefsSync().undoSend).toBe(false);
  fakeFileSystem.writeText(slot('a'), record(20, { undoSend: 'off' as never }));
  expect(loadPrefsSync().undoSend).toBe(true);
});

test('writes alternate slots and never delete, move or overwrite the committed one', () => {
  loadPrefsSync();
  expect(updatePrefs({ homeView: 'priority' })).toBe(true);
  expect(updatePrefs({ undoSend: false })).toBe(true);
  expect(updatePrefs({ showHiddenFolders: true })).toBe(true);
  expect(fakeFileSystem.operations().filter(entry => entry.op !== 'read').map(entry => [entry.op, entry.uri])).toEqual([['write', slot('a')], ['write', slot('b')], ['write', slot('a')]]);
  expect(JSON.parse(fakeFileSystem.readText(slot('b'))!)).toMatchObject({ seq: 2, undoSend: false, homeView: 'priority' });
  expect(loadPrefsSync()).toMatchObject({ homeView: 'priority', undoSend: false, showHiddenFolders: true });
});

// D66. Defects: rewriting the committed file in place, or temp-then-move over one file (a move with
// overwrite deletes the destination first, FileSystemPath.swift:81-90), so an interruption restarts
// into defaults.
test('a write interrupted part way never restarts into defaults', () => {
  loadPrefsSync();
  const previous = { ...DEFAULT_PREFS, homeView: 'priority' as const, undoSend: false };
  updatePrefs({ homeView: 'priority', undoSend: false });
  const next = { homeView: 'projects' as const, chatBackground: { kind: 'mascots' as const, strength: 30 } };
  fakeFileSystem.fail('write', { torn: true });
  expect(updatePrefs(next)).toBe(false);
  expect(loadPrefsSync()).toEqual(previous);
  fakeFileSystem.fail('move');
  updatePrefs(next);
  expect([previous, { ...previous, ...next }]).toContainEqual(loadPrefsSync());
});

// D08. Defect: publishing before the write lands, or dropping the old value on failure.
test('a failed write keeps the old value visible with an error and never publishes the unsaved value', async () => {
  loadPrefsSync();
  updatePrefs({ homeView: 'priority' });
  const published: string[] = [];
  const stop = subscribePrefs(() => published.push(prefsSnapshot().prefs.homeView));
  function Probe() {
    const { prefs, error } = usePrefs();
    return <Text>{prefs.homeView}{error ? ` · ${error}` : ''}</Text>;
  }
  await render(<Probe />);
  fakeFileSystem.fail('write', { error: new Error('disk full') });
  await act(() => { updatePrefs({ homeView: 'projects' }); });
  expect(screen.getByText("priority · Couldn't save settings: disk full")).toBeOnTheScreen();
  expect(published).toEqual(['priority']);
  await act(() => { updatePrefs({ homeView: 'projects' }); });
  expect(screen.getByText('projects')).toBeOnTheScreen();
  expect(published).toEqual(['priority', 'projects']);
  stop();
});

// Root D21. Defect: the machine list loses a field on reload, or one malformed entry (or a second
// entry for the same machine) poisons the whole list.
test('the machine list survives a reload, keeping well-formed entries once per machine', () => {
  loadPrefsSync();
  const atlas = { environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'Atlas', icon: 'cloud', state: 'disconnected' as const, history: [{ event: 'disconnected' as const, actor: 'machine' as const, at: 2 }, { event: 'paired' as const, at: 1 }], lastAddFolder: '/srv' };
  expect(updatePrefs({ machines: [atlas] })).toBe(true);
  expect(loadPrefsSync().machines).toEqual([atlas]);
  fakeFileSystem.writeText(slot('a'), record(9, { machines: [atlas, { ...atlas, name: 'Again' }, { environmentId: 'broken' }, { ...atlas, environmentId: 'odd', state: 'lost', history: [] }] as never }));
  expect(loadPrefsSync().machines).toEqual([atlas]);
});

// Defect: a stored device name the backend would refuse, or an icon outside the shared list, reaches a pairing.
test("this iPhone's name and icon load only when the backend would take them", () => {
  fakeFileSystem.writeText(slot('a'), record(1, { device: { name: '  Desk phone ', icon: 'coffee', updatedAt: 7 } }));
  expect(loadPrefsSync().device).toEqual({ name: 'Desk phone', icon: 'coffee', updatedAt: 7 });
  fakeFileSystem.writeText(slot('a'), record(2, { device: { name: 'Desk phone', icon: 'tablet' as never, updatedAt: 7 } }));
  expect(loadPrefsSync().device).toEqual({ name: 'Desk phone', updatedAt: 7 });
  fakeFileSystem.writeText(slot('a'), record(3, { device: { name: 'x'.repeat(65), icon: 'coffee', updatedAt: 7 } }));
  expect(loadPrefsSync().device).toEqual(DEFAULT_PREFS.device);
  fakeFileSystem.writeText(slot('a'), record(4, { device: { name: 'a\nb', updatedAt: 7 } }));
  expect(loadPrefsSync().device).toEqual({ name: 'Minicode iPhone', updatedAt: 0 });
});

test('the orb style defaults to Rings, persists across a restart, and an unknown family falls back to Rings', () => {
  expect(loadPrefsSync().orbStyle).toBe('rings');
  expect(updatePrefs({ orbStyle: 'lattice' })).toBe(true);
  expect(loadPrefsSync().orbStyle).toBe('lattice');
  fakeFileSystem.writeText(slot('a'), record(30, { orbStyle: 'sparkles' as never }));
  expect(loadPrefsSync().orbStyle).toBe('rings');
});
