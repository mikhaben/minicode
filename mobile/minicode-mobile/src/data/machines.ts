import { useMemo, useRef, useSyncExternalStore } from 'react';
import { valueKey } from '@minicode/client';
import type { Subscription } from '@minicode/host';
import { daemonState, displayName, quietDial, rowDaemonState, shownDaemonState, initialMachine, rememberHarnessTitles, subscribeAccounts, trouble, type ConnectionState, type Environment, type MachineConnection } from '@minicode/core';
import type { BackendDescription, BackendStatus, HarnessInfo, MachineStorage } from '@minicode/protocol';
import { machineConnection, machineStatus, machineSubscribe, onMachineConnections } from '../app/hostRuntime';
import { machineAccess, machineCaches } from './clientRuntime';
import { rememberMachine, savedMachines, useSavedMachines, type SavedMachine } from './machineList';
import { subscribePrefs } from './prefs';

/** The key a machine's stores, caches and routes use: its environment id (part 3 I-D1). */
export type MachineKey = string;

/** A saved machine's state: Disconnected unless it is paired; a paired one whose token is still loading is connecting. */
export function machineState(saved: SavedMachine, connection: MachineConnection | undefined): ConnectionState {
  if (saved.state !== 'paired') return { kind: 'disconnected' };
  return connection ? daemonState(connection, { address: saved.baseUrl }) : { kind: 'connecting' };
}
export function shownMachineState(saved: SavedMachine, connection: MachineConnection | undefined): ConnectionState {
  if (saved.state !== 'paired') return { kind: 'disconnected' };
  return connection ? shownDaemonState(connection, { address: saved.baseUrl }) : { kind: 'connecting' };
}
export function rowMachineState(saved: SavedMachine, connection: MachineConnection | undefined): ConnectionState | undefined {
  if (saved.state !== 'paired') return { kind: 'disconnected' };
  return connection && rowDaemonState(connection, { address: saved.baseUrl });
}
const ENVIRONMENT_STATE: Record<ConnectionState['kind'], Environment['state']> = {
  connected: 'connected', connecting: 'connecting', offline: 'offline', disconnected: 'disconnected', unpaired: 'disconnected', reset: 'problem',
  'needs-sign-in': 'problem', 'sign-in-refused': 'problem',
};
/** "macOS · arm64" from a daemon's description. */
export function systemLabel(platform: string, arch: string): string {
  const os = platform === 'darwin' ? 'macOS' : platform === 'linux' ? 'Linux' : platform;
  const cpu = arch === 'aarch64' ? 'arm64' : arch === 'x86_64' ? 'x64' : arch;
  return `${os} · ${cpu}`;
}

/** The machine's own name and icon, set on the machine and read from `backend.describe` and `backend.status`. */
type Identity = { name?: string; icon?: string };
/** `identity` is the latest `backend.status`, newer than the description once it has arrived. */
type Details = { description?: BackendDescription; descriptionSavedAt?: number; identity?: Identity; startedAt?: number; disk?: MachineDisk; describedFor?: object; status?: Subscription };
export type MachineDisk = { bootId: string; storage?: MachineStorage };
function identityOf(source: { name?: string | null; icon?: string | null }): Identity {
  return { ...(source.name ? { name: source.name } : {}), ...(source.icon ? { icon: source.icon } : {}) };
}
/** What the machine says about itself: its status, else its description, the newer of the two. */
function identityIn(detail: Details | undefined): Identity {
  return detail?.identity ?? (detail?.description ? identityOf(detail.description) : {});
}
const details = new Map<string, Details>();
const listeners = new Set<() => void>();
let snapshot: readonly Environment[] = [];
let stopWatching: (() => void) | undefined;

function environmentOf(saved: SavedMachine): Environment {
  const connection = machineConnection(saved.environmentId);
  const state = machineState(saved, connection);
  const detail = saved.state === 'paired' ? details.get(saved.environmentId) : undefined;
  const identityName = identityIn(detail).name;
  return {
    environmentId: saved.environmentId, name: saved.name, via: 'paired', online: state.kind === 'connected', state: ENVIRONMENT_STATE[state.kind],
    // The name it last gave itself this run, which the saved name follows, so offline too.
    ...(identityName ? { identityName } : {}),
    ...(detail?.description ? { hostName: detail.description.hostName } : {}),
    ...(saved.icon ? { icon: saved.icon } : {}),
    // A login that needs the user, as the core account store last read it (root D19).
    ...(state.kind === 'connected' && trouble(saved.environmentId) ? { trouble: true } : {}),
  };
}
/**
 * The saved name, icon and system follow what the machine says, so they are right while it is
 * offline. Without a name of its own a machine is its host name, never the address it was paired at.
 */
function remember(environmentId: string) {
  const detail = details.get(environmentId);
  const identity = identityIn(detail);
  const name = identity.name ?? detail?.description?.hostName;
  const icon = identity.icon;
  const system = detail?.description ? systemLabel(detail.description.platform, detail.description.arch) : undefined;
  if (name !== undefined || icon !== undefined || system !== undefined) rememberMachine(environmentId, { name, icon, system });
}
function describe(environmentId: string, detail: Details) {
  const welcome = detail.describedFor;
  machineAccess.callCached('backend.describe', {}, environmentId, () => {}).then(description => {
    if (details.get(environmentId) !== detail || welcome !== detail.describedFor) return;
    rememberHarnessTitles(description.harnesses ?? []);
    detail.description = description;
    detail.descriptionSavedAt = undefined;
    const previous = snapshot;
    remember(environmentId);
    refresh();
    if (previous === snapshot) for (const listener of [...listeners]) listener();
  }, () => {});
}
/** One `backend.status` subscription per paired machine, and one `backend.describe` each time its connection opens. */
function sync() {
  const paired = new Set(savedMachines().filter(machine => machine.state === 'paired').map(machine => machine.environmentId));
  for (const [environmentId, detail] of details) if (!paired.has(environmentId)) { detail.status?.close(); details.delete(environmentId); }
  for (const environmentId of paired) {
    let detail = details.get(environmentId);
    const connection = machineConnection(environmentId);
    if (!detail) {
      if (!connection) continue;
      const saved = machineCaches.values.read<BackendDescription>(environmentId, valueKey('backend.describe', {}));
      const created: Details = saved ? { description: saved.value, descriptionSavedAt: saved.savedAt } : {};
      const receive = (status: BackendStatus) => {
        created.identity = identityOf(status);
        const restarted = created.startedAt !== status.startedAt;
        created.startedAt = status.startedAt;
        const disk: MachineDisk = { bootId: status.bootId, ...(status.storage ? { storage: status.storage } : {}) };
        const diskChanged = JSON.stringify(disk) !== JSON.stringify(created.disk);
        created.disk = disk;
        remember(environmentId);
        refresh();
        // The start time isn't part of the environment row, so `refresh` can't tell it changed.
        if (restarted || diskChanged) for (const listener of [...listeners]) listener();
      };
      // Opened while the machine may still be connecting; `machineSubscribe` reopens it once the machine is open.
      created.status = machineSubscribe('backend.status', {}, { snapshot: receive, event: receive }, environmentId);
      details.set(environmentId, created);
      detail = created;
    }
    const status = connection?.status;
    if (status?.kind === 'open' && detail.describedFor !== status.welcome) {
      detail.describedFor = status.welcome;
      describe(environmentId, detail);
    }
  }
  refresh();
}
function refresh() {
  const next = savedMachines().map(environmentOf);
  if (next.length === snapshot.length && next.every((environment, index) => JSON.stringify(environment) === JSON.stringify(snapshot[index]))) return;
  snapshot = next;
  for (const listener of [...listeners]) listener();
}
function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (!stopWatching) {
    const prefs = subscribePrefs(sync), connections = onMachineConnections(sync), accounts = subscribeAccounts(refresh);
    stopWatching = () => { prefs(); connections(); accounts(); for (const detail of details.values()) detail.status?.close(); details.clear(); };
    sync();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size) return;
    stopWatching?.(); stopWatching = undefined;
  };
}
function current(): readonly Environment[] { return snapshot; }

/**
 * This iPhone's machines in the order they were added (root D21): each saved machine with its
 * live state, its host name from `backend.describe`, and the name it last gave
 * itself; after a restart, offline, it keeps the name and icon saved from the last connection.
 */
export function useMachines(): readonly Environment[] {
  return useSyncExternalStore(subscribe, current);
}
let recent: MachineKey | undefined;
const recentListeners = new Set<() => void>();
export function machineSystem(saved: SavedMachine): string | undefined {
  const description = details.get(saved.environmentId)?.description;
  return description ? systemLabel(description.platform, description.arch) : saved.system;
}
export function machineDisk(machine: MachineKey): MachineDisk | undefined {
  return details.get(machine)?.disk;
}
export const subscribeMachines = subscribe;
/** When the machine's daemon started, from its live `backend.status`; undefined until it answered. */
export function useMachineStartedAt(machine: MachineKey): number | undefined {
  return useSyncExternalStore(subscribe, () => details.get(machine)?.startedAt);
}
export function useMachineHarness(machine: MachineKey, harness: string | undefined): HarnessInfo | undefined {
  return useSyncExternalStore(subscribe, () => harness === undefined ? undefined : details.get(machine)?.description?.harnesses?.find(item => item.id === harness));
}
export function useMachinePlatform(machine: MachineKey): string | undefined {
  return useSyncExternalStore(subscribe, () => details.get(machine)?.description?.platform);
}
/** The machine's home folder from its last description, where machine-wide settings such as MCP are read. */
export function machineHome(machine: MachineKey): string | undefined {
  return details.get(machine)?.description?.homeDir;
}
/** Records the machine of the session the user just opened, the machine a page without its own picks. */
export function noteRecentMachine(machine: MachineKey) {
  if (recent === machine) return;
  recent = machine;
  for (const listener of [...recentListeners]) listener();
}
function subscribeRecent(listener: () => void) { recentListeners.add(listener); return () => { recentListeners.delete(listener); }; }
/**
 * The machine the picker rules start on (root D19, E04): core `initialMachine` with the machine of
 * the most recently opened session, which it takes while that is connected, else a connected one;
 * else the first saved one. Pages seed their picker with it; Home's add-project step and New
 * session button, and Appearance's sample chat, read it as is.
 */
export function useInitialMachine(): MachineKey | undefined {
  const machines = useMachines();
  const preferred = useSyncExternalStore(subscribeRecent, () => recent);
  return (initialMachine(machines, preferred) ?? machines[0])?.environmentId;
}
/** A machine's connection, or undefined for a machine without one. */
export function useConnection(environmentId: string): MachineConnection | undefined {
  return useSyncExternalStore(onMachineConnections, () => machineConnection(environmentId));
}

export function useMachineOpen(environmentId: string): boolean {
  return useSyncExternalStore(onMachineConnections, () => machineStatus(environmentId).kind === 'open');
}

export function useMachineReconnecting(environmentId: string): boolean {
  return useSyncExternalStore(onMachineConnections, () => {
    const connection = machineConnection(environmentId);
    return connection?.status.kind === 'reconnecting' && !quietDial(connection);
  });
}

/** A saved machine's name as it calls itself and its state, as banners and the machine page show them. */
export function useMachineState(machine: MachineKey): { name: string; state: ConnectionState; row: ConnectionState | undefined } | undefined {
  const saved = useSavedMachines().find(item => item.environmentId === machine);
  const connection = useConnection(machine);
  const environment = useMachines().find(item => item.environmentId === machine);
  if (!saved) return undefined;
  return { name: environment ? displayName(environment) : saved.name, state: machineState(saved, connection), row: rowMachineState(saved, connection) };
}
export function useMachineStates(machines: readonly MachineKey[]): { machine: MachineKey; name: string; state: ConnectionState }[] {
  const saved = useSavedMachines();
  const environments = useMachines();
  const last = useRef<readonly (MachineConnection | undefined)[]>([]);
  const connections = useSyncExternalStore(onMachineConnections, () => {
    const next = machines.map(machineConnection);
    if (next.length !== last.current.length || next.some((connection, index) => connection !== last.current[index])) last.current = next;
    return last.current;
  });
  return useMemo(() => machines.flatMap((machine, index) => {
    const entry = saved.find(item => item.environmentId === machine);
    if (!entry) return [];
    const environment = environments.find(item => item.environmentId === machine);
    return [{ machine, name: environment ? displayName(environment) : entry.name, state: shownMachineState(entry, connections[index]) }];
  }), [machines, saved, environments, connections]);
}

/** What this phone calls itself in banners: "Atlas unpaired this iPhone." */
export const DEVICE_WORD = 'iPhone';
/** The states in which a machine answers nothing until something changes: no list, no folders, no new session. */
export const UNREACHABLE: ReadonlySet<ConnectionState['kind']> = new Set(['disconnected', 'offline', 'unpaired', 'reset']);
/**
 * Whether Home and its pickers list a machine's rows and projects. Unreachable is offline,
 * disconnected or failed (root): a paired machine that is connected, connecting or reconnecting
 * keeps them, so a network blip never flickers the feed; one whose connection failed, or that has
 * none, loses them. Callers re-render on `useMachines`, which follows every status change.
 */
export function listsRows(machine: MachineKey): boolean { return machineStatus(machine).kind !== 'failed'; }
/** The machines among `machines` that list their rows (`listsRows`), followed through every connection change. */
export function useListingMachines(machines: readonly MachineKey[]): readonly MachineKey[] {
  const key = useSyncExternalStore(onMachineConnections, () => machines.filter(listsRows).join('\n'));
  return useMemo(() => key ? key.split('\n') : [], [key]);
}
/** Why Add a project does nothing on an unreachable machine. */
export const unreachableAddText = (name: string) => `Connect to ${name} to add its folders`;
