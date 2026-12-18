import { useEffect, useState, useSyncExternalStore } from 'react';
import { storageDismissKey, storageNotice, type StorageNotice } from '@minicode/core';
import type { BackendStatus, MachineStorage } from '@minicode/protocol';
import { useRuntime } from './runtime';

export type DiskNotice = StorageNotice & { machine: string; dismissKey?: string };
type Disk = { bootId: string; storage?: MachineStorage };

let dismissed: ReadonlySet<string> = new Set();
const dismissals = new Set<() => void>();
function subscribeDismissals(listener: () => void) { dismissals.add(listener); return () => { dismissals.delete(listener); }; }
function dismiss(key: string) {
  dismissed = new Set([...dismissed, key]);
  for (const listener of [...dismissals]) listener();
}

export function useMachineDisks(machines: readonly { machine: string; name: string }[]): { notice?: DiskNotice; dismiss(key: string): void } {
  const { machines: access } = useRuntime();
  const [disks, setDisks] = useState<ReadonlyMap<string, Disk>>(() => new Map());
  const closed = useSyncExternalStore(subscribeDismissals, () => dismissed);
  const key = machines.map(entry => entry.machine).join('\n');
  useEffect(() => {
    const subscriptions = key.split('\n').filter(Boolean).map(machine => {
      const receive = (status: BackendStatus) => setDisks(current => new Map(current).set(machine, { bootId: status.bootId, ...(status.storage ? { storage: status.storage } : {}) }));
      const forget = () => setDisks(current => { const next = new Map(current); next.delete(machine); return next; });
      return access.subscribe('backend.status', {}, { snapshot: receive, event: receive, error: forget, end: forget }, machine);
    });
    return () => { for (const subscription of subscriptions) subscription.close(); setDisks(new Map()); };
  }, [access, key]);
  const notice = machines.flatMap(({ machine, name }): DiskNotice[] => {
    const disk = disks.get(machine);
    const shown = disk && storageNotice(name, disk.storage);
    if (!disk || !shown) return [];
    const dismissKey = shown.dismissible ? storageDismissKey(machine, disk.bootId) : undefined;
    if (dismissKey && closed.has(dismissKey)) return [];
    return [{ ...shown, machine, ...(dismissKey ? { dismissKey } : {}) }];
  })[0];
  return { ...(notice ? { notice } : {}), dismiss };
}
