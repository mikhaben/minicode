import { Directory, File, Paths } from 'expo-file-system';
import { valueKeyProject, type DraftCache, type ListCache, type QueuedSend, type QueuedSendStore, type SavedDraft, type SavedList, type SavedLists, type SavedValue, type ValueCache } from '@minicode/client';

export const LIST_CACHE_BYTES = 64 * 1024 * 1024;
const LISTS_VERSION = 2;
const VALUES_VERSION = 1;
const DRAFTS_VERSION = 1;
const QUEUED_SENDS_VERSION = 1;
export const DISK_WRITE_DELAY_MS = 2_000;
const LIST_FILE = /^[0-9a-f]{8}\.json(\.tmp)?$/;

type AppStateLike = { readonly currentState: string; addEventListener(event: 'change', listener: (state: string) => void): { remove(): void } };
export type DiskCaches = {
  lists: ListCache;
  values: ValueCache;
  drafts: DraftCache;
  queuedSends: QueuedSendStore;
  flush(): void;
  forget(environmentId: string): void;
  sweepMachineData(paired: readonly string[]): void;
  dropMemory(): void;
  dispose(): void;
};

function machineFileName(environmentId: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < environmentId.length; index++) {
    hash ^= environmentId.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return `${(hash >>> 0).toString(16).padStart(8, '0')}.json`;
}
function remove(target: File | Directory) {
  try { if (target.exists) target.delete(); } catch { return; }
}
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
function readJson(file: File): unknown {
  try {
    if (!file.exists) return undefined;
    return JSON.parse(file.textSync());
  } catch {
    remove(file);
    return undefined;
  }
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}
const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);
function strings(value: Record<string, unknown>, keys: string[]): boolean {
  return keys.every(key => typeof value[key] === 'string');
}
function optional(value: Record<string, unknown>, keys: string[], type: 'string' | 'number' | 'boolean'): boolean {
  return keys.every(key => value[key] == null || (typeof value[key] === type && (type !== 'number' || finite(value[key]))));
}
function isProject(value: unknown): boolean {
  return record(value) && strings(value, ['id', 'name', 'cwd']);
}
function isSummary(value: unknown): boolean {
  if (!record(value) || !strings(value, ['id', 'projectId', 'title', 'cwd', 'harness', 'model', 'runtimeMode', 'status'])
    || !['revision', 'createdAt', 'updatedAt'].every(key => finite(value[key]))
    || !optional(value, ['archived', 'needsInput', 'draft'], 'boolean')
    || !optional(value, ['seenAt'], 'number')
    || !optional(value, ['branch', 'automationId', 'providerSessionId', 'runId'], 'string')) return false;
  if ([value.attention, value.openAsk].some(wait => wait != null && (!record(wait) || !strings(wait, ['kind', 'title'])))) return false;
  return value.latestTurn == null || (record(value.latestTurn) && strings(value.latestTurn, ['runId', 'state'])
    && optional(value.latestTurn, ['error'], 'string') && optional(value.latestTurn, ['acceptedAt', 'dispatchedAt'], 'number'));
}
function isList(value: unknown): value is SavedList {
  return record(value) && Array.isArray(value.summaries) && value.summaries.every(isSummary) && optional(value, ['cursor'], 'string')
    && Array.isArray(value.pinned) && value.pinned.every(id => typeof id === 'string') && optional(value, ['build', 'pinsDigest'], 'string');
}
function savedLists(value: unknown, environmentId: string): SavedLists | undefined {
  if (!record(value) || value.v !== LISTS_VERSION || value.environmentId !== environmentId || !finite(value.savedAt)
    || !optional(value, ['projectsDigest'], 'string')
    || !Array.isArray(value.projects) || !value.projects.every(isProject) || !record(value.lists) || !Object.values(value.lists).every(isList)) return undefined;
  return {
    savedAt: value.savedAt,
    projects: value.projects as SavedLists['projects'],
    ...(typeof value.projectsDigest === 'string' ? { projectsDigest: value.projectsDigest } : {}),
    lists: value.lists as SavedLists['lists'],
  };
}

function listFiles(directory: Directory): { file: File; size: number; savedAt: number }[] {
  if (!directory.exists) return [];
  return directory.list().flatMap(entry => {
    if (!(entry instanceof File) || !LIST_FILE.test(entry.name)) return [];
    let savedAt = 0;
    try {
      const handle = entry.open();
      try { savedAt = Number(/"savedAt":(\d+)/.exec(String.fromCharCode(...handle.readBytes(64)))?.[1] ?? 0); } finally { handle.close(); }
    } catch { savedAt = 0; }
    return [{ file: entry, size: entry.info().size ?? 0, savedAt }];
  });
}
function enforceListBudget(directory: Directory, keep: string) {
  try {
    const files = listFiles(directory).sort((a, b) => a.savedAt - b.savedAt);
    let total = files.reduce((sum, item) => sum + item.size, 0);
    for (const item of files) {
      if (total <= LIST_CACHE_BYTES) break;
      if (item.file.uri === keep) continue;
      remove(item.file);
      total -= item.size;
    }
  } catch { return; }
}

const encoded = new WeakMap<object, string>();
function jsonOf(part: object): string {
  const known = encoded.get(part);
  if (known !== undefined) return known;
  const text = JSON.stringify(part);
  encoded.set(part, text);
  return text;
}
function jsonOfParts(parts: Readonly<Record<string, object>>): string {
  return `{${Object.entries(parts).map(([key, part]) => `${JSON.stringify(key)}:${jsonOf(part)}`).join(',')}}`;
}
function withParts(head: Record<string, unknown>, name: string, parts: Readonly<Record<string, object>>): string {
  return `${JSON.stringify(head).slice(0, -1)},${JSON.stringify(name)}:${jsonOfParts(parts)}}`;
}

type MachineStore<T> = {
  read(environmentId: string): T | undefined;
  write(environmentId: string, value: T): void;
  forget(environmentId: string): void;
  flush(): void;
  sweep(paired: readonly string[]): void;
  dropMemory(): void;
};
function machineStore<T>(options: {
  folder: string; decode(value: unknown, environmentId: string): T | undefined; encode(environmentId: string, value: T): string;
  written?(directory: Directory, target: File): void; changed(): void;
}): MachineStore<T> {
  const directory = () => new Directory(Paths.cache, options.folder);
  const fileOf = (environmentId: string) => new File(directory(), machineFileName(environmentId));
  const held = new Map<string, T | null>();
  const dirty = new Set<string>();
  return {
    read(environmentId) {
      const known = held.get(environmentId);
      if (known !== undefined) return known ?? undefined;
      let saved: T | undefined;
      try {
        const file = fileOf(environmentId), value = readJson(file);
        saved = options.decode(value, environmentId);
        if (value !== undefined && !saved) remove(file);
      } catch { saved = undefined; }
      held.set(environmentId, saved ?? null);
      return saved;
    },
    write(environmentId, value) {
      held.set(environmentId, value);
      dirty.add(environmentId);
      options.changed();
    },
    forget(environmentId) {
      held.set(environmentId, null);
      dirty.delete(environmentId);
      try { remove(fileOf(environmentId)); } catch { return; }
    },
    flush() {
      for (const environmentId of [...dirty]) {
        dirty.delete(environmentId);
        const value = held.get(environmentId);
        if (!value) continue;
        try {
          const target = fileOf(environmentId);
          replace(target, options.encode(environmentId, value));
          options.written?.(directory(), target);
        } catch { continue; }
      }
    },
    sweep(paired) {
      const kept = new Set(paired);
      for (const environmentId of [...held.keys()]) if (!kept.has(environmentId)) { held.delete(environmentId); dirty.delete(environmentId); }
      const names = new Set(paired.map(machineFileName));
      try {
        const folder = directory();
        if (folder.exists) for (const entry of folder.list()) if (entry instanceof File && !names.has(entry.name)) remove(entry);
      } catch { return; }
    },
    dropMemory() { held.clear(); dirty.clear(); },
  };
}

type SavedValues = Record<string, SavedValue<unknown>>;
function isSavedValue(value: unknown): value is SavedValue<unknown> {
  return record(value) && 'value' in value && finite(value.savedAt) && optional(value, ['digest'], 'string');
}
function savedValues(value: unknown, environmentId: string): SavedValues | undefined {
  if (!record(value) || value.v !== VALUES_VERSION || value.environmentId !== environmentId || !record(value.values) || !Object.values(value.values).every(isSavedValue)) return undefined;
  return value.values as SavedValues;
}

function savedDrafts(value: unknown): Record<string, SavedDraft> | undefined {
  if (!record(value) || value.v !== DRAFTS_VERSION || !record(value.drafts)) return undefined;
  const drafts: Record<string, SavedDraft> = {};
  for (const [key, draft] of Object.entries(value.drafts)) if (record(draft) && typeof draft.text === 'string') drafts[key] = draft as SavedDraft;
  return drafts;
}
function draftStore(draftEnvironment: (key: string) => string | undefined, changed: () => void) {
  const file = () => new File(Paths.document, 'drafts.json');
  let held: Record<string, SavedDraft> | undefined;
  let dirty = false;
  const load = () => {
    if (held) return held;
    try {
      const target = file(), value = readJson(target);
      held = savedDrafts(value);
      if (value !== undefined && !held) remove(target);
    } catch { held = undefined; }
    return held ??= {};
  };
  const flush = () => {
    if (!dirty || !held) return;
    dirty = false;
    try { replace(file(), JSON.stringify({ v: DRAFTS_VERSION, drafts: held })); } catch { return; }
  };
  const drop = (gone: (environmentId: string | undefined) => boolean) => {
    const current = load(), kept = Object.entries(current).filter(([key]) => !gone(draftEnvironment(key)));
    if (kept.length === Object.keys(current).length) return;
    held = Object.fromEntries(kept); dirty = true;
    flush();
  };
  const drafts: DraftCache = {
    read: load,
    write(key, draft) {
      const current = load();
      if (!draft && !(key in current)) return;
      if (draft) held = { ...current, [key]: draft };
      else { const { [key]: _dropped, ...rest } = current; held = rest; }
      dirty = true;
      changed();
    },
    forget(environmentId) { drop(owner => owner === environmentId); },
  };
  return { drafts, flush, sweep(paired: readonly string[]) { const kept = new Set(paired); drop(owner => owner === undefined || !kept.has(owner)); }, dropMemory() { held = undefined; dirty = false; } };
}

function queuedSendOf(value: unknown): QueuedSend | undefined {
  if (!record(value) || value.v !== QUEUED_SENDS_VERSION || !record(value.send)) return undefined;
  const send = value.send;
  if (!strings(send, ['commandId', 'environmentId', 'sessionId', 'method']) || !('params' in send) || !finite(send.queuedAt)
    || !['queued', 'held', 'sent'].includes(send.state as string) || !optional(send, ['sentAt'], 'number')
    || !record(send.seen) || typeof send.seen.status !== 'string' || (send.seen.runId !== null && typeof send.seen.runId !== 'string')) return undefined;
  return send as QueuedSend;
}
function queuedSendStore() {
  const directory = () => new Directory(Paths.document, 'queued-sends');
  const fileOf = (commandId: string) => new File(directory(), `${encodeURIComponent(commandId)}.json`);
  let held: Map<string, QueuedSend> | undefined;
  const load = () => {
    if (held) return held;
    held = new Map();
    try {
      const folder = directory();
      if (folder.exists) for (const entry of folder.list()) {
        if (!(entry instanceof File)) continue;
        const send = entry.name.endsWith('.json') ? queuedSendOf(readJson(entry)) : undefined;
        if (send && entry.name === fileOf(send.commandId).name) held.set(send.commandId, send);
        else remove(entry);
      }
    } catch { return held; }
    return held;
  };
  const drop = (gone: (send: QueuedSend) => boolean) => {
    for (const send of [...load().values()]) if (gone(send)) { held!.delete(send.commandId); remove(fileOf(send.commandId)); }
  };
  const store: QueuedSendStore = {
    read: () => [...load().values()].sort((a, b) => a.queuedAt - b.queuedAt),
    put(send) {
      replace(fileOf(send.commandId), JSON.stringify({ v: QUEUED_SENDS_VERSION, send }));
      load().set(send.commandId, send);
    },
    remove(commandId) { load().delete(commandId); remove(fileOf(commandId)); },
    forget(environmentId) { drop(send => send.environmentId === environmentId); },
  };
  return { store, flush() {}, sweep(paired: readonly string[]) { const kept = new Set(paired); drop(send => !kept.has(send.environmentId)); }, dropMemory() { held = undefined; } };
}

export function createDiskCaches(options: { appState: AppStateLike; draftEnvironment(key: string): string | undefined }): DiskCaches {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const changed = () => { timer ??= setTimeout(flush, DISK_WRITE_DELAY_MS); };
  const listStore = machineStore<SavedLists>({
    folder: 'lists', decode: savedLists, changed,
    encode: (environmentId, value) => withParts({
      v: LISTS_VERSION,
      savedAt: value.savedAt,
      environmentId,
      projects: value.projects,
      ...(value.projectsDigest === undefined ? {} : { projectsDigest: value.projectsDigest }),
    }, 'lists', value.lists),
    written: (directory, target) => enforceListBudget(directory, target.uri),
  });
  const valueStore = machineStore<SavedValues>({
    folder: 'values', decode: savedValues, changed,
    encode: (environmentId, values) => withParts({ v: VALUES_VERSION, environmentId }, 'values', values),
  });
  const draftFile = draftStore(options.draftEnvironment, changed);
  const queued = queuedSendStore();
  const stores = [listStore, valueStore, draftFile, queued];

  const lists: ListCache = { read: listStore.read, write: listStore.write, forget: listStore.forget };
  const values: ValueCache = {
    read<T>(environmentId: string, key: string) { return valueStore.read(environmentId)?.[key] as SavedValue<T> | undefined; },
    write(environmentId, key, saved) { valueStore.write(environmentId, { ...valueStore.read(environmentId), [key]: saved }); },
    forget: valueStore.forget,
    retainProjects(environmentId, projectIds) {
      const held = valueStore.read(environmentId);
      if (!held) return;
      const kept = Object.entries(held).filter(([key]) => { const projectId = valueKeyProject(key); return projectId === undefined || projectIds.has(projectId); });
      if (kept.length !== Object.keys(held).length) valueStore.write(environmentId, Object.fromEntries(kept));
    },
  };

  function flush() {
    if (timer !== undefined) { clearTimeout(timer); timer = undefined; }
    for (const store of stores) store.flush();
  }

  let previous = options.appState.currentState;
  const subscription = options.appState.addEventListener('change', state => {
    if (previous === 'active' && state !== 'active') flush();
    previous = state;
  });

  return {
    lists,
    values,
    drafts: draftFile.drafts,
    queuedSends: queued.store,
    flush,
    forget(environmentId) { listStore.forget(environmentId); valueStore.forget(environmentId); draftFile.drafts.forget(environmentId); queued.store.forget(environmentId); },
    sweepMachineData(paired) { for (const store of stores) store.sweep(paired); },
    dropMemory() { if (timer !== undefined) { clearTimeout(timer); timer = undefined; } for (const store of stores) store.dropMemory(); },
    dispose() { subscription.remove(); flush(); },
  };
}
