import { subscribeRecovering, type RecoveringOptions } from '@minicode/client';
import { configureHost, host, type HostStatus, type Subscription, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { appRelease, MINICODE_APP, type MachineSubscribe } from '@minicode/core';
import type { TopicName } from '@minicode/protocol';
import type { PairedHost } from '@minicode/host/pairing';
import { createNativeConnections, type NativeConnectionOptions, type MachineConnection } from '@minicode/platform-native';
import { AppState } from 'react-native';
import { addNetworkStateListener, getNetworkStateAsync } from 'expo-network';
import { openNativeSocket } from '../platform/hostSocket';
import { adoptDeviceIdentity, prefsSnapshot } from '../data/prefs';
import { credentialRepository } from '../data/pairedHosts';
import { forgetNativeAccounts, pairingFetch } from './sourceRuntime';

export { RECONNECT_GRACE_MS, CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, BACKGROUND_RECONNECT_MS, QUICK_PROBE_MS } from '@minicode/platform-native';
export type { MachineConnection };
let runtime: ReturnType<typeof createNativeConnections> | undefined;
let stop: (() => void) | undefined;
const listeners = new Set<() => void>();
const changed = () => { for (const listener of [...listeners]) listener(); };
export function startHostRuntime(options: Pick<NativeConnectionOptions, 'onUnpaired' | 'connect'> = {}) {
  if (runtime) return;
  runtime = createNativeConnections({
    ...options, app: MINICODE_APP, release: appRelease(), credentials: credentialRepository(),
    identity: { read: () => prefsSnapshot().prefs.device, adopt: adoptDeviceIdentity },
    appState: AppState, network: { read: getNetworkStateAsync, subscribe: addNetworkStateListener },
    openSocket: openNativeSocket, fetch: pairingFetch,
  });
  stop = runtime.subscribeConnections(changed);
  configureHost(runtime.host);
}
export function setMachines(records: readonly PairedHost[]) {
  if (!runtime) throw new Error('The host runtime is not started');
  runtime.setMachines(records);
}
export function machineConnection(environmentId: string): MachineConnection | undefined { return runtime?.connection(environmentId); }
const NOT_PAIRED: HostStatus = { kind: 'failed', reason: 'stopped', message: 'This machine is not connected' };
/** The machine's connection status; a machine this iPhone holds no connection to reads as stopped. */
export function machineStatus(environmentId: string): HostStatus {
  return machineConnection(environmentId)?.status ?? NOT_PAIRED;
}
/** Calls `listener` each time this machine's status changes, and only then. */
export function onMachineStatus(environmentId: string, listener: (status: HostStatus) => void): () => void {
  let last = machineStatus(environmentId);
  return onMachineConnections(() => {
    const next = machineStatus(environmentId);
    if (next !== last) { last = next; listener(next); }
  });
}
export function machineProbing(environmentId: string): boolean { return runtime?.machines.probing?.(environmentId) ?? false; }
export function onMachineProbing(environmentId: string, listener: (probing: boolean) => void): () => void {
  let last = machineProbing(environmentId);
  return onMachineConnections(() => {
    const next = machineProbing(environmentId);
    if (next !== last) { last = next; listener(next); }
  });
}
/**
 * A subscription on one machine that also covers the time the router has no connection for it:
 * before its token loads at launch, or between Disconnect and Connect. The router's queue mode
 * keeps a connected machine's subscriptions across drops (root D20); one that ends
 * `environment_offline` because the machine has no connection opens again, from its last cursor,
 * once the machine is open (part 2 F-D2). Without `env` it is the router's own, which refuses.
 */
export function machineSubscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, env?: string, options: RecoveringOptions = {}): Subscription {
  if (env === undefined) return host.subscribe(topic, params, handlers);
  return subscribeRecovering(params, handlers, {
    open: (value, callbacks, opened) => host.subscribe(topic, value, callbacks, { ...opened, env }),
    watch: listener => onMachineStatus(env, status => listener(status.kind === 'open')),
    ready: () => machineStatus(env).kind === 'open',
  }, options);
}
machineSubscribe satisfies MachineSubscribe;

export function onMachineConnections(listener: () => void): () => void {
  listeners.add(listener); return () => { listeners.delete(listener); };
}
export function reconnectMachine(environmentId: string) { runtime?.reconnect(environmentId); }
/** Wakes the connections for a background run of the app; `release` suspends them again (platform-native `wakeInBackground`). */
export function wakeInBackground(): { woke: boolean; release(): void } { return runtime?.wakeInBackground() ?? { woke: false, release() {} }; }
export function closeHostRuntime() {
  forgetNativeAccounts();
  if (!runtime) return;
  stop?.(); stop = undefined;
  runtime.dispose(); runtime = undefined; changed();
}
