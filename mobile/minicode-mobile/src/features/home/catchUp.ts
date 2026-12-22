import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { AppState } from 'react-native';
import { host } from '@minicode/host';
import type { SessionRowStatus } from '@minicode/core';
import { machineStatus, onMachineStatus } from '../../app/hostRuntime';
import type { MachineKey } from '../../data/machines';
import { homeRowStatus, type SessionIndex } from '../../data/sessionIndex';
import { clockState } from '../../motion/clock';


export const WASH_MS = 2_600;
export const WASH_REDUCED_MS = 3_200;

export type RowWash = { status: SessionRowStatus; landing: number };
type Statuses = ReadonlyMap<string, SessionRowStatus>;
type CatchUpState =
  | { kind: 'waiting'; round: number; before: Statuses; answered: ReadonlySet<MachineKey> }
  | { kind: 'landed'; round: number; washes: ReadonlyMap<string, RowWash> };

const NO_MACHINES: ReadonlySet<MachineKey> = new Set();
const NO_WASHES: ReadonlyMap<string, RowWash> = new Map();
let washes = NO_WASHES;
let washTimer: ReturnType<typeof setTimeout> | undefined;
const washListeners = new Set<() => void>();

function showWashes(next: ReadonlyMap<string, RowWash>) {
  clearTimeout(washTimer);
  washTimer = next.size ? setTimeout(() => showWashes(NO_WASHES), clockState().reduceMotion ? WASH_REDUCED_MS : WASH_MS) : undefined;
  if (next === washes) return;
  washes = next;
  for (const listener of [...washListeners]) listener();
}
function subscribeWashes(listener: () => void) {
  washListeners.add(listener);
  return () => { washListeners.delete(listener); };
}
export function useRowWash(key: string): RowWash | undefined {
  return useSyncExternalStore(subscribeWashes, () => washes.get(key));
}

function statusesOf(indexes: readonly SessionIndex[]): Statuses {
  return new Map(indexes.flatMap(index => index.getRowItems(false)).map(row => [row.key, homeRowStatus(row)]));
}
function changedRows(before: Statuses, after: Statuses, landing: number): ReadonlyMap<string, RowWash> {
  const changed = new Map<string, RowWash>();
  for (const [key, status] of after) {
    const was = before.get(key);
    if (was !== undefined && was !== status && status !== 'idle') changed.set(key, { status, landing });
  }
  return changed.size ? changed : NO_WASHES;
}

export function useCatchUpWash(indexes: readonly SessionIndex[], scoped: readonly SessionIndex[]): boolean {
  const [state, setState] = useState<CatchUpState>(() => ({ kind: 'waiting', round: 1, before: statusesOf(indexes), answered: NO_MACHINES }));
  const latest = useRef(indexes);
  useLayoutEffect(() => { latest.current = indexes; });
  const list = indexes.map(index => index.machineKey).join('\n');

  useEffect(() => {
    const begin = (dropped?: MachineKey) => setState(current => {
      if (current.kind !== 'waiting') return { kind: 'waiting', round: current.round + 1, before: statusesOf(latest.current), answered: NO_MACHINES };
      const answered = dropped === undefined ? NO_MACHINES : new Set([...current.answered].filter(machine => machine !== dropped));
      return answered.size === current.answered.size ? current : { ...current, round: current.round + 1, answered };
    });
    let away = false;
    const appState = AppState.addEventListener('change', next => {
      if (next === 'background') away = true;
      else if (next === 'active' && away) { away = false; begin(); }
    });
    const drops = (list ? list.split('\n') : []).map(machine => onMachineStatus(machine, status => { if (status.kind !== 'open') begin(machine); }));
    return () => { appState.remove(); for (const stop of drops) stop(); };
  }, [list]);

  const waitingRound = state.kind === 'waiting' ? state.round : undefined;
  useEffect(() => {
    if (waitingRound === undefined) return;
    const abort = new AbortController();
    const answer = (machine: MachineKey) => setState(current => current.kind === 'waiting' && current.round === waitingRound && !current.answered.has(machine)
      ? { ...current, answered: new Set(current.answered).add(machine) } : current);
    const ping = (machine: MachineKey) => {
      if (machineStatus(machine).kind !== 'open') return;
      host.call('backend.ping', {}, { env: machine, signal: abort.signal }).then(() => { if (!abort.signal.aborted) answer(machine); }, () => {});
    };
    const machines = list ? list.split('\n') : [];
    for (const machine of machines) ping(machine);
    const opens = machines.map(machine => onMachineStatus(machine, status => { if (status.kind === 'open') ping(machine); }));
    return () => { abort.abort(); for (const stop of opens) stop(); };
  }, [waitingRound, list]);

  const ready = state.kind === 'waiting' && scoped.length > 0 && scoped.every(index => state.answered.has(index.machineKey) && index.isLive());
  if (ready) setState({ kind: 'landed', round: state.round, washes: changedRows(state.before, statusesOf(indexes), state.round) });

  const landedWashes = state.kind === 'landed' ? state.washes : undefined;
  useEffect(() => { if (landedWashes) showWashes(landedWashes); }, [landedWashes]);
  useEffect(() => () => showWashes(NO_WASHES), []);
  return state.kind === 'waiting' && !ready;
}
