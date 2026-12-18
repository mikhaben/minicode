import { AppState } from 'react-native';
import { cachedSubscribe, createClient, withValueCache, type ClientOptions, type MachineAccess } from '@minicode/client';
import { host } from '@minicode/host';
import { createDiskCaches } from '@minicode/platform-native';
import { machineProbing, machineStatus, machineSubscribe, onMachineProbing, onMachineStatus } from '../app/hostRuntime';
import { nativeSessionCache } from './sessionStoreState';

export const machineCaches = createDiskCaches({ appState: AppState, draftEnvironment: key => { const at = key.indexOf(':'); return at > 0 ? key.slice(0, at) : undefined; } });
export const liveCatalogs = new Set<string>();
export const catalogConfirmed = new Set<(environmentId: string) => void>();
export const machineDataDisposed = new Set<(environmentId: string) => void>();
const machines: MachineAccess = {
  status: machineStatus,
  subscribeStatus: (env, listener) => onMachineStatus(env, status => { if (status.kind !== 'open') liveCatalogs.delete(env); listener(status); }),
  probing: machineProbing, subscribeProbing: onMachineProbing,
  subscribe: (topic, params, handlers, env, config) => {
    const confirming = <A extends unknown[]>(handler: (...args: A) => void) => (...args: A) => {
      if (topic === 'projects') liveCatalogs.add(env);
      handler(...args);
      if (topic === 'projects') for (const listener of catalogConfirmed) listener(env);
    };
    return machineSubscribe(topic, params, {
      ...handlers,
      snapshot: confirming(handlers.snapshot),
      event: confirming(handlers.event),
      ...(handlers.unchanged ? { unchanged: confirming(handlers.unchanged) } : {}),
      end(reason, cursor) { if (topic === 'projects') liveCatalogs.delete(env); handlers.end?.(reason, cursor); },
    }, env, config);
  },
};
export const machineAccess = withValueCache(machines, (method, params, options) => host.read(method, params, options), machineCaches.values);
export const cachedMachineSubscribe = cachedSubscribe(machineAccess);
const options: ClientOptions = {
  host,
  machines: machineAccess,
  cache: nativeSessionCache,
  listCache: machineCaches.lists,
  valueCache: machineCaches.values,
  queuedSends: machineCaches.queuedSends,
  notify: run => { run(); return () => {}; },
};
export let nativeClient = createClient(options);
export function resetNativeClient() {
  nativeClient.dispose(); liveCatalogs.clear(); machineCaches.dropMemory(); nativeClient = createClient(options);
}
