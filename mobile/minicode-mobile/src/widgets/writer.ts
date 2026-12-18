import { AppState } from 'react-native';
import { ExtensionStorage } from '@bacons/apple-targets';
import { readAccounts, readBackendSetting, readUsage, subscribeAccounts, subscribeBackendSetting, subscribeUsage } from '@minicode/core';
import { deriveTheme } from '@minicode/theme';
import { currentClock } from '@minicode/ui-native';
import { machineConnection, onMachineConnections } from '../app/hostRuntime';
import { holdMachineAccounts } from '../data/accounts';
import { savedMachines, type SavedMachine } from '../data/machineList';
import { machineState, UNREACHABLE, type MachineKey } from '../data/machines';
import { prefsSnapshot, subscribePrefs } from '../data/prefs';
import { getSessionIndex, holdSessionIndex, watchSessionIndex } from '../data/sessionIndex';
import { holdMachineSettings } from '../data/settings';
import { buildWidgetSnapshot, type SnapshotMachine } from './snapshot';

export const WIDGET_APP_GROUP = 'group.com.mikeben.minicode';
/** Coalesces a burst of index, usage and connection changes into one write (widgets plan, task 2.3). */
const WRITE_DELAY_MS = 500;

type Held = { release: () => void; stopIndex: () => void; stopWatch: () => void; stopLabels: () => void };

/** The running writer, as a background refresh drives it. */
export type WidgetWriter = {
  /** Each paired machine's open connection, as its `welcome`, which every new connection replaces. */
  connections(): ReadonlyMap<MachineKey, object>;
  /**
   * Every paired machine reads as it is now: it is unreachable, or open on a connection other than
   * the one `before` holds for it and its index arrived on that connection.
   */
  settled(before: ReadonlyMap<MachineKey, object>): boolean;
  /** Calls `listener` after each change the snapshot follows; returns the stop. */
  subscribe(listener: () => void): () => void;
  /** Writes the snapshot now, unless it is unchanged or a reachable machine hasn't loaded. */
  write(): void;
};
let running: WidgetWriter | undefined;
/** The writer `startWidgetSnapshots` started, until its stop. */
export function widgetWriter(): WidgetWriter | undefined { return running; }

/**
 * Keeps the widgets' snapshot in the App Group current while the app runs: every paired machine's
 * session index held and followed, its logins and usage, and its reachability; a change writes
 * within half a second, leaving for the background writes at once, and an unchanged snapshot is
 * not written again. Every starter shares one writer, and the last one's stop releases every hold.
 */
export function startWidgetSnapshots(): () => void {
  if (shared) shared.users++;
  else shared = { stop: startWriter(), users: 1 };
  let released = false;
  return () => {
    if (released || !shared) return;
    released = true;
    if (--shared.users > 0) return;
    shared.stop();
    shared = undefined;
  };
}
/** One writer for every starter: the root and a background launch that started before it. */
let shared: { stop: () => void; users: number } | undefined;

function startWriter(): () => void {
  const storage = new ExtensionStorage(WIDGET_APP_GROUP);
  const held = new Map<MachineKey, Held>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** The last written snapshot without its time, so a write that changes nothing else is skipped. */
  let last: string | undefined;
  let warned = false;

  const paired = () => savedMachines().filter(machine => machine.state === 'paired');
  const changes = new Set<() => void>();
  const schedule = () => {
    if (timer === undefined) timer = setTimeout(write, WRITE_DELAY_MS);
    for (const listener of [...changes]) listener();
  };
  const follow = (machine: MachineKey): Held => {
    const holds = [holdSessionIndex(machine), holdMachineAccounts(machine), holdMachineSettings(machine)];
    const release = () => { for (const hold of holds) hold(); };
    const entry: Held = { release, stopIndex: getSessionIndex(machine).subscribe(schedule), stopWatch: () => {}, stopLabels: subscribeBackendSetting('accounts.labels', schedule, machine) };
    entry.stopWatch = watchSessionIndex(machine, () => { entry.stopIndex(); entry.stopIndex = getSessionIndex(machine).subscribe(schedule); schedule(); });
    return entry;
  };
  const sync = () => {
    const ids = new Set(paired().map(machine => machine.environmentId));
    for (const [machine, entry] of held) if (!ids.has(machine)) { stop(entry); held.delete(machine); }
    for (const machine of ids) if (!held.has(machine)) held.set(machine, follow(machine));
    schedule();
  };

  function write() {
    timer = undefined;
    const machines = paired().map(snapshotMachine);
    if (machines.some(machine => !machine)) return;
    const snapshot = buildWidgetSnapshot({ now: Date.now(), clock: currentClock(), working: deriveTheme(prefsSnapshot().prefs.appearance).working, machines: machines as SnapshotMachine[] });
    const content = JSON.stringify({ ...snapshot, writtenAt: 0 });
    if (content === last) return;
    try {
      storage.set('snapshot', JSON.stringify(snapshot));
      ExtensionStorage.reloadWidget();
      last = content;
    } catch (error) {
      if (!warned) console.warn('Widget snapshot not saved', error);
      warned = true;
    }
  }

  const stops = [subscribePrefs(sync), onMachineConnections(schedule), subscribeAccounts(schedule), subscribeUsage(schedule)];
  const appState = AppState.addEventListener('change', next => { if (next === 'background') { if (timer !== undefined) clearTimeout(timer); write(); } });
  sync();
  const writer: WidgetWriter = {
    connections: () => {
      const open = new Map<MachineKey, object>();
      for (const machine of paired()) {
        const status = machineConnection(machine.environmentId)?.status;
        if (status?.kind === 'open') open.set(machine.environmentId, status.welcome);
      }
      return open;
    },
    settled: before => paired().every(machine => {
      const id = machine.environmentId;
      const connection = machineConnection(id);
      if (UNREACHABLE.has(machineState(machine, connection).kind)) return true;
      const status = connection?.status;
      return status?.kind === 'open' && status.welcome !== before.get(id) && getSessionIndex(id).isLive();
    }),
    subscribe: listener => { changes.add(listener); return () => { changes.delete(listener); }; },
    write: () => { if (timer !== undefined) clearTimeout(timer); write(); },
  };
  running = writer;
  return () => {
    if (running === writer) running = undefined;
    changes.clear();
    if (timer !== undefined) clearTimeout(timer);
    appState.remove();
    for (const stopListening of stops) stopListening();
    for (const entry of held.values()) stop(entry);
    held.clear();
  };
}

function stop(entry: Held) { entry.stopIndex(); entry.stopWatch(); entry.stopLabels(); entry.release(); }

/** A machine as the snapshot reads it; undefined while its reachable index has not loaded yet, so no write shows it empty. */
function snapshotMachine(saved: SavedMachine): SnapshotMachine | undefined {
  const id = saved.environmentId;
  const state = machineState(saved, machineConnection(id));
  const offline = UNREACHABLE.has(state.kind);
  const index = getSessionIndex(id);
  const status = index.getStatus();
  if (!offline && !status.loaded && !status.error) return undefined;
  return {
    id, name: saved.name, offline,
    rows: index.getFlatRows(), projects: index.getProjects(),
    accounts: readAccounts(id), usage: readUsage(id), labels: readBackendSetting('accounts.labels', id),
  };
}
