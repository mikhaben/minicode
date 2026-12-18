import { useCallback, useEffect, useSyncExternalStore } from 'react';
import {
  attachBackendSettings, onBackendSettingsError, readBackendSetting, saveBackendSetting, subscribeBackendSetting,
  type SettingChange, type SettingKey, type SettingValues,
} from '@minicode/core';
import { cachedMachineSubscribe } from './clientRuntime';
import { errorMessage } from '../app/types';
import { holdMachineAccounts } from './accounts';
import type { MachineKey } from './machines';
import { toast } from '../ui/Toast';


// Each machine's settings live in core's per-machine store (part 2 F1.2), dropped when the machine
// is disconnected (`disposeMachineData`). The app attaches every paired machine, and screens that
// show one attach it while they are mounted: the first opens that machine's `settings` topic, whose
// snapshot carries every key, and the last closes it. The router's queue mode keeps the topic
// across drops and resumes it (root D20).
const users = new Map<MachineKey, { count: number; detach: () => void }>();
let stopErrors: (() => void) | undefined;
/** Keeps machine `machine`'s settings topic open until the returned release. */
export function holdMachineSettings(machine: MachineKey): () => void { return attach(machine); }
function attach(machine: MachineKey): () => void {
  const held = users.get(machine);
  if (held) held.count++;
  else {
    users.set(machine, { count: 1, detach: attachBackendSettings(machine, cachedMachineSubscribe) });
    stopErrors ??= onBackendSettingsError(error => toast({ text: `Couldn't save the setting: ${errorMessage(error)}` }));
  }
  return () => {
    const entry = users.get(machine)!;
    if (--entry.count > 0) return;
    entry.detach();
    users.delete(machine);
    if (!users.size) { stopErrors?.(); stopErrors = undefined; }
  };
}

/**
 * Keeps every paired machine's settings and logins attached while the app runs, so a new session
 * opens on the machine's own model and effort instead of the defaults it shows until the settings
 * arrive, and Accounts opens on the machine's logins and their last usage (`holdMachineAccounts`).
 */
export function useMachineSettings(machines: readonly MachineKey[]) {
  const key = machines.join('\n');
  useEffect(() => {
    const detach = key ? key.split('\n').flatMap(machine => [attach(machine), holdMachineAccounts(machine)]) : [];
    return () => { for (const stop of detach) stop(); };
  }, [key]);
}

/** A machine's setting and the call that saves it there: the new value shows at once and saves in order. */
export function useBackendSetting<K extends SettingKey>(key: K, machine: MachineKey): [SettingValues[K], (value: SettingValues[K]) => void] {
  useEffect(() => attach(machine), [machine]);
  const value = useSyncExternalStore(
    useCallback((listener: () => void) => subscribeBackendSetting(key, listener, machine), [key, machine]),
    () => readBackendSetting(key, machine),
  );
  const save = useCallback((next: SettingValues[K]) => saveBackendSetting({ key, value: next } as SettingChange, machine), [key, machine]);
  return [value, save];
}
