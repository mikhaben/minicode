import type { HostSession } from '@minicode/protocol';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { clearMachineTranscripts, dropTranscriptState, forgetTranscript, hasTranscript, MAX_TRANSCRIPT_BYTES, noteLiveSessions, OFFLINE_TRANSCRIPTS, pruneTranscripts, queueTranscript, readTranscript, retainTranscriptsWhile, saveTranscript } from './transcriptCache';

const a = 'machine-a', b = 'machine-b';
const transcript = (id: string, revision = 1, extra: Partial<HostSession> = {}): HostSession => ({
  projectId: 'project-a', revision, status: 'idle', createdAt: 1, updatedAt: 2,
  session: { id, title: `Title ${id}`, cwd: '/work', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', blocks: [{ id: `${id}-1`, role: 'user', text: `Hello from ${id}` }] },
  ...extra,
} as HostSession);
/** Saves or queues Chat's copy in the chat view, as the session store does. */
const save = (machine: string, session: HostSession, cursor: string | undefined, now: number) => saveTranscript(machine, { session, ...(cursor === undefined ? {} : { cursor }) }, now);
const queue = (machine: string, session: HostSession, cursor: string) => queueTranscript(machine, { session, cursor });
const files = () => fakeFileSystem.files().filter(uri => uri.includes('/transcripts/') && !uri.endsWith('/index.json'));
const writesOf = (uri: string) => fakeFileSystem.operations().filter(entry => entry.op === 'move' && entry.to === uri).length;

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { dropTranscriptState(); retainTranscriptsWhile(() => false); jest.restoreAllMocks(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// Owner policy OFFLINE_TRANSCRIPTS. Defects: the cache grows without bound, evicts by first save
// instead of by when a copy was last held live, or leaves an evicted file on disk.
test('the seven copies held live most recently stay; the oldest goes with its file', () => {
  for (let index = 1; index <= 8; index++) save(a, transcript(`s${index}`), `c${index}`, index);
  expect(readTranscript(a, 's1')).toBeUndefined();
  expect(files()).toHaveLength(OFFLINE_TRANSCRIPTS.count);
  // Held live again, s2 moves to the front, so the next save evicts s3.
  save(a, transcript('s2'), 'c2', 9);
  save(a, transcript('s9'), 'c9', 10);
  expect(readTranscript(a, 's2')).toMatchObject({ savedAt: 9, cursor: 'c2' });
  expect(readTranscript(a, 's3')).toBeUndefined();
  expect(files()).toHaveLength(OFFLINE_TRANSCRIPTS.count);
});

test('a copy whose conversation has an unanswered queued message outlives seven newer copies and the byte cap, and goes normally once it is answered', () => {
  let waiting = true;
  retainTranscriptsWhile((machine, sessionId) => waiting && machine === a && sessionId === 'queued');
  save(a, transcript('queued'), 'cq', 1);
  for (let index = 1; index <= 7; index++) save(a, transcript(`s${index}`), `c${index}`, index + 1);
  expect(readTranscript(a, 'queued')).toMatchObject({ cursor: 'cq' });
  expect(files()).toHaveLength(OFFLINE_TRANSCRIPTS.count + 1);
  const one = fakeFileSystem.readText(files()[0]!)!.length;
  jest.replaceProperty(OFFLINE_TRANSCRIPTS, 'bytes', one * 2 + 10);
  save(a, transcript('s8'), 'c8', 20);
  expect(readTranscript(a, 'queued')).toMatchObject({ cursor: 'cq' });
  waiting = false;
  save(a, transcript('s9'), 'c9', 21);
  expect(readTranscript(a, 'queued')).toBeUndefined();
});

// Defects: a few long transcripts fill the phone, or one over the whole cap pushes every other copy out.
test('copies stay within the byte cap, oldest first, and one over the cap is not kept', () => {
  save(a, transcript('s1'), undefined, 1);
  const one = fakeFileSystem.readText(files()[0]!)!.length;
  jest.replaceProperty(OFFLINE_TRANSCRIPTS, 'bytes', one * 2 + 10);
  save(a, transcript('s2'), undefined, 2);
  save(a, transcript('s3'), undefined, 3);
  expect([readTranscript(a, 's1'), !!readTranscript(a, 's2'), !!readTranscript(a, 's3')]).toEqual([undefined, true, true]);
  const long = transcript('s4');
  long.session.blocks = Array.from({ length: 40 }, (_, index) => ({ id: `long-${index}`, role: 'user', text: 'x'.repeat(100) })) as HostSession['session']['blocks'];
  save(a, long, undefined, 4);
  expect(readTranscript(a, 's4')).toBeUndefined();
  expect([!!readTranscript(a, 's2'), !!readTranscript(a, 's3')]).toEqual([true, true]);
  expect(files()).toHaveLength(2);
});

// Defect: every chat close rewrites a long transcript that did not change.
test('a copy at the same revision is not written again; only its time moves', () => {
  save(a, transcript('s1', 4), 'c1', 1);
  const uri = files()[0]!;
  save(a, transcript('s1', 4), 'c1', 50);
  expect(writesOf(uri)).toBe(1);
  expect(readTranscript(a, 's1')?.savedAt).toBe(50);
  save(a, transcript('s1', 5), 'c2', 60);
  expect(writesOf(uri)).toBe(2);
  expect(readTranscript(a, 's1')).toMatchObject({ cursor: 'c2', session: { revision: 5 } });
});

// Defects: one machine's conversation shows under another machine with the same session id, or
// clearing one machine deletes another's copies.
test("each machine reads only its own copies, and clearing one machine leaves the other's", () => {
  save(a, transcript('same', 1, { projectId: 'project-a' }), 'ca', 1);
  save(b, transcript('same', 1, { projectId: 'project-b' }), 'cb', 2);
  expect([readTranscript(a, 'same')?.cursor, readTranscript(b, 'same')?.cursor]).toEqual(['ca', 'cb']);
  // A file at b's path that names machine a is refused and forgotten.
  const [first, second] = files();
  fakeFileSystem.writeText(second!, fakeFileSystem.readText(first!)!);
  const forged = readTranscript(b, 'same');
  expect(forged).toBeUndefined();
  expect(readTranscript(a, 'same')?.cursor).toBe('ca');
  clearMachineTranscripts(a);
  expect(readTranscript(a, 'same')).toBeUndefined();
  expect(files()).toEqual([]);
  save(b, transcript('same'), 'cb2', 3);
  clearMachineTranscripts(a);
  expect(readTranscript(b, 'same')?.cursor).toBe('cb2');
});

// Defects: a torn write crashes the chat or renders garbage, or a stale file the index no longer
// names (an interrupted eviction) paints as the conversation.
test('a torn or unlisted copy is never shown, and the next save sweeps leftovers', () => {
  save(a, transcript('s1'), undefined, 1);
  fakeFileSystem.writeText(files()[0]!, '{"v":1,"machineKey":"machine-a","sess');
  expect(readTranscript(a, 's1')).toBeUndefined();
  expect(files()).toEqual([]);
  save(a, transcript('s2'), undefined, 2);
  const stray = files()[0]!.replace(/[^/]+\.json$/, 'stray.json');
  fakeFileSystem.writeText(stray, '{}');
  save(a, transcript('s3'), undefined, 3);
  expect(fakeFileSystem.files()).not.toContain(stray);
});

// Defect: an archived session's old copy stays and opens offline as if it were active.
test('an archived session is never saved and loses its earlier copy', () => {
  save(a, transcript('s1'), undefined, 1);
  save(a, transcript('s1', 2, { archived: true }), undefined, 2);
  expect(readTranscript(a, 's1')).toBeUndefined();
  expect(files()).toEqual([]);
});

// Defect: a session deleted while its save waits for an idle moment comes back when the save runs.
test('forgetting or pruning a session drops its queued save', () => {
  queue(a, transcript('gone'), 'c1');
  queue(a, transcript('pruned', 1, { projectId: 'project-b' }), 'c1');
  queue(a, transcript('kept', 1, { projectId: 'project-b' }), 'c1');
  forgetTranscript(a, 'gone');
  pruneTranscripts(a, 'project-b', sessionId => sessionId === 'kept');
  jest.runOnlyPendingTimers();
  expect([readTranscript(a, 'gone'), readTranscript(a, 'pruned'), !!readTranscript(a, 'kept')]).toEqual([undefined, undefined, true]);
});

// Review H1. Defects: a copy of a removed or archived session queued or saved after it was forgotten
// (a chat closing on it) comes back; or an archive lasts the whole run even after the session was
// unarchived; or a removed session is let back by any later sync.
test('a removed session is never saved again this run; an archived one only once a newer sync shows it unarchived', () => {
  forgetTranscript(a, 'removed');
  queue(a, transcript('removed', 3), 'c');
  save(a, transcript('removed', 3), 'c', 1);
  noteLiveSessions(a, [{ id: 'removed', revision: 99, archived: false }]);
  save(a, transcript('removed', 99), 'c', 2);
  jest.runOnlyPendingTimers();
  expect(readTranscript(a, 'removed')).toBeUndefined();

  save(a, transcript('shelved', 4), 'c', 3);
  noteLiveSessions(a, [{ id: 'shelved', revision: 5, archived: true }]);
  expect(readTranscript(a, 'shelved')).toBeUndefined();
  // A late sync from before the archive does not bring it back.
  noteLiveSessions(a, [{ id: 'shelved', revision: 4, archived: false }]);
  save(a, transcript('shelved', 4), 'c', 4);
  expect(readTranscript(a, 'shelved')).toBeUndefined();
  noteLiveSessions(a, [{ id: 'shelved', revision: 6, archived: false }]);
  save(a, transcript('shelved', 6), 'c', 5);
  expect(readTranscript(a, 'shelved')?.session.revision).toBe(6);
  // Burials are per machine.
  save(b, transcript('removed', 3), 'c', 6);
  expect(readTranscript(b, 'removed')).toBeDefined();
});

// Defect: a copy of another version, whose form this app may not read, is read and Chat resumes
// from its cursor; such copies are dropped once, files included.
test('a copy of another version is never read, and the next save deletes it', () => {
  save(a, transcript('s1'), 'c1', 1);
  const [file] = files();
  const index = fakeFileSystem.files().find(uri => uri.endsWith('/transcripts/index.json'))!;
  const record = JSON.parse(fakeFileSystem.readText(file!)!) as object;
  const { entries } = JSON.parse(fakeFileSystem.readText(index)!) as { entries: object[] };
  fakeFileSystem.writeText(file!, JSON.stringify({ ...record, v: 1 }));
  fakeFileSystem.writeText(index, JSON.stringify({ v: 1, entries }));
  expect(readTranscript(a, 's1')).toBeUndefined();
  save(a, transcript('s2'), 'c2', 2);
  expect(files()).toHaveLength(1);
  expect(readTranscript(a, 's2')).toMatchObject({ cursor: 'c2' });
});

test('the transcript index stays cached in memory across repeated reads and prunes', () => {
  save(a, transcript('s1', 2), 'c1', 1);
  dropTranscriptState();
  const indexReads = () => fakeFileSystem.operations().filter(entry => entry.op === 'read' && entry.uri.endsWith('/transcripts/index.json')).length;
  const before = indexReads();
  expect(hasTranscript(a, 's1', 2)).toBe(true);
  expect(hasTranscript(a, 's1', 2)).toBe(true);
  pruneTranscripts(a, 'project-a', id => id === 's1');
  expect(readTranscript(a, 's1')?.cursor).toBe('c1');
  expect(indexReads()).toBe(before + 1);
});

test('an oversized transcript is rejected before writing any file to disk', () => {
  save(a, transcript('small'), 'c1', 1);
  const one = fakeFileSystem.readText(files()[0]!)!.length;
  jest.replaceProperty(OFFLINE_TRANSCRIPTS, 'bytes', one * 2 + 10);
  const beforeWrites = fakeFileSystem.operations().filter(entry => entry.op === 'write' && !entry.uri.endsWith('/index.json.tmp')).length;
  const huge = transcript('huge');
  huge.session.blocks = Array.from({ length: 40 }, (_, index) => ({ id: `huge-${index}`, role: 'user', text: 'x'.repeat(100) })) as HostSession['session']['blocks'];
  save(a, huge, 'c2', 2);
  const afterWrites = fakeFileSystem.operations().filter(entry => entry.op === 'write' && !entry.uri.endsWith('/index.json.tmp')).length;
  expect(afterWrites).toBe(beforeWrites);
  expect(readTranscript(a, 'huge')).toBeUndefined();
  expect(MAX_TRANSCRIPT_BYTES).toBe(4 * 1024 * 1024);
});

test('optional window metadata persists and restores alongside the transcript', () => {
  saveTranscript(a, { session: transcript('win', 3), cursor: 'cw', window: { hasOlder: true, firstBlockId: 'win-1' } }, 10);
  dropTranscriptState();
  expect(readTranscript(a, 'win')).toMatchObject({ cursor: 'cw', savedAt: 10, window: { hasOlder: true, firstBlockId: 'win-1' } });
});
