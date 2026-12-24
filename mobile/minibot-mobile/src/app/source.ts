import { createAccountBindings, createClient, valueKey, withValueCache, type IdentityFailure, type Client, type IndexState, type Lease, type MachineAccess, type SessionCache, type SessionRef, type Store } from '@minicode/client';
import { createMinibotSource, resolveMachine, type MachinePreference, type MinibotCall, type PreviewData, type ThemeMode } from '@minicode/minibot';
import type { Attachment, DeviceIdentity } from '@minicode/protocol';
import type { HostDataSource } from '@minicode/host';
import { attachmentLimitWarning, attachmentSizeError, kindFromMime, mergeAttachments, type AlertToggles, type MachineConnection, type MachineIdentityChange } from '@minicode/core';
import { AppState } from 'react-native';
import { createDiskCaches, createPhoneAlerts, createPush, holdTap, purgeMachinePreviewMedia, sweepPreviewMedia, type DiskCaches, type NotificationsModule, type PhoneAlerts } from '@minicode/platform-native';
import { createTapRouter, sessionOnScreen } from '../live/tapRouting';
import { createMinibotConnections } from './connections';
import type { Preferences, SavedMachine } from './preferences';
import { createMinibotUploads } from '../composer/uploads';
import { createTranscriptCache, nativeTranscriptFiles, transcriptKey, type TranscriptFiles } from './transcripts';
import { frameNotify } from './frameNotify';
import type { Picked } from '../composer/pickers';

export function createLiveAppSource(options: { client: Client; preference: MachinePreference; machines: MachineAccess; host: HostDataSource }) {
  const accounts = createAccountBindings(options.machines, env => env);
  const call: MinibotCall = (method, params, environmentId, signal) => options.host.call(method, params, { env: environmentId, signal });
  const source = createMinibotSource({ client: options.client, machines: options.machines, call, preference: options.preference, backgroundStopKeyStyle: 'mobile' });
  return { ...source, accounts, dispose() { accounts.dispose(); source.dispose(); } };
}
export const refKey = transcriptKey;
export const sideChatKey = (environmentId: string) => JSON.stringify([environmentId]);
function draftMachine(key: string): string | undefined {
  try { const parsed: unknown = JSON.parse(key); return Array.isArray(parsed) && typeof parsed[0] === 'string' ? parsed[0] : undefined; } catch { return undefined; }
}
type Upload = { id: string; path: string; file: Picked; state: 'uploading' | 'ready' | 'failed'; progress: string; attachment?: Attachment; error?: string };
type Draft = { text: string; revision: number; files: readonly Upload[]; error?: string; submitted?: number };
const emptyDraft: Draft = { text: '', revision: 0, files: [] };
export type MachineList = { machines: readonly SavedMachine[]; error?: string; unsaved: boolean };
export type RuntimeOptions = {
  preview?: PreviewData;
  synthetic?: boolean;
  backgroundPreview?: { advance(): void };
  pickAttachments?(source: 'camera' | 'photos' | 'files'): Promise<Picked[]>;
  host: HostDataSource; machines: MachineAccess; preference: MachinePreference; machineList: Store<MachineList>;
  pair(link: string): Promise<void>; retryPairing(): Promise<void>; reconnect(id: string): void; disconnect(id: string): Promise<void>; dispose(): void;
  connection?(environmentId: string): MachineConnection | undefined;
  /** Whether the row under the composer shows: a choice kept on this phone. */
  modelPicker?: { shown(): boolean; set(shown: boolean): void; subscribe(listener: () => void): () => void };
  theme?: { read(): ThemeMode; write(mode: ThemeMode): void; subscribe(listener: () => void): () => void };
  /** This phone's device id on a machine it paired with. */
  deviceId?(environmentId: string): string | undefined;
  /** This phone's own name and icon, and saving them to every open machine. */
  identity?: { read(): DeviceIdentity; save(change: MachineIdentityChange): Promise<IdentityFailure[]>; subscribe(listener: () => void): () => void };
  reload?(): Promise<void>;
  cache?: SessionCache;
  transcriptFiles?: TranscriptFiles;
  caches?: DiskCaches;
  /** This phone's notification toggles, kept with its preferences; `module` stands in for expo-notifications in a test. */
  notifications?: { toggles: { read(): AlertToggles; write(next: AlertToggles): void }; module?: NotificationsModule };
};
export function createLiveRuntime(options: RuntimeOptions) {
  const unanswered = (key: string) => client.queuedSends?.getSnapshot().some(send => send.phase !== 'accepted' && refKey(send) === key) ?? false;
  const ownedCache = options.cache ? undefined : createTranscriptCache(options.transcriptFiles ?? nativeTranscriptFiles(), unanswered);
  const ownedCaches = options.caches ? undefined : createDiskCaches({ appState: AppState, draftEnvironment: draftMachine });
  const caches = options.caches ?? ownedCaches!;
  const launched = options.machineList.getSnapshot();
  if (launched.error === undefined) {
    const paired = launched.machines.filter(machine => machine.state === 'paired').map(machine => machine.environmentId);
    caches.sweepMachineData(paired); ownedCache?.sweep(new Set(paired)); sweepPreviewMedia();
  }
  const invalidation = frameNotify();
  const machines = withValueCache(options.machines, (method, params, read) => options.host.read(method, params, read), caches.values);
  const client = createClient({ host: options.host, machines, cache: options.cache ?? ownedCache!.cache, listCache: caches.lists, valueCache: caches.values, queuedSends: caches.queuedSends, notify: invalidation.notify });
  const source = createLiveAppSource({ client, machines, preference: options.preference, host: options.host });
  const retainQueued = () => { for (const send of client.queuedSends?.getSnapshot() ?? []) if (send.phase !== 'accepted') ownedCache?.retain(refKey(send)); };
  const stopRetaining = client.queuedSends?.subscribe(retainQueued);
  retainQueued();
  const stopChosenHome = source.holdChosenHome({ getSnapshot: () => options.machineList.getSnapshot().machines.map(machine => machine.environmentId), subscribe: options.machineList.subscribe });
  const tap = holdTap();
  const push = options.notifications && createPush({ onTap: tap.deliver, isVisible: target => sessionOnScreen(source, target), ...options.notifications.module ? { notifications: options.notifications.module } : {} });
  const pairedTargets = () => options.machineList.getSnapshot().machines.filter(machine => machine.state === 'paired');
  const alerts: PhoneAlerts | undefined = push && createPhoneAlerts({ push, host: options.host, machines, listTargets: pairedTargets, appState: AppState, toggles: options.notifications!.toggles });
  const stopTargets = alerts && options.machineList.subscribe(() => alerts.sync());
  const routeTap = createTapRouter({ source, paired: environmentId => pairedTargets().some(machine => machine.environmentId === environmentId) });
  const catalogs = new Map<string, { lease: Lease<IndexState>; stop(): void }>();
  const forgotten = new Set<string>();
  const forgetMachineData = (id: string) => {
    caches.forget(id); ownedCache?.cache.forgetMachine(id); client.queuedSends?.forget(id); purgeMachinePreviewMedia(id);
    const held = [...drafts.keys()].filter(key => draftMachine(key) === id);
    for (const key of held) drafts.delete(key);
    if (held.length) for (const listener of listeners) listener();
  };
  function refreshCatalogs() {
    const known = options.machineList.getSnapshot();
    const ids = new Set(known.machines.map(machine => machine.environmentId));
    for (const machine of known.machines) {
      if (machine.state === 'paired') forgotten.delete(machine.environmentId);
      else if (!forgotten.has(machine.environmentId)) { forgotten.add(machine.environmentId); forgetMachineData(machine.environmentId); }
    }
    for (const [id, held] of catalogs) if (!ids.has(id)) { held.stop(); held.lease.release(); catalogs.delete(id); source.accounts.forgetMachine(id); client.forgetMachine(id); forgetMachineData(id); }
    for (const id of ids) if (!catalogs.has(id)) {
      const lease = client.indexes.acquire(id), inspect = () => ownedCache?.observe(id, lease.getSnapshot());
      catalogs.set(id, { lease, stop: lease.subscribe(inspect) }); inspect();
    }
  }
  const drafts = new Map<string, Draft>(), listeners = new Set<() => void>(), controllers = new Map<string, AbortController>();
  for (const [key, saved] of Object.entries(caches.drafts.read())) drafts.set(key, { ...emptyDraft, text: saved.text, revision: 1 });
  refreshCatalogs();
  const stopCatalogs = options.machineList.subscribe(refreshCatalogs);
  const uploads = createMinibotUploads(options.host);
  let disposed = false;
  const publish = () => { if (!disposed) for (const listener of listeners) listener(); };
  const read = (ref: SessionRef) => drafts.get(refKey(ref)) ?? emptyDraft;
  const store = (key: string, draft: Draft) => {
    if (disposed) return;
    if (draft.text !== drafts.get(key)?.text) caches.drafts.write(key, draft.text ? { text: draft.text } : undefined);
    drafts.set(key, draft); publish();
  };
  const put = (ref: SessionRef, draft: Draft) => store(refKey(ref), draft);
  const mutate = (ref: SessionRef, change: Partial<Draft>) => { const draft = read(ref); put(ref, { ...draft, ...change, revision: draft.revision + 1 }); };
  async function upload(ref: SessionRef, item: Upload) {
    const captured = { ...ref }, controller = new AbortController(); controllers.set(item.id, controller);
    const update = (change: Partial<Upload>) => { const draft = read(captured); put(captured, { ...draft, files: draft.files.map(file => file.id === item.id ? { ...file, ...change } : file) }); };
    update({ state: 'uploading', error: undefined, progress: 'Uploading…' });
    try {
      const receipt = await uploads.upload(item.file, { environmentId: captured.environmentId, signal: controller.signal, onProgress: (sent, total) => update({ progress: `${sent} / ${total} bytes` }) });
      if (!controller.signal.aborted) update({ state: 'ready', progress: 'Ready', attachment: { ...receipt, name: item.file.name, mimeType: item.file.mimeType, size: item.file.size, kind: kindFromMime(item.file.mimeType) } });
    } catch (error) { if (!controller.signal.aborted) update({ state: 'failed', error: String(error instanceof Error ? error.message : error) }); }
    finally { if (controllers.get(item.id) === controller) controllers.delete(item.id); }
  }
  const appState = AppState.addEventListener('change', state => { if (state !== 'active') ownedCache?.persistOpened(client.sessions.openedCopies('chat')); });
  return {
    ...options, machines, caches, source, uploads, alerts, routeTaps: () => tap.ready(target => { void routeTap(target); }),
    drafts: {
      read, subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
      change(ref: SessionRef, text: string) { mutate(ref, { text, error: undefined }); },
      fail(ref: SessionRef, error: string) { put(ref, { ...read(ref), error }); },
      add(ref: SessionRef, picked: readonly Picked[]) {
        if (!picked.length) return;
        const draft = read(ref), error = attachmentSizeError(picked);
        if (error) { put(ref, { ...draft, error }); return; }
        const incoming: Upload[] = picked.map(file => ({ id: crypto.randomUUID(), path: file.uri, file, state: 'uploading', progress: 'Waiting…' }));
        const merged = mergeAttachments(draft.files, incoming), accepted = merged.filter(file => incoming.includes(file));
        mutate(ref, { files: merged, error: attachmentLimitWarning(draft.files, incoming, merged) ?? undefined });
        for (const item of accepted) void upload(ref, item);
      },
      remove(ref: SessionRef, id: string) { controllers.get(id)?.abort(); mutate(ref, { files: read(ref).files.filter(file => file.id !== id) }); },
      retry(ref: SessionRef, id: string) { const item = read(ref).files.find(file => file.id === id); if (item?.state === 'failed') void upload(ref, item); },
      submitted(ref: SessionRef, revision: number) { put(ref, { ...read(ref), submitted: revision }); },
      accepted(ref: SessionRef, revision: number) { const draft = read(ref); if (draft.revision === revision) mutate(ref, { text: '', files: [], error: undefined, submitted: undefined }); },
      side: {
        read: (environmentId: string) => drafts.get(sideChatKey(environmentId))?.text ?? '',
        change(environmentId: string, text: string) { const key = sideChatKey(environmentId), draft = drafts.get(key) ?? emptyDraft; store(key, { ...draft, text, revision: draft.revision + 1 }); },
      },
    },
    dispose() {
      if (disposed) return; disposed = true;
      stopTargets?.(); stopRetaining?.(); stopChosenHome(); alerts?.dispose(); push?.dispose();
      appState.remove(); stopCatalogs(); for (const held of catalogs.values()) { held.stop(); held.lease.release(); } catalogs.clear();
      for (const controller of controllers.values()) controller.abort(); controllers.clear();
      uploads.dispose(); source.dispose(); invalidation.dispose(); ownedCache?.dispose(); ownedCaches?.dispose(); options.dispose(); listeners.clear(); drafts.clear();
    },
  };
}
export type LiveRuntime = ReturnType<typeof createLiveRuntime>;
export function savedLaunch(preferences: Pick<Preferences, 'machine' | 'machines'>, values: Pick<DiskCaches['values'], 'read'>): boolean {
  const environmentId = resolveMachine(preferences.machine, preferences.machines.map(machine => machine.environmentId));
  return environmentId !== null && values.read(environmentId, valueKey('minibot.profile', {})) !== undefined;
}
export function startPhoneRuntime(): { saved: boolean; runtime: Promise<LiveRuntime> } {
  let connections: ReturnType<typeof createMinibotConnections> | undefined, caches: DiskCaches | undefined;
  try {
    connections = createMinibotConnections();
    caches = createDiskCaches({ appState: AppState, draftEnvironment: draftMachine });
    return { saved: savedLaunch(connections.preferences.getSnapshot().value, caches.values), runtime: phoneRuntime(connections, caches) };
  } catch (error) {
    caches?.dispose(); connections?.dispose();
    return { saved: false, runtime: Promise.reject(error instanceof Error ? error : new Error(String(error))) };
  }
}
async function phoneRuntime(connections: ReturnType<typeof createMinibotConnections>, caches: DiskCaches) {
  try { await connections.ready; } catch { /* Recovery remains available on Machines. */ }
  const result = createLiveRuntime({ host: connections.host, machines: connections.machines, preference: connections.preferences.machine, caches,
    machineList: connections, notifications: { toggles: connections.preferences.notifications }, pair: connections.pair, retryPairing: connections.retryPairing, reconnect: connections.reconnect, deviceId: connections.deviceId, connection: connections.connection, modelPicker: connections.preferences.modelPicker, theme: connections.preferences.theme, identity: { read: connections.preferences.identity.read, save: connections.saveIdentity, subscribe: connections.preferences.subscribe },
    disconnect: connections.disconnect, dispose: () => { connections.dispose(); caches.dispose(); }, reload: async () => {
      await connections.reload();
      await result.source.chooseMachine(await connections.preferences.machine.read());
    } });
  return result;
}
export async function createSyntheticRuntime(verification?: string) {
  // Metro folds `if (__DEV__)` away in a release bundle, and the synthetic source's mock host with it.
  if (__DEV__) return (await import('./source.synthetic')).createSyntheticRuntime(verification);
  throw new Error('Synthetic source is development-only');
}
