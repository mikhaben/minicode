import { Directory, File, Paths } from 'expo-file-system';
import type { HostSession } from '@minicode/protocol';
import type { MachineKey } from './machines';
import { hashString, whenIdle } from './storeKit';

/**
 * Offline transcripts, one policy (owner, 2026-10-12: "the last 7 transcripts"): the seven sessions
 * this iPhone most recently held live, across machines, keep that copy on disk, within 64 MiB in
 * all; the oldest go first. The bytes cap bounds a few unusually long sessions: the mock stress
 * session (400 turns of text) is 351 KB of JSON, and the same blocks repeated to 10.2 MB parse in
 * 4.7 ms on an M1 (Node, a proxy for Hermes), so seven long transcripts still fit. A cache, so
 * eviction is silent (perf.md PC-18).
 */
export const OFFLINE_TRANSCRIPTS = { count: 7, bytes: 64 * 1024 * 1024 };
export const MAX_TRANSCRIPT_BYTES = 4 * 1024 * 1024;
/** Copies of another version are dropped once, like unreadable ones. */
const VERSION = 2;

export type TranscriptWindow = { hasOlder: boolean; firstBlockId?: string };
/** What Chat held of a session, in the daemon's chat view: its blocks and the cursor it resumes from. */
export type TranscriptCopy = { session: HostSession; cursor?: string; window?: TranscriptWindow };
/** A session's last live copy: what Chat paints before, or without, a connection. */
export type SavedTranscript = TranscriptCopy & { savedAt: number };
/** The index, newest first: what each file holds and when this iPhone last held it live. */
type Entry = { machineKey: MachineKey; sessionId: string; projectId: string; revision: number; bytes: number; savedAt: number };
type Record = { v: typeof VERSION; machineKey: MachineKey; sessionId: string; cursor?: string; window?: TranscriptWindow; session: HostSession };

const root = () => new Directory(Paths.cache, 'transcripts');
const indexFile = () => new File(root(), 'index.json');
const machineDirectory = (machineKey: MachineKey) => new Directory(root(), hashString(machineKey));
const transcriptFile = (machineKey: MachineKey, sessionId: string) => new File(machineDirectory(machineKey), `${hashString(sessionId)}.json`);
const same = (entry: Pick<Entry, 'machineKey' | 'sessionId'>, machineKey: MachineKey, sessionId: string) => entry.machineKey === machineKey && entry.sessionId === sessionId;

/**
 * Sessions this run learned were removed or archived, with the revision a live sync must pass to
 * show the session again (none passes for a removed one). Their copies are never queued or saved,
 * so a chat that closes after its session was deleted or archived cannot bring it back.
 */
const buried = new Map<string, number>();
let retained: (machineKey: MachineKey, sessionId: string) => boolean = () => false;
export function retainTranscriptsWhile(predicate: (machineKey: MachineKey, sessionId: string) => boolean): void {
  retained = predicate;
}
export function hasTranscript(machineKey: MachineKey, sessionId: string, revision: number): boolean {
  return readIndex().some(item => same(item, machineKey, sessionId) && item.revision === revision);
}
const keyOf = (machineKey: MachineKey, sessionId: string) => `${machineKey}\n${sessionId}`;
function bury(machineKey: MachineKey, sessionId: string, revision: number) {
  const key = keyOf(machineKey, sessionId);
  buried.set(key, Math.max(buried.get(key) ?? -Infinity, revision));
}

function isObject(value: unknown): value is { [key: string]: unknown } {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}
const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);
function entry(value: unknown): value is Entry {
  return isObject(value) && typeof value.machineKey === 'string' && typeof value.sessionId === 'string' && typeof value.projectId === 'string'
    && finite(value.revision) && finite(value.bytes) && finite(value.savedAt);
}
function remove(target: File | Directory) {
  try { if (target.exists) target.delete(); } catch { /* the next save's sweep deletes what is left */ }
}
/** Replaces `target` through a temporary file; a failed write leaves at worst no file. */
function replace(target: File, text: string) {
  const temp = new File(target.parentDirectory, `${target.name}.tmp`);
  try {
    target.parentDirectory.create({ intermediates: true, idempotent: true });
    temp.write(text);
    temp.moveSync(target, { overwrite: true });
  } catch (error) {
    remove(temp);
    throw error;
  }
}

function validWindow(value: unknown): value is TranscriptWindow {
  return isObject(value) && typeof value.hasOlder === 'boolean' && (value.firstBlockId === undefined || typeof value.firstBlockId === 'string');
}
function utf8ByteLength(text: string): number {
  let bytes = 0;
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff) { bytes += 4; index++; }
    else bytes += 3;
  }
  return bytes;
}
let cachedIndex: Entry[] | undefined;

/** The index; a missing, corrupt or other-version one reads as empty, and the next save sweeps its files. */
function readIndex(): Entry[] {
  if (cachedIndex !== undefined) return cachedIndex;
  try {
    const file = indexFile();
    if (!file.exists) { cachedIndex = []; return cachedIndex; }
    const value: unknown = JSON.parse(file.textSync());
    if (isObject(value) && value.v === VERSION && Array.isArray(value.entries) && value.entries.every(entry)) {
      cachedIndex = value.entries;
      return cachedIndex;
    }
  } catch { /* unreadable: empty */ }
  cachedIndex = [];
  return cachedIndex;
}
function writeIndex(entries: readonly Entry[]) {
  replace(indexFile(), JSON.stringify({ v: VERSION, entries }));
  cachedIndex = [...entries];
}
/** Deletes every transcript file the index does not name, including the leftovers of an interrupted write. */
function sweep(entries: readonly Entry[]) {
  const kept = new Set(entries.map(item => transcriptFile(item.machineKey, item.sessionId).uri));
  const directory = root();
  if (!directory.exists) return;
  for (const child of directory.list()) {
    if (!(child instanceof Directory)) continue;
    for (const file of child.list()) if (file instanceof File && !kept.has(file.uri)) remove(file);
  }
}

/**
 * The session's saved copy, or undefined. A copy the index does not list at its revision, or whose
 * file names another machine or session, is never shown; a corrupt one is forgotten.
 */
export function readTranscript(machineKey: MachineKey, sessionId: string): SavedTranscript | undefined {
  const known = readIndex().find(item => same(item, machineKey, sessionId));
  if (!known) return undefined;
  try {
    const file = transcriptFile(machineKey, sessionId);
    if (file.exists) {
      const value = JSON.parse(file.textSync()) as Partial<Record> | null;
      const session = value?.session;
      if (value && value.v === VERSION && value.machineKey === machineKey && value.sessionId === sessionId && isObject(session)
        && session.revision === known.revision && isObject(session.session) && session.session.id === sessionId
        && Array.isArray(session.session.blocks) && (value.cursor === undefined || typeof value.cursor === 'string')
        && (value.window === undefined || validWindow(value.window)))
        return {
          session, savedAt: known.savedAt,
          ...(value.cursor === undefined ? {} : { cursor: value.cursor }),
          ...(value.window === undefined ? {} : { window: value.window }),
        };
    }
  } catch { /* corrupt: dropped below */ }
  forgetWhere(item => same(item, machineKey, sessionId));
  return undefined;
}

/**
 * Keeps the copy as the machine's live one: the file is rewritten only when the revision moved,
 * else the copy just counts as held now. Then the oldest copies past `OFFLINE_TRANSCRIPTS` go. An
 * archived session is forgotten instead. A failed write keeps the previous index, so at worst the
 * copy is missing.
 */
export function saveTranscript(machineKey: MachineKey, { session, cursor, window }: TranscriptCopy, now = Date.now()): void {
  const sessionId = session.session.id;
  if (session.archived) { noteLiveSessions(machineKey, [{ id: sessionId, revision: session.revision, archived: true }]); return; }
  if (buried.has(keyOf(machineKey, sessionId))) return;
  const entries = readIndex();
  const known = entries.find(item => same(item, machineKey, sessionId));
  const singleCap = Math.min(MAX_TRANSCRIPT_BYTES, OFFLINE_TRANSCRIPTS.bytes);
  let bytes = known?.bytes ?? 0;
  try {
    if (known?.revision !== session.revision || !transcriptFile(machineKey, sessionId).exists) {
      const record: Record = {
        v: VERSION, machineKey, sessionId,
        ...(cursor === undefined ? {} : { cursor }),
        ...(window === undefined ? {} : { window }),
        session,
      };
      const text = JSON.stringify(record);
      bytes = text.length * 3 <= singleCap ? text.length : utf8ByteLength(text);
      if (bytes <= singleCap) {
        const file = transcriptFile(machineKey, sessionId);
        replace(file, text);
        bytes = file.size;
      }
    }
    // A single copy over the cap is not kept at all; the sweep deletes its file.
    const fits = bytes <= singleCap;
    const next: Entry[] = fits ? [{ machineKey, sessionId, projectId: session.projectId, revision: session.revision, bytes, savedAt: now }] : [];
    const counts = fits && !retained(machineKey, sessionId);
    let total = counts ? bytes : 0, counted = counts ? 1 : 0;
    for (const item of entries) {
      if (same(item, machineKey, sessionId)) continue;
      if (retained(item.machineKey, item.sessionId)) { next.push(item); continue; }
      if (counted >= OFFLINE_TRANSCRIPTS.count || total + item.bytes > OFFLINE_TRANSCRIPTS.bytes) continue;
      next.push(item);
      counted++;
      total += item.bytes;
    }
    writeIndex(next);
    sweep(next);
  } catch { /* the index still names only copies whose files were written */ }
}

type Queued = { machineKey: MachineKey; copy: TranscriptCopy };
const queued = new Map<string, Queued>();
let flushing = false;
/**
 * Saves the copy when the app is next idle, so a chat closing never writes a long transcript inside
 * its pop; a later queue of the same session replaces this one, and forgetting it drops it.
 */
export function queueTranscript(machineKey: MachineKey, copy: TranscriptCopy): void {
  const key = keyOf(machineKey, copy.session.session.id);
  if (buried.has(key)) return;
  queued.set(key, { machineKey, copy });
  if (flushing) return;
  flushing = true;
  whenIdle(() => { flushing = false; flushTranscripts(); });
}
/** Writes every queued copy now, as the app leaves the foreground. */
export function flushTranscripts(): void {
  for (const [key, save] of queued) { queued.delete(key); saveTranscript(save.machineKey, save.copy); }
}
/** Drops what this run holds for a machine's copies, or every machine's: queued saves and burials. Nothing is written. */
export function dropTranscriptState(machineKey?: MachineKey): void {
  if (machineKey === undefined) cachedIndex = undefined;
  for (const [key, save] of queued) if (machineKey === undefined || save.machineKey === machineKey) queued.delete(key);
  for (const key of [...buried.keys()]) if (machineKey === undefined || key.startsWith(`${machineKey}\n`)) buried.delete(key);
}

/**
 * What live data says about sessions, from a `session` sync or the machine's list: an archived one
 * is buried at that revision and its copy forgotten; one that is not archived, at a newer revision
 * than its burial, may be saved again.
 */
export function noteLiveSessions(machineKey: MachineKey, sessions: readonly { id: string; revision: number; archived?: boolean | null }[]): void {
  const archived = new Set<string>();
  for (const session of sessions) {
    const at = buried.get(keyOf(machineKey, session.id));
    if (session.archived) {
      if (at !== undefined && at >= session.revision) continue;
      bury(machineKey, session.id, session.revision);
      archived.add(session.id);
    } else if (at !== undefined && session.revision > at) buried.delete(keyOf(machineKey, session.id));
  }
  if (archived.size) forgetWhere(item => item.machineKey === machineKey && archived.has(item.sessionId));
}
/** Forgets a removed session's copy for the rest of the run: out of the index first, so no read finds it, then its file. */
export function forgetTranscript(machineKey: MachineKey, sessionId: string): void {
  bury(machineKey, sessionId, Infinity);
  forgetWhere(item => same(item, machineKey, sessionId));
}
/** Forgets, for the rest of the run, the machine's copies of `projectId` whose sessions its live list no longer has. */
export function pruneTranscripts(machineKey: MachineKey, projectId: string, keep: (sessionId: string) => boolean): void {
  forgetWhere(item => {
    const drop = item.machineKey === machineKey && item.projectId === projectId && !keep(item.sessionId);
    if (drop) bury(machineKey, item.sessionId, Infinity);
    return drop;
  });
}
/** Deletes every copy of a machine this iPhone no longer pairs with. */
export function clearMachineTranscripts(machineKey: MachineKey): void {
  forgetWhere(item => item.machineKey === machineKey);
  dropTranscriptState(machineKey);
  remove(machineDirectory(machineKey));
}
export function sweepTranscripts(paired: readonly MachineKey[]): void {
  const kept = new Set(paired), names = new Set(paired.map(hashString));
  forgetWhere(item => !kept.has(item.machineKey));
  try {
    const directory = root();
    if (directory.exists) for (const child of directory.list()) if (child instanceof Directory && !names.has(child.name)) remove(child);
  } catch { return; }
}
function forgetWhere(drop: (item: Pick<Entry, 'machineKey' | 'sessionId' | 'projectId'>) => boolean) {
  for (const [key, save] of queued) {
    if (drop({ machineKey: save.machineKey, sessionId: save.copy.session.session.id, projectId: save.copy.session.projectId })) queued.delete(key);
  }
  const entries = readIndex();
  const gone = entries.filter(drop);
  if (!gone.length) return;
  try { writeIndex(entries.filter(item => !drop(item))); } catch { return; }
  for (const item of gone) remove(transcriptFile(item.machineKey, item.sessionId));
}
