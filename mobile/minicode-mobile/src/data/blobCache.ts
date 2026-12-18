import { useCallback, useMemo, useSyncExternalStore } from 'react';
import { Directory, File, Paths } from 'expo-file-system';
import { host } from '@minicode/host';
import { FILE_PREVIEW_IMAGE_BYTES, readBlob } from '@minicode/core';
import type { ImageRef } from '@minicode/protocol';
import { errorMessage } from '../app/types';
import type { MachineKey } from './machines';
import { hashString, whenIdle } from './storeKit';

/** The backend's upload cap (blobs.rs:55-68): a larger image waits for an explicit Load (D49). */
export const IMAGE_PREVIEW_BYTES = FILE_PREVIEW_IMAGE_BYTES;
/** Policy (perf.md P10): the blob file cache keeps at most this many bytes, oldest evicted first. */
export const BLOB_CACHE_BYTES = 256 * 1024 * 1024;
/** Policy (perf.md P10): two reads keep about 1 MiB of pages in flight ahead of session deltas. */
export const BLOB_READS = 2;
const IMAGE_TYPES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/heic', 'image/heif']);
const BLOB_ID = /^[A-Za-z0-9-]{1,128}$/;
/** Whether the cache shows this type as an image. */
export function isCachedImageType(mimeType: string): boolean { return IMAGE_TYPES.has(mimeType); }

/**
 * A note's `blob:<id>` image (desktop `readNoteImage`): its type and size arrive with the read, and
 * notes take images only up to the upload cap, the preview limit.
 */
export type NoteImageRef = { blobId: string; name: string };
export type CachedImageRef = ImageRef | NoteImageRef | (Omit<ImageRef, 'blobId'> & { path: string });

export type BlobImageState = { uri?: string; state: 'loading' | 'ready' | 'too-large' | 'error'; error?: string };
type Entry = {
  key: string; machineKey: MachineKey; ref: CachedImageRef; fileId: string;
  refs: number; snapshot: BlobImageState; listeners: Set<() => void>;
  reading?: AbortController; dead: boolean;
};

const entries = new Map<string, Entry>();
const queue: Entry[] = [];
let active = 0;
/** Files used in this run, by URI, in order of last use; older runs' files rank by modification time. */
const touched = new Map<string, number>();
let touchSeq = 0;
let evictionPending = false;

function blobDirectory(machineKey: MachineKey) { return new Directory(Paths.cache, 'blobs', hashString(machineKey)); }
export function blobFile(machineKey: MachineKey, blobId: string) { return new File(blobDirectory(machineKey), blobId); }
function partFile(machineKey: MachineKey, blobId: string) { return new File(blobDirectory(machineKey), `${blobId}.part`); }
function touch(uri: string) { touched.delete(uri); touched.set(uri, ++touchSeq); }
function keyOf(machineKey: MachineKey, blobId: string) { return `${machineKey}\n${blobId}`; }
function sourceId(ref: CachedImageRef) { return 'blobId' in ref ? ref.blobId : `path:${ref.path}`; }

function initial(machineKey: MachineKey, ref: CachedImageRef): BlobImageState {
  if ('blobId' in ref ? !BLOB_ID.test(ref.blobId) : !ref.path.startsWith('/') || ref.path.includes('\0')) return { state: 'error', error: `Image ${ref.name} has an invalid source` };
  if ('mimeType' in ref && !IMAGE_TYPES.has(ref.mimeType)) return { state: 'error', error: `Image ${ref.name} has an unsupported type ${ref.mimeType}` };
  try {
    if ('blobId' in ref) {
      const file = blobFile(machineKey, ref.blobId);
      // A blob file is published only after a complete read, so one of unknown size is whole.
      if (file.exists && (!('size' in ref) || file.size === ref.size)) { touch(file.uri); return { uri: file.uri, state: 'ready' }; }
    }
  } catch { /* unreadable cache: read the blob again */ }
  if ('size' in ref && ref.size > IMAGE_PREVIEW_BYTES) return { state: 'too-large', error: `Image too large to preview: image_preview_bytes=${IMAGE_PREVIEW_BYTES}, asked for ${ref.size}` };
  return { state: 'loading' };
}

function entryFor(machineKey: MachineKey, ref: CachedImageRef): Entry {
  const key = keyOf(machineKey, sourceId(ref));
  let entry = entries.get(key);
  if (!entry) {
    entry = { key, machineKey, ref, fileId: 'blobId' in ref ? ref.blobId : `path-${crypto.randomUUID()}`, refs: 0, snapshot: initial(machineKey, ref), listeners: new Set(), dead: false };
    entries.set(key, entry);
  }
  return entry;
}
function settle(entry: Entry, snapshot: BlobImageState) {
  if (entry.dead) return;
  entry.snapshot = snapshot;
  for (const listener of [...entry.listeners]) listener();
}
function forget(entry: Entry) {
  if (entry.refs === 0 && !entry.reading && entries.get(entry.key) === entry) {
    entries.delete(entry.key);
    if ('path' in entry.ref) {
      const file = blobFile(entry.machineKey, entry.fileId);
      touched.delete(file.uri);
      try { if (file.exists) file.delete(); } catch { scheduleEviction(); }
    }
  }
}

async function readPathImage(machineKey: MachineKey, path: string, signal: AbortSignal, onPage: (chunk: string) => void) {
  let offset = 0, size: number | undefined;
  for (;;) {
    const page = await host.call('files.readBytes', { path, purpose: 'attach', offset }, { env: machineKey, signal });
    if ((size !== undefined && size !== page.size) || !Number.isSafeInteger(page.size) || page.size < 0 ||
      !Number.isSafeInteger(page.offset) || page.offset < offset || page.offset > page.size ||
      (!page.eof && page.offset === offset) || page.eof !== (page.offset === page.size)) throw new Error(`Image ${path} has an invalid page at offset ${offset}`);
    if (!signal.aborted) onPage(page.data);
    if (page.eof) return { size: page.size };
    offset = page.offset;
    size = page.size;
  }
}

function start(entry: Entry) {
  if (entry.reading || entry.dead) return;
  entry.reading = new AbortController();
  queue.push(entry);
  pump();
}
function pump() {
  while (active < BLOB_READS && queue.length) void read(queue.shift()!);
}

/**
 * Streams an image's pages into a part file and publishes the final file only after the read
 * completed and its size and type check out; a failure deletes the part (D71).
 */
async function read(entry: Entry) {
  active++;
  const { machineKey, ref } = entry;
  const signal = entry.reading!.signal;
  const part = partFile(machineKey, entry.fileId);
  try {
    blobDirectory(machineKey).create({ intermediates: true, idempotent: true });
    if (part.exists) part.delete();
    part.create();
    const onPage = (chunk: string) => { if (!signal.aborted) part.write(chunk, { encoding: 'base64', append: true }); };
    const result = 'blobId' in ref ? await readBlob(host, {
      id: ref.blobId, env: machineKey, signal, ...('size' in ref ? { size: ref.size } : {}),
      accept: mimeType => IMAGE_TYPES.has(mimeType), onPage,
    }) : await readPathImage(machineKey, ref.path, signal, onPage);
    if (signal.aborted) throw new Error('Image read cancelled');
    const written = part.size;
    if (written !== result.size) throw new Error(`Image ${ref.name} wrote ${written} of ${result.size} bytes`);
    const target = blobFile(machineKey, entry.fileId);
    part.moveSync(target, { overwrite: true });
    touch(target.uri);
    settle(entry, { uri: target.uri, state: 'ready' });
    scheduleEviction();
  } catch (error) {
    try { if (part.exists) part.delete(); } catch { /* a stray part is deleted on the next access */ }
    if (!signal.aborted) settle(entry, { state: 'error', error: errorMessage(error) });
  } finally {
    active--;
    entry.reading = undefined;
    forget(entry);
    pump();
  }
}

function acquire(entry: Entry, listener: () => void): () => void {
  entry.listeners.add(listener);
  entry.refs++;
  if (entry.snapshot.state === 'ready') {
    const next = 'blobId' in entry.ref ? initial(entry.machineKey, entry.ref)
      : blobFile(entry.machineKey, entry.fileId).exists ? entry.snapshot : { state: 'loading' as const };
    if (next.state !== 'ready') settle(entry, next);
  }
  if (entry.snapshot.state === 'loading') start(entry);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    entry.listeners.delete(listener);
    entry.refs--;
    forget(entry);
  };
}

/** Starts an image the size limit held back. */
export function loadBlobImage(machineKey: MachineKey, ref: CachedImageRef) {
  const entry = entryFor(machineKey, ref);
  if (entry.snapshot.state !== 'too-large') return;
  settle(entry, { state: 'loading' });
  start(entry);
}

/**
 * An image as a `file://` URI (D49): one read per source while mounted, at most two reads at once,
 * and images over 20 MiB only after `load()`. Immutable blobs reuse disk files; mutable paths and
 * failed reads are read again once every view of them has unmounted.
 */
export function useBlobImage(machineKey: MachineKey, ref: CachedImageRef): BlobImageState & { load: () => void } {
  const key = keyOf(machineKey, sourceId(ref));
  // One source's metadata stays fixed while its views hold the entry.
  const subscribe = useCallback((listener: () => void) => acquire(entryFor(machineKey, ref), listener), [key]); // eslint-disable-line react-hooks/exhaustive-deps
  const snapshot = useSyncExternalStore(subscribe, () => entryFor(machineKey, ref).snapshot);
  const load = useCallback(() => loadBlobImage(machineKey, ref), [key]); // eslint-disable-line react-hooks/exhaustive-deps
  return useMemo(() => ({ ...snapshot, load }), [snapshot, load]);
}

/**
 * Deletes the oldest cached images until the cache holds at most `cap` bytes, and every part file
 * no read is writing. Files of this run rank by last use, older ones by modification time.
 */
export function evictBlobCache(cap = BLOB_CACHE_BYTES) {
  const root = new Directory(Paths.cache, 'blobs');
  if (!root.exists) return;
  const writing = new Set([...entries.values()].filter(entry => entry.reading).map(entry => partFile(entry.machineKey, entry.fileId).uri));
  const files: { file: File; size: number; seq: number; time: number }[] = [];
  let total = 0;
  for (const directory of root.list()) {
    if (!(directory instanceof Directory)) continue;
    for (const file of directory.list()) {
      if (!(file instanceof File)) continue;
      if (file.name.endsWith('.part')) { if (!writing.has(file.uri)) file.delete(); continue; }
      const info = file.info();
      const size = info.size ?? 0;
      total += size;
      files.push({ file, size, seq: touched.get(file.uri) ?? 0, time: info.modificationTime ?? 0 });
    }
  }
  files.sort((a, b) => a.seq - b.seq || a.time - b.time || a.file.uri.localeCompare(b.file.uri));
  for (const { file, size } of files) {
    if (total <= cap) break;
    file.delete();
    touched.delete(file.uri);
    total -= size;
  }
}
function scheduleEviction() {
  if (evictionPending) return;
  evictionPending = true;
  whenIdle(() => {
    evictionPending = false;
    try { evictBlobCache(); } catch { /* eviction retries after the next write */ }
  });
}

/** Deletes the cached images of a machine this iPhone no longer pairs with. */
export function deleteBlobFiles(machine: MachineKey) {
  const directory = blobDirectory(machine);
  for (const uri of [...touched.keys()]) if (uri.startsWith(directory.uri)) touched.delete(uri);
  try { if (directory.exists) directory.delete(); } catch { /* eviction deletes what is left by size */ }
}

/** Stops the reads of a disconnected machine, or of every machine; their files go with `deleteBlobFiles`. */
export function disposeBlobCache(machine?: MachineKey) {
  for (const entry of [...entries.values()]) if (machine === undefined || entry.machineKey === machine) {
    entry.dead = true;
    entry.reading?.abort();
    entries.delete(entry.key);
    const queued = queue.indexOf(entry);
    if (queued >= 0) { queue.splice(queued, 1); entry.reading = undefined; }
  }
}
