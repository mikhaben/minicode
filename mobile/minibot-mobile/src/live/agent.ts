import { useEffect, useMemo, useState } from 'react';
import { cachedSubscribe, createCachedModelCatalogs } from '@minicode/client';
import { HARNESSES, resolveModelAvailability, type ModelCatalogState } from '@minicode/core';
import { agentOptions, type AgentOptions } from '@minicode/minibot';
import type { Settings, SettingsState } from '@minicode/protocol';
import { useHostStatus, useRuntime } from './runtime';

export type MachineAgents = Extract<AgentOptions, { kind: 'ready' }> & { retry(): void; offers(harness: string, model: string, boundHarness?: string): boolean };

const stores = new WeakMap<ReturnType<typeof useRuntime>, { catalog: ReturnType<typeof createCachedModelCatalogs>; users: Map<string, number> }>();

function machineCatalogs(runtime: ReturnType<typeof useRuntime>) {
  const previous = stores.get(runtime);
  if (previous) return previous;
  const catalog = createCachedModelCatalogs(runtime.machines, runtime.caches?.values, runtime.host.call.bind(runtime.host));
  const entry = { catalog, users: new Map<string, number>() };
  stores.set(runtime, entry);
  return entry;
}

/** The agents a machine offers and its new-chat default (root D13, D35); undefined until its catalog and settings are read. */
export function useMachineAgents(environmentId: string | null, projectId?: string): MachineAgents | undefined {
  const runtime = useRuntime();
  const status = useHostStatus(environmentId ?? '');
  const { catalog: store, users } = useMemo(() => machineCatalogs(runtime), [runtime]);
  const [catalog, setCatalog] = useState<{ env: string; projectId?: string; value: ModelCatalogState }>();
  const [settings, setSettings] = useState<{ env: string; value: Settings }>();
  useEffect(() => {
    if (!environmentId) return;
    const { machines } = runtime;
    users.set(environmentId, (users.get(environmentId) ?? 0) + 1);
    store.attach(environmentId, (topic, params, handlers, env) => machines.subscribe(topic, params, handlers, env ?? environmentId), changed => {
      changed(machines.status(environmentId).kind === 'open');
      return machines.subscribeStatus(environmentId, status => changed(status.kind === 'open'));
    });
    const scope = store.scope(environmentId, projectId), read = () => setCatalog({ env: environmentId, projectId, value: scope.getSnapshot() });
    const stop = scope.subscribe(read);
    read(); void scope.load();
    const apply = (state: SettingsState) => setSettings({ env: environmentId, value: state.settings });
    const subscription = cachedSubscribe(machines)('settings', {}, { snapshot: apply, event: apply, saved: apply }, environmentId);
    return () => {
      stop(); subscription.close();
      const count = (users.get(environmentId) ?? 1) - 1;
      if (count) users.set(environmentId, count);
      else { users.delete(environmentId); store.forget(environmentId); }
    };
  }, [runtime, store, users, environmentId, projectId]);
  return useMemo(() => {
    if (!environmentId || catalog?.env !== environmentId || catalog.projectId !== projectId || settings?.env !== environmentId) return undefined;
    const connection = status.kind === 'failed' ? status.message : undefined;
    const factsOf = (value: ModelCatalogState) => ({
      pending: HARNESSES.filter(id => value.providers[id].kind === 'idle' || value.providers[id].kind === 'loading'),
      readErrors: value.readErrors, connection,
    });
    const options = agentOptions(settings.value, catalog.value.catalog, factsOf(catalog.value));
    const scope = store.scope(environmentId, projectId);
    return { ...options, retry: () => {
      if (runtime.machines.status(environmentId).kind !== 'open') runtime.reconnect(environmentId);
      else void scope.load(HARNESSES, true);
    }, offers: (harness, model, boundHarness) => {
      if (runtime.machines.status(environmentId).kind !== 'open') return false;
      const current = scope.getSnapshot();
      const { models } = resolveModelAvailability({ ...options.available, ...factsOf(current), catalog: current.catalog,
        selection: boundHarness ? { kind: 'bound', harness: boundHarness } : { kind: 'offers' } });
      return !!models[harness]?.some(item => item.id === model);
    } };
  }, [environmentId, catalog, settings, projectId, store, runtime, status]);
}
