import { useEffect, useSyncExternalStore } from 'react';
import { createCachedModelCatalogs } from '@minicode/client';
import { host } from '@minicode/host';
import { HARNESSES, type HarnessId, type ModelCatalogState } from '@minicode/core';
import type { HostModelCatalog, HostProject } from '@minicode/protocol';
import type { LoadState } from '../app/types';
import { machineStatus, machineSubscribe, onMachineStatus, reconnectMachine } from '../app/hostRuntime';
import { machineAccess, machineCaches } from './clientRuntime';
import { useConnection, type MachineKey } from './machines';

export const modelCatalogs = createCachedModelCatalogs(machineAccess, machineCaches.values, host.call);

function scopeFor(machine: MachineKey, projectId?: string) {
  const scope = modelCatalogs.scope(machine, projectId);
  modelCatalogs.attach(machine, machineSubscribe, changed => {
    changed(machineStatus(machine).kind === 'open');
    return onMachineStatus(machine, status => changed(status.kind === 'open'));
  });
  return scope;
}

export async function readProjectCatalog(machine: MachineKey, projectId?: string): Promise<HostModelCatalog> {
  const scope = scopeFor(machine, projectId);
  await scope.load();
  return scope.getSnapshot().catalog;
}

export function forgetProjectCatalogs(machine?: MachineKey) {
  if (machine === undefined) modelCatalogs.forgetAll();
  else modelCatalogs.forget(machine);
}

function loadState(state: ModelCatalogState): LoadState<HostModelCatalog> {
  if (Object.keys(state.catalog.models).length || Object.keys(state.catalog.errors).length) return { kind: 'ready', data: state.catalog };
  if (state.kind !== 'ready') return { kind: 'loading' };
  const errors = new Set(Object.values(state.readErrors ?? {}));
  const [message] = errors;
  return errors.size ? { kind: 'error', message: errors.size === 1 && message ? message : 'Could not load models' } : { kind: 'ready', data: state.catalog };
}

export function useModelCatalog(env: MachineKey, projectId?: string, load = true) {
  const status = useConnection(env)?.status;
  const scope = modelCatalogs.scope(env, projectId);
  const snapshot = useSyncExternalStore(scope.subscribe, scope.getSnapshot);
  useEffect(() => { if (load) void scopeFor(env, projectId).load(); }, [env, projectId, load, scope]);
  const state = loadState(snapshot);
  const shown: LoadState<HostModelCatalog> = state.kind === 'loading' && status?.kind === 'failed'
    ? { kind: 'error', message: status.message }
    : state;
  const factsOf = (value: ModelCatalogState) => ({ catalog: value.catalog, readErrors: value.readErrors,
    pending: HARNESSES.filter(id => value.providers[id].kind === 'idle' || value.providers[id].kind === 'loading'),
    ...(status?.kind === 'failed' ? { connection: status.message } : {}) });
  return { state: shown, facts: factsOf(snapshot), current: () => factsOf(scope.getSnapshot()), settled: snapshot.kind === 'ready', reload: (harnesses?: readonly HarnessId[]) => {
    if (machineStatus(env).kind !== 'open') { reconnectMachine(env); return; }
    const failed = HARNESSES.filter(id => scope.getSnapshot().providers[id].kind === 'failed');
    void scope.load(harnesses ?? (failed.length ? failed : HARNESSES), true);
  } };
}

export function useWarmProjectCatalogs(projects: readonly { machine: MachineKey; project: HostProject }[]) {
  const wanted = JSON.stringify(projects.map(entry => [entry.machine, entry.project.id]));
  useEffect(() => {
    for (const [machine, id] of JSON.parse(wanted) as [MachineKey, string][]) void scopeFor(machine, id).load();
  }, [wanted]);
}
