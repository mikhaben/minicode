import { Directory, File, Paths } from 'expo-file-system';
import type { CachedSession, IndexState, SessionCache, SessionRef } from '@minicode/client';

// Native policy receipts: mobile sessionStoreState CLOSED_SESSIONS (D46), transcriptCache OFFLINE_TRANSCRIPTS.
export const OFFLINE_TRANSCRIPTS = { count: 7, bytes: 64 * 1024 * 1024 };
export const WARM_TRANSCRIPTS = 5;
const VERSION = 1;
const INDEX_NAME = /^index\.(\d+)\.json$/;
export const transcriptIndexName = (revision: number) => `index.${revision}.json`;

export type TranscriptFiles = { read(name: string): string | undefined; write(name: string, text: string): void; remove(name: string): void; names(): readonly string[] };
type Entry = { key: string; projectId: string; revision: number; bytes: number; savedAt: number };
export type OpenedCopy = { ref: SessionRef; copy: CachedSession };

export function nativeTranscriptFiles(): TranscriptFiles {
  const directory = () => new Directory(Paths.cache, 'minibot-transcripts');
  const file = (name: string) => new File(directory(), name);
  return {
    read(name) { const target = file(name); return target.exists ? target.textSync() : undefined; },
    write(name, text) {
      const target = file(name), temp = file(`${name}.tmp`);
      try {
        directory().create({ intermediates: true, idempotent: true });
        temp.write(text);
        temp.moveSync(target, { overwrite: true });
      } catch (error) {
        if (temp.exists) temp.delete();
        throw error;
      }
    },
    remove(name) { const target = file(name); if (target.exists) target.delete(); },
    names() { const folder = directory(); return folder.exists ? folder.list().flatMap(item => item instanceof File ? [item.name] : []) : []; },
  };
}

export const transcriptKey = (ref: SessionRef) => JSON.stringify([ref.environmentId, ref.sessionId]);
export const transcriptFileName = (key: string, revision: number) => `${encodeURIComponent(key)}.${revision}.json`;
/** UTF-8 length; each half of a surrogate pair counts two bytes. */
const bytes = (value: string) => {
  let total = value.length;
  for (let at = 0; at < value.length; at++) {
    const code = value.charCodeAt(at);
    if (code >= 0x80) total += code < 0x800 || (code >= 0xd800 && code <= 0xdfff) ? 1 : 2;
  }
  return total;
};
const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);
function isEntry(value: unknown): value is Entry {
  const entry = value as Partial<Entry> | null;
  return !!entry && typeof entry.key === 'string' && typeof entry.projectId === 'string' && finite(entry.revision) && finite(entry.bytes) && finite(entry.savedAt);
}
function refOf(key: string): [string, string] | undefined {
  try {
    const ref: unknown = JSON.parse(key);
    return Array.isArray(ref) && ref.length === 2 && ref.every(value => typeof value === 'string') ? ref as [string, string] : undefined;
  } catch { return undefined; }
}
const environmentOf = (key: string) => refOf(key)?.[0] ?? '';
function savedCopy(key: string, text: string, known: Entry): CachedSession | undefined {
  const ref = refOf(key), copy = JSON.parse(text) as Partial<CachedSession> | null, value = copy?.value;
  if (!ref || !value || value.session?.id !== ref[1] || value.projectId !== known.projectId || value.revision !== known.revision || !Array.isArray(value.session.blocks)) return undefined;
  if (copy.cursor !== undefined && typeof copy.cursor !== 'string') return undefined;
  return { value, ...(copy.cursor === undefined ? {} : { cursor: copy.cursor }), savedAt: known.savedAt };
}

export function createTranscriptCache(files: TranscriptFiles, retained: (key: string) => boolean, now: () => number = Date.now) {
  const closed = new Map<string, CachedSession>(), live = new Map<string, CachedSession>(), buried = new Map<string, number>(), unsaved = new Map<string, CachedSession>();
  let indexRevision = 0, newestIndex = 0;
  let entries = readIndex(), indexChanged = false, swept = false, pending: ReturnType<typeof setTimeout> | undefined;
  function readIndex(): Entry[] {
    let names: readonly string[];
    try { names = files.names(); } catch { return []; }
    const revisions = names.flatMap(name => { const revision = Number(INDEX_NAME.exec(name)?.[1]); return Number.isSafeInteger(revision) ? [revision] : []; }).sort((a, b) => b - a);
    newestIndex = revisions[0] ?? 0;
    for (const revision of revisions) {
      try {
        const text = files.read(transcriptIndexName(revision));
        const value = text === undefined ? undefined : JSON.parse(text) as { v?: unknown; entries?: unknown } | null;
        if (value?.v === VERSION && Array.isArray(value.entries) && value.entries.every(isEntry)) { indexRevision = revision; return value.entries; }
      } catch { continue; }
    }
    return [];
  }
  const remember = (map: Map<string, CachedSession>, key: string, copy: CachedSession) => {
    map.delete(key); map.set(key, copy);
    while (map.size > WARM_TRANSCRIPTS) map.delete(map.keys().next().value!);
  };
  const withinBounds = (all: readonly Entry[]) => {
    let counted = 0, total = 0, full = false;
    return all.filter(entry => {
      if (retained(entry.key)) return true;
      if (full || counted + 1 > OFFLINE_TRANSCRIPTS.count || total + entry.bytes > OFFLINE_TRANSCRIPTS.bytes) { full = true; return false; }
      counted++; total += entry.bytes;
      return true;
    });
  };
  function readSaved(key: string): CachedSession | undefined {
    const known = entries.find(entry => entry.key === key);
    if (!known) return undefined;
    try {
      const text = files.read(transcriptFileName(key, known.revision));
      const copy = text === undefined ? undefined : savedCopy(key, text, known);
      if (copy) return copy;
    } catch { /* Disposable cache misses do not prevent live reads. */ }
    drop(entry => entry === key);
    return undefined;
  }
  function flush() {
    clearTimeout(pending); pending = undefined;
    let next = entries;
    for (const [key, copy] of unsaved) {
      const known = next.find(entry => entry.key === key), rest = next.filter(entry => entry.key !== key);
      if (known?.revision === copy.value.revision && known.projectId === copy.value.projectId) { next = [{ ...known, savedAt: copy.savedAt ?? now() }, ...rest]; continue; }
      const text = JSON.stringify({ value: copy.value, ...(copy.cursor === undefined ? {} : { cursor: copy.cursor }) }), size = bytes(text);
      if (size > OFFLINE_TRANSCRIPTS.bytes) continue;
      try { files.write(transcriptFileName(key, copy.value.revision), text); } catch { continue; }
      next = [{ key, projectId: copy.value.projectId, revision: copy.value.revision, bytes: size, savedAt: copy.savedAt ?? now() }, ...rest];
    }
    unsaved.clear();
    const bounded = withinBounds(next);
    if (bounded.length !== entries.length || bounded.some((entry, index) => entry !== entries[index])) indexChanged = true;
    entries = bounded;
    if (!indexChanged && swept) return;
    const written = newestIndex + 1;
    try { files.write(transcriptIndexName(written), JSON.stringify({ v: VERSION, entries })); indexChanged = false; indexRevision = newestIndex = written; } catch { return; }
    const kept = new Set([transcriptIndexName(indexRevision), ...entries.map(entry => transcriptFileName(entry.key, entry.revision))]);
    try { for (const name of files.names()) if (!kept.has(name)) files.remove(name); swept = true; } catch { swept = false; }
  }
  const save = () => { if (pending === undefined) pending = setTimeout(flush, 0); };
  function drop(where: (key: string) => boolean) {
    let removed = false;
    for (const map of [closed, live, unsaved]) for (const key of [...map.keys()]) if (where(key)) { map.delete(key); removed = true; }
    const kept = entries.filter(entry => !where(entry.key));
    if (kept.length !== entries.length) { entries = kept; indexChanged = true; removed = true; }
    if (removed) save();
  }
  const queue = (key: string, copy: CachedSession) => { unsaved.delete(key); unsaved.set(key, { ...copy, savedAt: now() }); };
  const isBuried = (key: string, revision: number) => (buried.get(key) ?? -Infinity) >= revision;
  const cache: SessionCache = {
    // Chat views only: the daemon's resume cursor ignores the view, so a full read resumed from a chat copy would never get its output.
    read: (ref, view) => {
      if (view !== 'chat') return undefined;
      const key = transcriptKey(ref);
      return closed.get(key) ?? unsaved.get(key) ?? readSaved(key);
    },
    keep(ref, view, copy, promotion) {
      if (view !== 'chat') return;
      const key = transcriptKey(ref);
      if (copy.value.archived) { cache.forget(ref); return; }
      if (isBuried(key, copy.value.revision)) return;
      remember(live, key, copy);
      if (promotion === 'in-place' && !closed.has(key)) return;
      remember(closed, key, copy);
      queue(key, copy);
      // An open conversation's streamed updates reach the file at the next save or flush, not one rewrite per update.
      if (promotion !== 'in-place') save();
    },
    forget(ref) { const key = transcriptKey(ref); drop(other => other === key); },
    forgetMachine(env) { drop(key => environmentOf(key) === env); },
  };
  return { cache, flush,
    retain(key: string) {
      const copy = live.get(key) ?? closed.get(key);
      if (!copy || isBuried(key, copy.value.revision) || entries.find(entry => entry.key === key)?.revision === copy.value.revision) return;
      queue(key, copy); flush();
    },
    persistOpened(copies: readonly OpenedCopy[]) {
      for (const { ref, copy } of copies) {
        const key = transcriptKey(ref);
        if (!copy.value.archived && !isBuried(key, copy.value.revision)) queue(key, copy);
      }
      flush();
    },
    sweep(paired: ReadonlySet<string>) { drop(key => !paired.has(environmentOf(key))); },
    observe(env: string, index: IndexState) {
      if (!index.loaded || index.error || index.projects.some(project => !index.freshProjects.has(project.id))) return;
      for (const entry of entries) {
        const [environmentId, sessionId] = refOf(entry.key) ?? [];
        if (environmentId !== env) continue;
        const row = index.rows.find(item => item.id === sessionId);
        if (!row || row.archived) { buried.set(entry.key, row?.revision ?? Infinity); drop(key => key === entry.key); }
        else if (row.revision > (buried.get(entry.key) ?? -Infinity)) buried.delete(entry.key);
        if (row && row.projectId !== entry.projectId) drop(key => key === entry.key);
      }
    },
    dispose() { flush(); closed.clear(); live.clear(); buried.clear(); unsaved.clear(); } };
}
