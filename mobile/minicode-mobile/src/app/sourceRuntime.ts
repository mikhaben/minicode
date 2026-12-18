import type { FetchLike } from '@minicode/host/pairing';
import { createAccountBindings, type AccountBindings } from '@minicode/client';
import { forgetAccounts } from '@minicode/core';
import { machineAccess } from '../data/clientRuntime';

export const pairingFetch: FetchLike = (url, init) => globalThis.fetch(url, init);
let accounts: AccountBindings | undefined;
export function nativeAccountBindings() {
  return accounts ??= createAccountBindings(machineAccess, env => env);
}
export function forgetNativeAccounts(machine?: string) {
  if (machine !== undefined) { if (accounts) accounts.forgetMachine(machine); else forgetAccounts(machine); }
  else { accounts?.dispose(); accounts = undefined; }
}
