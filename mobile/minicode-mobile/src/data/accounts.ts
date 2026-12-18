import { useEffect, useSyncExternalStore } from 'react';
import { host } from '@minicode/host';
import { readAccounts, readUsage, subscribeAccounts, subscribeUsage, type AccountsEntries, type SignInOptions } from '@minicode/core';
import type { UsageReport } from '@minicode/protocol';
import { machineSubscribe } from '../app/hostRuntime';
import { nativeAccountBindings } from '../app/sourceRuntime';
import type { MachineKey } from './machines';

/**
 * Holds a machine's logins and their usage in the core account store until released: its
 * `accounts` topic of every provider, and each login's `usage` topic, which the machine answers
 * from the read it stored and keeps current on its own (`served-usage-v1`); the phone reads none.
 * The app holds every paired machine (`useMachineSettings`), so Accounts opens on the last logins
 * and usage at once.
 */
export function holdMachineAccounts(machine: MachineKey): () => void {
  return nativeAccountBindings().holdMachine(machine);
}

/** A machine's logins of every provider from the core account store, held while mounted. */
export function useMachineAccounts(machine: MachineKey): AccountsEntries {
  useEffect(() => holdMachineAccounts(machine), [machine]);
  return useSyncExternalStore(subscribeAccounts, () => readAccounts(machine));
}

/** The usage a machine serves, keyed by `usageSourceKey`. */
export function useMachineUsage(machine: MachineKey): Readonly<Record<string, UsageReport>> {
  return useSyncExternalStore(subscribeUsage, () => readUsage(machine));
}

export function signInOptions(machine: MachineKey, accountId?: string): SignInOptions {
  return {
    call: ((...args: Parameters<typeof host.call>) => host.call(...args)) as typeof host.call, env: machine, ...(accountId ? { accountId } : {}),
    subscribe: (params, handlers, env) => machineSubscribe('accounts.signin', params, handlers, env),
  };
}
