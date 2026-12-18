import { useCallback, useSyncExternalStore } from 'react';
import { Directory, File, Paths } from 'expo-file-system';
import { host } from '@minicode/host';
import type { ProjectLogoType } from '@minicode/protocol';
import { errorMessage } from '../app/types';
import type { MachineKey } from './machines';
import { hashString } from './storeKit';

export type ProjectLogoImage = { kind: 'image'; uri: string } | { kind: 'svg'; xml: string } | { kind: 'failed'; error: string };
type Entry = { logo?: ProjectLogoImage; listeners: Set<() => void>; reading: boolean };
type DrawnLogoType = Exclude<ProjectLogoType, 'unknown'>;

const EXTENSIONS: Record<DrawnLogoType, string> = { 'image/png': 'png', 'image/jpeg': 'jpg', 'image/gif': 'gif', 'image/webp': 'webp', 'image/svg+xml': 'svg' };
const entries = new Map<string, Entry>();
const REVISION = /^[0-9a-f]{16}$/;

function logoDirectory(machine: MachineKey) { return new Directory(Paths.cache, 'project-logos', hashString(machine)); }
function drawn(type: string): type is DrawnLogoType { return Object.hasOwn(EXTENSIONS, type); }
function logoFile(machine: MachineKey, projectId: string, revision: string, type: DrawnLogoType) {
  return new File(logoDirectory(machine), `${hashString(projectId)}-${revision}.${EXTENSIONS[type]}`);
}
function shown(file: File, type: DrawnLogoType): ProjectLogoImage {
  return type === 'image/svg+xml' ? { kind: 'svg', xml: file.textSync() } : { kind: 'image', uri: file.uri };
}
function cached(machine: MachineKey, projectId: string, revision: string): ProjectLogoImage | undefined {
  for (const type of Object.keys(EXTENSIONS) as DrawnLogoType[]) {
    const file = logoFile(machine, projectId, revision, type);
    if (file.exists) return shown(file, type);
  }
  return undefined;
}

async function read(machine: MachineKey, projectId: string, revision: string, entry: Entry) {
  entry.reading = true;
  try {
    const logo = await host.call('projects.logo.get', { projectId }, { env: machine });
    if (logo.revision !== revision) throw new Error(`Project logo ${revision} was replaced by ${logo.revision}`);
    const type = logo.contentType;
    if (!drawn(type)) throw new Error(`Project logo ${revision} has an image type this app cannot draw: ${type}`);
    const directory = logoDirectory(machine);
    directory.create({ intermediates: true, idempotent: true });
    const file = logoFile(machine, projectId, revision, type);
    if (file.exists) file.delete();
    file.create();
    file.write(logo.data, { encoding: 'base64' });
    entry.logo = shown(file, type);
  } catch (error) {
    entry.logo = { kind: 'failed', error: errorMessage(error) };
  } finally {
    entry.reading = false;
    for (const listener of [...entry.listeners]) listener();
  }
}

function entryFor(machine: MachineKey, projectId: string, revision: string): Entry {
  const key = `${machine}\n${projectId}\n${revision}`;
  let entry = entries.get(key);
  if (!entry) {
    let logo: ProjectLogoImage | undefined;
    if (!REVISION.test(revision)) logo = { kind: 'failed', error: `Project logo revision ${JSON.stringify(revision)} is not 16 lowercase hex digits, so it names no file.` };
    else try { logo = cached(machine, projectId, revision); } catch { logo = undefined; }
    entry = { ...(logo ? { logo } : {}), listeners: new Set(), reading: false };
    entries.set(key, entry);
  }
  return entry;
}

export function useProjectLogo(machine: MachineKey, projectId: string | undefined, revision: string | undefined): ProjectLogoImage | undefined {
  const subscribe = useCallback((listener: () => void) => {
    if (projectId === undefined || revision === undefined) return () => {};
    const entry = entryFor(machine, projectId, revision);
    entry.listeners.add(listener);
    if (!entry.logo && !entry.reading) void read(machine, projectId, revision, entry);
    return () => { entry.listeners.delete(listener); };
  }, [machine, projectId, revision]);
  return useSyncExternalStore(subscribe, () => projectId === undefined || revision === undefined ? undefined : entryFor(machine, projectId, revision).logo);
}

export function retryFailedProjectLogos(machine: MachineKey) {
  for (const [key, entry] of entries) {
    const [owner, projectId, revision] = key.split('\n') as [string, string, string];
    if (owner !== machine || entry.logo?.kind !== 'failed' || entry.reading || !REVISION.test(revision)) continue;
    if (entry.listeners.size) void read(machine, projectId, revision, entry);
    else entries.delete(key);
  }
}

export function deleteProjectLogos(machine: MachineKey) {
  for (const key of [...entries.keys()]) if (key.startsWith(`${machine}\n`)) entries.delete(key);
  try { const directory = logoDirectory(machine); if (directory.exists) directory.delete(); } catch { entries.clear(); }
}
