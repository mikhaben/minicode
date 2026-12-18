import { harnessAccess, type AccessMode } from '@minicode/core';
import { useMachineHarness, type MachineKey } from './machines';

export function useHarnessAccess(machine: MachineKey, harness: string | undefined, mode: string) {
  return harnessAccess(mode, useMachineHarness(machine, harness));
}

export function picksAppliedFallback(picked: AccessMode, current: string, access: ReturnType<typeof harnessAccess>): boolean {
  return picked === access.shown && current !== access.shown;
}
