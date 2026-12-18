import * as SecureStore from 'expo-secure-store';
import type { HostDataSource, HostStatus } from '@minicode/host';
import type { Connector } from '@minicode/host/connector';
import type { PairedHost } from '@minicode/host/pairing';
import { closeHostRuntime, setMachines, startHostRuntime } from '../app/hostRuntime';
import { machineCaches } from '../data/clientRuntime';
import { modelCatalogs } from '../data/modelCatalog';
import { loadPrefsSync, updatePrefs } from '../data/prefs';

/** The mock host's own environment id (`createMockHost` without `environmentId`). */
export const MOCK_MACHINE = 'mock-local';

/** A mock host as a machine's connector: as open as the mock, with nothing to dial. */
export function mockConnector(source: HostDataSource): Connector {
  return Object.assign(Object.create(source) as HostDataSource, { reconnect() {}, wake() {}, suspend() {}, lastHeard: () => undefined, setOnline() {}, close() {}, uncertainCommands: () => [], adoptUncertain() {}, discard() {} });
}
export function mockCredential(environmentId: string): PairedHost {
  return { deviceId: `phone-${environmentId}`, deviceToken: `token-${environmentId}`, environmentId, baseUrl: `https://${environmentId}.test`, name: environmentId };
}

/**
 * Serves mock hosts as this iPhone's paired machines, keyed by environment id: each is saved in
 * the machine list with its token in the mocked SecureStore, and the host runtime reaches it
 * through the mock instead of a socket. A name in `names` is the machine's own, set on the mock
 * (`backend.identity.set`) as well as saved, since the phone shows what the machine calls itself.
 * An App rendered afterwards loads the same machines.
 */
export function serveMachines(sources: Record<string, HostDataSource>, names: Record<string, string> = {}) {
  closeHostRuntime();
  modelCatalogs.forgetAll();
  machineCaches.dropMemory();
  for (const [environmentId, name] of Object.entries(names)) void sources[environmentId]?.call('backend.identity.set', { name }).catch(() => {});
  startHostRuntime({ connect: credential => mockConnector(sources[credential.environmentId]!) });
  const machines = Object.keys(sources);
  loadPrefsSync();
  updatePrefs({ machines: machines.map(environmentId => ({ environmentId, baseUrl: `https://${environmentId}.test`, name: names[environmentId] ?? environmentId, state: 'paired' as const, history: [] })) });
  const tokens = new Map(machines.map(environmentId => [`minicode.machineToken.v1.${environmentId}`, JSON.stringify({ deviceId: `phone-${environmentId}`, deviceToken: `token-${environmentId}` })]));
  jest.mocked(SecureStore.getItemAsync).mockImplementation(async key => tokens.get(key) ?? null);
  setMachines(machines.map(environmentId => ({ ...mockCredential(environmentId), name: names[environmentId] ?? environmentId })));
}

/** The demo world as this iPhone's one paired machine, `MOCK_MACHINE`. */
export function serveDemo(source: HostDataSource) { serveMachines({ [MOCK_MACHINE]: source }, { [MOCK_MACHINE]: 'Demo' }); }

export function controlledConnection(source: HostDataSource) {
  let status = source.status;
  const listeners = new Set<(value: HostStatus) => void>();
  const decorated = Object.create(source, {
    status: { get: () => status },
    onStatus: { value: (listener: (value: HostStatus) => void) => {
      listeners.add(listener);
      const off = source.onStatus(value => { status = value; listener(value); });
      return () => { listeners.delete(listener); off(); };
    } },
  }) as HostDataSource;
  return { source: decorated, setStatus(value: HostStatus) { status = value; for (const listener of listeners) listener(value); } };
}

afterEach(() => { closeHostRuntime(); modelCatalogs.forgetAll(); });
