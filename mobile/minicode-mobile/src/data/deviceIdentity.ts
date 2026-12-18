import { useSyncExternalStore } from 'react';
import { host } from '@minicode/host';
import type { PairedHost } from '@minicode/host/pairing';
import { deviceNameProblem, type MachineIconName } from '@minicode/core';
import { machineStatus } from '../app/hostRuntime';
import { errorMessage } from '../app/types';
import { machineCredentials, savedMachines } from './machineList';
import { prefsSnapshot, subscribePrefs, updatePrefs, type DeviceIdentity } from './prefs';

/** `pairing_request_ms=12000`, the pairing and ticket deadline (`packages/host/src/pairing/client.ts:16-20`), as a disconnect's revoke uses it. */
const UPDATE_MS = 12_000;

export function deviceIdentity(): DeviceIdentity { return prefsSnapshot().prefs.device; }
export function useDeviceIdentity(): DeviceIdentity { return useSyncExternalStore(subscribePrefs, deviceIdentity); }

/** A paired machine that kept this iPhone's old name or icon, and why. */
export type MachineFailure = { environmentId: string; name: string; message: string };
export type IdentityChange = { name: string } | { icon: MachineIconName };

/** Sets this iPhone's device record on `machine`; answers why it failed, or undefined. */
async function update(machine: PairedHost, change: IdentityChange): Promise<string | undefined> {
  const abort = new AbortController();
  const timer = setTimeout(() => abort.abort(), UPDATE_MS);
  try {
    await host.call('auth.devices.update', { deviceId: machine.deviceId, ...change }, { env: machine.environmentId, signal: abort.signal });
    return undefined;
  } catch (error) {
    return abort.signal.aborted ? "didn't answer" : errorMessage(error);
  } finally { clearTimeout(timer); }
}

/**
 * Saves this iPhone's name or icon on the phone, then on every paired machine that is connected,
 * each under its own device id, at once. A machine that isn't connected, or refuses or doesn't
 * answer in time, keeps the old one until the next change and comes back as a failure; it never
 * holds back the others. A name the backend would refuse, or a failed save on the phone, throws
 * before any machine is asked.
 */
export async function saveDeviceIdentity(change: IdentityChange): Promise<MachineFailure[]> {
  let saved = change;
  if ('name' in change) {
    const problem = deviceNameProblem(change.name);
    if (problem) throw new Error(problem);
    saved = { name: change.name.trim() };
  }
  if (!updatePrefs(prefs => ({ device: { ...prefs.device, ...saved, updatedAt: Date.now() } }))) throw new Error(prefsSnapshot().error ?? "Couldn't save settings");
  const names = new Map(savedMachines().map(machine => [machine.environmentId, machine.name]));
  const results = await Promise.all(machineCredentials().map(async (machine): Promise<MachineFailure | undefined> => {
    const name = names.get(machine.environmentId) ?? machine.name;
    const message = machineStatus(machine.environmentId).kind === 'open' ? await update(machine, saved) : 'offline';
    return message === undefined ? undefined : { environmentId: machine.environmentId, name, message };
  }));
  return results.filter(result => result !== undefined);
}
