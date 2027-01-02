import { useSyncExternalStore } from 'react';
import * as SecureStore from 'expo-secure-store';
import { CommonActions, StackActions } from '@react-navigation/native';
import { unregisterPush } from '@minicode/client';
import { withMachineEvent, type MachineEvent } from '@minicode/core';
import { host } from '@minicode/host';
import type { PairedHost } from '@minicode/host/pairing';
import { machineConnection } from '../app/hostRuntime';
import { navigationRef } from '../app/AppNavigator';
import type { MachineWork } from './commands';
import { prefsSnapshot, savedPrefsUnreadable, subscribePrefs, updatePrefs } from './prefs';
import { credentialRepository, deleteToken, readToken, saveToken, type MachineToken, type SecureStorage } from './pairedHosts';
import { disposeMachineData, sweepMachineData } from './sourceData';

/**
 * A machine this iPhone pairs with, kept in prefs next to its SecureStore token (root D21). A
 * disconnected machine keeps its entry and history, and Connect pairs it again into the same entry.
 */
export type SavedMachine = {
  environmentId: string; baseUrl: string; name: string; icon?: string;
  /** "macOS · arm64" from the machine's last description, so its pages show it before it answers. */
  system?: string;
  state: 'paired' | 'disconnecting' | 'disconnected';
  /** Newest first. */
  history: readonly MachineEvent[];
  lastAddFolder?: string;
};
export function savedMachines(): readonly SavedMachine[] { return prefsSnapshot().prefs.machines; }
export function useSavedMachines(): readonly SavedMachine[] { return useSyncExternalStore(subscribePrefs, savedMachines); }

function writeMachines(change: (machines: readonly SavedMachine[]) => readonly SavedMachine[]) {
  if (!updatePrefs(prefs => ({ machines: change(prefs.machines) }))) throw new Error(prefsSnapshot().error ?? "Couldn't save the machine list");
}

/**
 * This install's device key: 16 random bytes as 22 base64url characters, the desktop's form within
 * the backend's 22-64 characters of `A-Za-z0-9_-`, created once and sent with every
 * pairing, so the machine continues this iPhone's device record and history (root D07). Calls
 * that overlap share one read, so two pairings never create two keys.
 */
export function deviceKey(storage: SecureStorage = SecureStore): Promise<string> {
  return credentialRepository(storage).deviceKey();
}

const tokens = new Map<string, MachineToken>();
/** Whether the tokens were read; until then the credentials are unknown, not empty. */
let loaded = false;
const tokenListeners = new Set<() => void>();
function tokensChanged() { for (const listener of [...tokenListeners]) listener(); }

/**
 * Reads the saved machines' tokens from SecureStore; until then no machine has a credential. A
 * disconnect a restart interrupted finishes, and a paired machine whose token is gone ends with
 * Access ended (part 3 I-D4). A disconnect that still can't finish stays `disconnecting`, to retry
 * from its page, and never holds back the other machines.
 */
export async function loadMachineTokens(storage: SecureStorage = SecureStore): Promise<void> {
  tokens.clear();
  const read = await Promise.all(savedMachines().map(async machine => ({ machine, token: await readToken(machine.environmentId, storage) })));
  for (const { machine, token } of read) {
    if (machine.state === 'disconnecting') await finishDisconnect(machine.environmentId, { event: 'disconnected', actor: 'this' }, storage).catch(() => {});
    else if (machine.state === 'paired' && !token) { endMachine(machine.environmentId, { event: 'accessEnded' }); disposeMachineData(machine.environmentId); }
    else if (machine.state === 'paired' && token) tokens.set(machine.environmentId, token);
  }
  loaded = true;
  if (!savedPrefsUnreadable()) sweepMachineData(savedMachines().filter(machine => machine.state === 'paired').map(machine => machine.environmentId));
  tokensChanged();
}

/** Machines whose connection stays open while it revokes this iPhone's own device. */
const revoking = new Set<string>();
/** The credential of every paired machine whose token is loaded: what the host runtime connects. */
export function machineCredentials(): PairedHost[] {
  return savedMachines().flatMap(machine => {
    const token = tokens.get(machine.environmentId);
    const connects = machine.state === 'paired' || revoking.has(machine.environmentId);
    return connects && token ? [{ ...token, environmentId: machine.environmentId, baseUrl: machine.baseUrl, name: machine.name }] : [];
  });
}
/**
 * The paired machines' credentials, read without changing anything, for a launch iOS made in the
 * background: a token the Keychain won't give up there, as while the phone is locked, skips its
 * machine and is never taken for an ended pairing, as `loadMachineTokens` takes a missing one;
 * `complete` is false then.
 */
export async function peekMachineCredentials(storage: SecureStorage = SecureStore): Promise<{ credentials: PairedHost[]; complete: boolean }> {
  const paired = savedMachines().filter(machine => machine.state === 'paired');
  const read = await Promise.all(paired.map(async ({ environmentId, baseUrl, name }): Promise<PairedHost | undefined> => {
    const token = await readToken(environmentId, storage).catch(() => undefined);
    return token && { ...token, environmentId, baseUrl, name };
  }));
  const credentials = read.filter(credential => credential !== undefined);
  return { credentials, complete: credentials.length === paired.length };
}
/** Calls `listener` with the credentials once the tokens are read, and whenever they change after that. */
export function watchCredentials(listener: (credentials: PairedHost[]) => void): () => void {
  let last: string | undefined;
  const check = () => {
    if (!loaded) return;
    const credentials = machineCredentials();
    const text = JSON.stringify(credentials);
    if (text !== last) { last = text; listener(credentials); }
  };
  tokenListeners.add(check);
  const prefs = subscribePrefs(check);
  check();
  return () => { tokenListeners.delete(check); prefs(); };
}

/** Pairings this iPhone has under way: an `unpaired` ending waits for them before it counts (root D07). */
const pairings = new Set<Promise<unknown>>();
/**
 * Runs a pairing that this iPhone started, from the request to its saved token. Pairing again with a
 * machine the phone is connected to makes the backend displace the old connection (`bye revoked`,
 * backend B3.1); that ending is this pairing's own and must not end the entry.
 */
export function trackPairing<T>(work: Promise<T>): Promise<T> {
  pairings.add(work);
  const done = () => { pairings.delete(work); };
  work.then(done, done);
  return work;
}

/** What a pairing asks of the work this iPhone keeps per machine (`ClientCommands`). */
export type MachineWorkStore = { machineWork(machine: string): MachineWork; forgetMachine(machine: string): void };
export type SaveResult = { kind: 'saved' } | { kind: 'confirm'; name: string; work: MachineWork };
/**
 * Saves a pairing: the token first, then the list entry, so a failed save can be retried with the
 * same credential. A machine already in the list keeps its entry, name, icon and history.
 *
 * A machine that answers at a saved address with another environment id was reset (owner
 * 2026-10-14, "Replace, ask on drafts"): the code is spent, so the pairing is kept, and it replaces
 * every entry at that address, in the first one's place and with its history, under the name and
 * icon the machine gives in its pairing answer. The replaced entries' tokens, cached data and work
 * on this iPhone are deleted; when that work holds drafts, pending operations or uncertain commands
 * (root E29), it answers `confirm` and saves nothing until the caller confirms.
 */
export async function savePairing(paired: PairedHost, work: MachineWorkStore, options: { confirmed?: boolean; storage?: SecureStorage } = {}): Promise<SaveResult> {
  const storage = options.storage ?? SecureStore;
  const replaced = savedMachines().filter(machine => machine.environmentId !== paired.environmentId && machine.baseUrl === paired.baseUrl);
  const [named] = replaced;
  if (!options.confirmed && named) {
    const held = replaced.map(machine => work.machineWork(machine.environmentId))
      .reduce((sum, next) => ({ drafts: sum.drafts + next.drafts, pending: sum.pending + next.pending, uncertain: sum.uncertain + next.uncertain, queued: sum.queued + next.queued }));
    if (held.drafts + held.pending + held.uncertain + held.queued > 0) return { kind: 'confirm', name: named.name, work: held };
  }
  await saveToken(paired.environmentId, { deviceId: paired.deviceId, deviceToken: paired.deviceToken }, storage);
  tokens.set(paired.environmentId, { deviceId: paired.deviceId, deviceToken: paired.deviceToken });
  const event: MachineEvent = { event: 'paired', at: Date.now() };
  const gone = new Set(replaced.map(machine => machine.environmentId));
  writeMachines(machines => {
    const current = machines.find(machine => machine.environmentId === paired.environmentId);
    const first = machines.find(machine => gone.has(machine.environmentId));
    const saved: SavedMachine = current ? { ...current, baseUrl: paired.baseUrl, state: 'paired', history: withMachineEvent(current.history, event) }
      : { environmentId: paired.environmentId, baseUrl: paired.baseUrl, name: paired.name, ...(paired.icon ? { icon: paired.icon } : {}), state: 'paired', history: first ? withMachineEvent(first.history, event) : [event] };
    const place = current ?? first;
    const kept = machines.flatMap(machine => machine === place ? [saved] : gone.has(machine.environmentId) ? [] : [machine]);
    return place ? kept : [...kept, saved];
  });
  for (const environmentId of gone) {
    tokens.delete(environmentId);
    work.forgetMachine(environmentId);
    disposeMachineData(environmentId);
    followReplaced(environmentId, paired.environmentId);
  }
  tokensChanged();
  // The reset machine no longer knows these tokens, and nothing reads the token of an unlisted machine.
  await Promise.allSettled([...gone].map(environmentId => deleteToken(environmentId, storage)));
  return { kind: 'saved' };
}
/**
 * Pages open on a replaced machine: its own pages (Machine, Monitor, History) and a Connect for it
 * follow it to the entry that replaced it; pages over its data (a chat, a note, an automation, its
 * accounts, a project, a new session) close, since the reset machine no longer holds that data.
 */
function followReplaced(from: string, to: string) {
  if (!navigationRef.isReady()) return;
  const state = navigationRef.getRootState();
  if (!state) return;
  let changed = false;
  const routes = state.routes.flatMap(route => {
    const params = route.params as Record<string, unknown> | undefined;
    if (params?.machineId === from) { changed = true; return [{ ...route, params: { ...params, machineId: to } }]; }
    if (params?.machine !== from) return [route];
    changed = true;
    return route.name === 'Pair' ? [{ ...route, params: { ...params, machine: to } }] : [];
  });
  if (changed) navigationRef.dispatch(CommonActions.reset({ ...state, routes, index: routes.length - 1 }));
}

/** Saves the name, icon and system a machine gives itself; nothing is written when they are unchanged. */
export function rememberMachine(environmentId: string, identity: { name?: string; icon?: string; system?: string }) {
  const current = savedMachines().find(machine => machine.environmentId === environmentId);
  if (!current) return;
  const name = identity.name ?? current.name, icon = identity.icon ?? current.icon, system = identity.system ?? current.system;
  if (name === current.name && icon === current.icon && system === current.system) return;
  updatePrefs(prefs => ({ machines: prefs.machines.map(machine => machine.environmentId === environmentId
    ? { ...machine, name, ...(icon === undefined ? {} : { icon }), ...(system === undefined ? {} : { system }) } : machine) }));
}

/** The folder Add a project opens at next on this machine, the one the last project was added from (root D30); a failed save keeps the old one. */
export function rememberAddFolder(environmentId: string, path: string) {
  const current = savedMachines().find(machine => machine.environmentId === environmentId);
  if (!current || current.lastAddFolder === path) return;
  updatePrefs(prefs => ({ machines: prefs.machines.map(machine => machine.environmentId === environmentId ? { ...machine, lastAddFolder: path } : machine) }));
}

function endMachine(environmentId: string, event: Omit<MachineEvent, 'at'>) {
  writeMachines(machines => machines.map(machine => machine.environmentId === environmentId
    ? { ...machine, state: 'disconnected', history: withMachineEvent(machine.history, { ...event, at: Date.now() }) } : machine));
}
/**
 * Steps 3 and 4 of a disconnect: the token goes, then the entry turns Disconnected with its event
 * and what this iPhone held in memory for the machine is dropped (root D18). A failed delete
 * leaves the entry as it was, to retry.
 */
async function finishDisconnect(environmentId: string, event: Omit<MachineEvent, 'at'>, storage: SecureStorage, expectedToken?: string) {
  if (expectedToken !== undefined) {
    if (!await credentialRepository(storage).deleteIfCurrent(environmentId, expectedToken)) return;
    const current = tokens.get(environmentId);
    if (current && current.deviceToken !== expectedToken) return;
  } else await deleteToken(environmentId, storage);
  tokens.delete(environmentId);
  tokensChanged();
  endMachine(environmentId, event);
  disposeMachineData(environmentId);
}

/** `pairing_request_ms=12000`: the pairing and ticket deadline (`packages/host/src/pairing/client.ts:16-20`), part 3 I-D4. */
const REVOKE_MS = 12_000;
async function revokeSelf(environmentId: string, deviceId: string) {
  const abort = new AbortController();
  const timer = setTimeout(() => abort.abort(), REVOKE_MS);
  try {
    await unregisterPush(host, environmentId, abort.signal);
    await host.call('auth.devices.revoke', { deviceId }, { env: environmentId, signal: abort.signal });
  }
  catch { /* A lost or refused reply doesn't stop the disconnect (root E19). */ }
  finally { clearTimeout(timer); }
}

export type DisconnectResult = { kind: 'disconnected' } | { kind: 'confirm'; work: MachineWork };
export async function disconnectMachine(environmentId: string, client: { machineWork(machine: string): MachineWork }, options: { confirmed?: boolean; storage?: SecureStorage } = {}): Promise<DisconnectResult> {
  const storage = options.storage ?? SecureStore;
  const machine = savedMachines().find(item => item.environmentId === environmentId);
  if (!machine || machine.state === 'disconnected') return { kind: 'disconnected' };
  if (machine.state === 'paired' && !options.confirmed) {
    const work = client.machineWork(environmentId);
    if (work.drafts + work.pending + work.uncertain + work.queued > 0) return { kind: 'confirm', work };
  }
  const token = tokens.get(environmentId);
  const open = !!token && machineConnection(environmentId)?.status.kind === 'open';
  if (open) revoking.add(environmentId);
  try {
    writeMachines(machines => machines.map(item => item.environmentId === environmentId ? { ...item, state: 'disconnecting' } : item));
    if (open) await revokeSelf(environmentId, token.deviceId);
  } finally {
    revoking.delete(environmentId);
    tokensChanged();
  }
  await finishDisconnect(environmentId, { event: 'disconnected', actor: 'this' }, storage);
  return { kind: 'disconnected' };
}

/**
 * A paired machine's connection ended as unpaired: a live `bye revoked` or close records
 * "Disconnected by {machine}", a refused ticket records Access ended (root E19). While this iPhone
 * disconnects the machine, the ending is its own revoke and the disconnect records it. An ending of
 * a connection that dialed with a token this iPhone has since replaced, by a pairing it started, is
 * that pairing's own and changes nothing (root D07).
 */
export async function machineUnpaired(environmentId: string, live: boolean, deviceToken?: string, storage: SecureStorage = SecureStore): Promise<void> {
  while (pairings.size) await Promise.allSettled([...pairings]);
  const current = tokens.get(environmentId);
  if (deviceToken !== undefined && current && current.deviceToken !== deviceToken) return;
  const machine = savedMachines().find(item => item.environmentId === environmentId);
  if (machine?.state !== 'paired') return;
  await finishDisconnect(environmentId, live ? { event: 'disconnected', actor: 'machine' } : { event: 'accessEnded' }, storage, deviceToken ?? current?.deviceToken);
}

/** Add a machine: Pair in `add` mode, also for a reset machine, which answers as a new environment. */
export function addMachine() {
  if (navigationRef.isReady()) navigationRef.dispatch(StackActions.push('Pair', { mode: 'add' }));
}
/** Connect pairs a disconnected machine again into its entry: Pair opens in `connect` mode with its saved address. */
export function connectMachine(environmentId: string) {
  if (navigationRef.isReady()) navigationRef.dispatch(StackActions.push('Pair', { mode: 'connect', machine: environmentId }));
}
