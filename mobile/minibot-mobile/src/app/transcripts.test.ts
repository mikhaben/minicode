import type { HostSession } from '@minicode/protocol';
import { OFFLINE_TRANSCRIPTS, createTranscriptCache, transcriptKey } from './transcripts';
import { memoryTranscripts } from '../testing/transcripts';

function memory() {
  const disk = memoryTranscripts();
  return { ...disk, savedIds: () => [...disk.oldestFirst()].reverse() };
}
const copy = (sessionId: string, revision = 1): HostSession => ({ app: 'minicode', projectId: 'project', createdAt: 1, updatedAt: 1, revision, status: 'idle',
  session: { id: sessionId, cwd: '/synthetic', harness: 'claude', model: 'claude:sonnet-5', blocks: [{ id: 'answer', role: 'assistant', text: sessionId }] } } as HostSession);
const ref = (sessionId: string) => ({ environmentId: 'a', sessionId });

test('a copy with an unanswered send stays saved past the newest seven, and does not count against them', () => {
  const disk = memory(), queued = transcriptKey(ref('queued'));
  const cache = createTranscriptCache(disk.api, key => key === queued);
  cache.cache.keep(ref('queued'), 'chat', { value: copy('queued') }, 'opened');
  cache.flush();
  for (let index = 1; index <= OFFLINE_TRANSCRIPTS.count + 1; index++) { cache.cache.keep(ref(`s${index}`), 'chat', { value: copy(`s${index}`) }, 'opened'); cache.flush(); }
  expect(disk.savedIds()).toEqual(['s8', 's7', 's6', 's5', 's4', 's3', 's2', 'queued']);
  cache.dispose();
});

test('a launch over a saved index answers from the target file and removes files the index does not name on its first write', () => {
  const disk = memory(), first = createTranscriptCache(disk.api, () => false);
  first.cache.keep(ref('kept'), 'chat', { value: copy('kept'), cursor: 'c1' }, 'opened');
  first.dispose();
  disk.files.set('stray.json', '{}');
  const second = createTranscriptCache(disk.api, () => false);
  expect(second.cache.read(ref('kept'), 'chat')).toMatchObject({ value: { session: { id: 'kept' } }, cursor: 'c1', savedAt: expect.any(Number) });
  expect(second.cache.read(ref('kept'), 'full')).toBeUndefined();
  second.cache.keep(ref('next'), 'chat', { value: copy('next') }, 'opened');
  second.flush();
  expect(disk.files.has('stray.json')).toBe(false);
  expect(disk.savedIds()).toEqual(['next', 'kept']);
  second.dispose();
});

function failingWrites(disk: ReturnType<typeof memory>) {
  let failing: ((name: string) => boolean) | undefined;
  const api = { ...disk.api, write(name: string, text: string) { if (failing?.(name)) throw new Error('No space left on device'); disk.api.write(name, text); } };
  return { api, fail(when: ((name: string) => boolean) | undefined) { failing = when; } };
}

test('a newer copy that cannot be written keeps the saved one readable, pinned or not', () => {
  const disk = memory(), files = failingWrites(disk), pinned = transcriptKey(ref('pinned'));
  const first = createTranscriptCache(files.api, key => key === pinned);
  first.cache.keep(ref('pinned'), 'chat', { value: copy('pinned', 1) }, 'opened');
  first.cache.keep(ref('plain'), 'chat', { value: copy('plain', 1) }, 'opened');
  first.flush();
  files.fail(name => !name.startsWith('index.'));
  first.cache.keep(ref('pinned'), 'chat', { value: copy('pinned', 2) }, 'opened');
  first.cache.keep(ref('plain'), 'chat', { value: copy('plain', 2) }, 'opened');
  first.flush();
  files.fail(undefined);
  const second = createTranscriptCache(files.api, key => key === pinned);
  expect(second.cache.read(ref('pinned'), 'chat')).toMatchObject({ value: { revision: 1, session: { id: 'pinned' } } });
  expect(second.cache.read(ref('plain'), 'chat')).toMatchObject({ value: { revision: 1, session: { id: 'plain' } } });
  first.dispose(); second.dispose();
});

test('a copy written before its index fails to save keeps the indexed copy, and the unindexed file goes once an index is written', () => {
  const disk = memory(), files = failingWrites(disk);
  const first = createTranscriptCache(files.api, () => false);
  first.cache.keep(ref('s'), 'chat', { value: copy('s', 1) }, 'opened');
  first.flush();
  const saved = new Set(disk.files.keys());
  files.fail(name => name.startsWith('index.'));
  first.cache.keep(ref('s'), 'chat', { value: copy('s', 2) }, 'opened');
  first.flush();
  for (const name of saved) expect(disk.files.has(name)).toBe(true);
  const orphan = [...disk.files.keys()].find(name => !saved.has(name))!;
  expect(orphan).toBeDefined();
  files.fail(undefined);
  const second = createTranscriptCache(files.api, () => false);
  expect(second.cache.read(ref('s'), 'chat')).toMatchObject({ value: { revision: 1 } });
  second.cache.keep(ref('other'), 'chat', { value: copy('other', 1) }, 'opened');
  second.flush();
  expect(disk.files.has(orphan)).toBe(false);
  expect(second.cache.read(ref('s'), 'chat')).toMatchObject({ value: { revision: 1 } });
  first.dispose(); second.dispose();
});

function replacingFiles(disk: ReturnType<typeof memory>) {
  let crash: ((name: string, text: string) => string | undefined) | undefined;
  const api = { ...disk.api, write(name: string, text: string) {
    if (!crash) { disk.api.write(name, text); return; }
    const torn = crash(name, text);
    if (torn === undefined) { disk.api.write(name, text); return; }
    disk.files.delete(name);
    if (torn) disk.files.set(name, torn);
    throw new Error('Killed while replacing the file');
  } };
  return { api, crash(when: typeof crash) { crash = when; } };
}
function savedTwice(files: ReturnType<typeof replacingFiles>, pinned: string) {
  const first = createTranscriptCache(files.api, key => key === pinned);
  first.cache.keep(ref('pinned'), 'chat', { value: copy('pinned', 1) }, 'opened');
  first.cache.keep(ref('plain'), 'chat', { value: copy('plain', 1) }, 'opened');
  first.flush();
  return first;
}

test('an index replacement killed after the old file is deleted keeps the previous index and every copy it names, pinned or not', () => {
  const disk = memory(), files = replacingFiles(disk), pinned = transcriptKey(ref('pinned'));
  const first = savedTwice(files, pinned);
  files.crash(name => name.startsWith('index.') ? '' : undefined);
  first.cache.keep(ref('plain'), 'chat', { value: copy('plain', 2) }, 'opened');
  first.flush();
  files.crash(undefined);
  const second = createTranscriptCache(files.api, key => key === pinned);
  expect(second.cache.read(ref('pinned'), 'chat')).toMatchObject({ value: { revision: 1, session: { id: 'pinned' } } });
  expect(second.cache.read(ref('plain'), 'chat')).toMatchObject({ value: { revision: 1, session: { id: 'plain' } } });
  first.dispose(); second.dispose();
});

test('a newest index torn mid-write falls back to the previous one, keeps its copies, and goes once a new index is written', () => {
  const disk = memory(), files = replacingFiles(disk), pinned = transcriptKey(ref('pinned'));
  const first = savedTwice(files, pinned);
  files.crash(name => name.startsWith('index.') ? '{"v":1,"entries":[{"key"' : undefined);
  first.cache.keep(ref('plain'), 'chat', { value: copy('plain', 2) }, 'opened');
  first.flush();
  files.crash(undefined);
  const torn = disk.indexFile()!;
  expect(disk.files.get(torn)).toBe('{"v":1,"entries":[{"key"');
  const second = createTranscriptCache(files.api, key => key === pinned);
  expect(second.cache.read(ref('pinned'), 'chat')).toMatchObject({ value: { revision: 1 } });
  expect(second.cache.read(ref('plain'), 'chat')).toMatchObject({ value: { revision: 1 } });
  second.cache.keep(ref('other'), 'chat', { value: copy('other', 1) }, 'opened');
  second.flush();
  expect(disk.files.has(torn)).toBe(false);
  expect(disk.savedIds()).toEqual(['other', 'plain', 'pinned']);
  const third = createTranscriptCache(files.api, key => key === pinned);
  expect(third.cache.read(ref('pinned'), 'chat')).toMatchObject({ value: { revision: 1 } });
  expect(third.cache.read(ref('plain'), 'chat')).toMatchObject({ value: { revision: 1 } });
  first.dispose(); second.dispose(); third.dispose();
});
