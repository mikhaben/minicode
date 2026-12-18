import { useCallback, useEffect, useState, useSyncExternalStore } from 'react';
import { listAutomationRuns, readAutomationDestination, watchAutomations, type Automation, type AutomationDestination, type AutomationRun } from '@minicode/core';
import { machineStatus, machineSubscribe, onMachineStatus } from '../../app/hostRuntime';
import { failureText, reasonText } from '../../app/failure';
import { retained, type LoadState } from '../../app/types';
import type { MachineKey } from '../../data/machines';


/** A machine's automations; `loaded` turns true with the first list and stays while it reconnects (D53). */
export type AutomationsState = { rows: readonly Automation[]; loaded: boolean; error?: string };
const EMPTY: AutomationsState = { rows: [], loaded: false };

type Feed = { state: AutomationsState; listeners: Set<() => void>; stop?: () => void };
const feeds = new Map<MachineKey, Feed>();
function emit(feed: Feed, next: AutomationsState) { feed.state = next; for (const listener of [...feed.listeners]) listener(); }
function open(machine: MachineKey, feed: Feed) {
  feed.stop = watchAutomations(rows => emit(feed, { rows, loaded: true }), (error, reason) => emit(feed, { ...feed.state, error: reason ? `Automations unavailable: ${reasonText(reason)}` : error }), machine, machineSubscribe);
}

/**
 * One `automations` subscription per machine (the methods are local to it, D81), shared by Home's
 * header and the automation pages while any of them shows that machine.
 */
function subscribe(machine: MachineKey, listener: () => void): () => void {
  let feed = feeds.get(machine);
  if (!feed) { feed = { state: EMPTY, listeners: new Set() }; feeds.set(machine, feed); open(machine, feed); }
  const held = feed;
  held.listeners.add(listener);
  return () => {
    held.listeners.delete(listener);
    if (held.listeners.size) return;
    held.stop?.();
    if (feeds.get(machine) === held) feeds.delete(machine);
  };
}
const read = (machine: MachineKey) => feeds.get(machine)?.state ?? EMPTY;

export function useAutomations(machine: MachineKey): AutomationsState {
  return useSyncExternalStore(useCallback(listener => subscribe(machine, listener), [machine]), () => read(machine));
}
/** A saved definition is authoritative even before its topic update arrives. */
export function acceptAutomation(machine: MachineKey, automation: Automation) {
  const feed = feeds.get(machine);
  if (!feed) return;
  const found = feed.state.rows.some(row => row.id === automation.id);
  emit(feed, { ...feed.state, loaded: true, rows: found ? feed.state.rows.map(row => row.id === automation.id ? automation : row) : [...feed.state.rows, automation] });
}
/** True when any automation's latest run failed on the machine: the red dot on Home's Automations button (D81). */
export function useAutomationFailed(machine: MachineKey): boolean {
  return useSyncExternalStore(useCallback(listener => subscribe(machine, listener), [machine]), () => read(machine).rows.some(row => row.lastRunStatus === 'failed'));
}
/** Opens a machine's list again after it ended; the rows it had stay meanwhile. */
export function retryAutomations(machine: MachineKey) {
  const feed = feeds.get(machine);
  if (!feed) return;
  feed.stop?.();
  emit(feed, { ...feed.state, error: undefined });
  open(machine, feed);
}

/**
 * All unfinished runs and the newest 100 finished runs of one automation on its machine. Read
 * again when the automation's latest run changes (`stamp`), when the machine returns to open (D29),
 * and on Retry; the previous runs stay visible meanwhile (D53).
 */
/** Where an automation's runs go, read again when its target changes. */
export function useAutomationDestination(machine: MachineKey, targetSessionId: string | undefined): AutomationDestination {
  const [destination, setDestination] = useState<AutomationDestination>({ kind: 'loading' });
  useEffect(() => readAutomationDestination(targetSessionId, setDestination, machine, machineSubscribe), [machine, targetSessionId]);
  return destination;
}

export function useAutomationRuns(machine: MachineKey, id: string, stamp: string): { state: LoadState<AutomationRun[]>; reload: () => void } {
  const [value, setValue] = useState<LoadState<AutomationRun[]>>({ kind: 'loading' });
  const [round, setRound] = useState(0);
  const [opened, setOpened] = useState(0);
  useEffect(() => onMachineStatus(machine, status => { if (status.kind === 'open') setOpened(count => count + 1); }), [machine]);
  useEffect(() => {
    if (machineStatus(machine).kind !== 'open') return;
    const abort = new AbortController();
    listAutomationRuns(id, { signal: abort.signal, env: machine }).then(
      runs => { if (!abort.signal.aborted) setValue({ kind: 'ready', data: runs }); },
      error => { if (!abort.signal.aborted) setValue(previous => ({ kind: 'error', message: failureText(error), previous: retained(previous) })); },
    );
    return () => abort.abort();
  }, [machine, id, stamp, round, opened]);
  return { state: value, reload: () => setRound(count => count + 1) };
}
