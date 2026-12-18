import { AppState } from 'react-native';
import { addNetworkStateListener, getNetworkStateAsync } from 'expo-network';
import { createNativeConnections, keychainInteractionNotAllowed, loadUntilRead, openNativeSocket, type NativeConnectionOptions } from '@minicode/platform-native';
import type { PairedHost } from '@minicode/host/pairing';
import { pushDeviceIdentity, unregisterPush } from '@minicode/client';
import { appRelease, withMachineEvent, type MachineEvent, type MachineIdentityChange } from '@minicode/core';
import { createMinibotPreferences, type MinibotPreferences, type SavedMachine } from './preferences';

export function createMinibotConnections(options: { preferences?: MinibotPreferences } & Partial<Pick<NativeConnectionOptions, 'appState' | 'network' | 'openSocket' | 'fetch' | 'connect'>> = {}) {
  const preferences = options.preferences ?? createMinibotPreferences();
  const tokens = new Map<string, Pick<PairedHost, 'deviceId' | 'deviceToken'>>();
  let disposed = false, unsaved: PairedHost | undefined, queue = Promise.resolve();
  const pairings = new Set<Promise<unknown>>(), listeners = new Set<() => void>();
  let state: { machines: readonly SavedMachine[]; error?: string; unsaved: boolean } = { machines: [], unsaved: false };
  const publish = (error?: unknown) => {
    if (disposed) return;
    const failure = error ?? preferences.getSnapshot().error ?? (unsaved ? state.error : undefined);
    state = { machines: preferences.getSnapshot().value.machines, ...(failure === undefined ? {} : { error: String(failure instanceof Error ? failure.message : failure) }), unsaved: !!unsaved };
    for (const listener of [...listeners]) listener();
  };
  const runtime = createNativeConnections({
    app: 'minibot', release: appRelease(), credentials: preferences.credentials, identity: preferences.identity, appState: options.appState ?? AppState,
    network: options.network ?? { read: getNetworkStateAsync, subscribe: addNetworkStateListener },
    openSocket: options.openSocket ?? openNativeSocket, fetch: options.fetch ?? ((url, init) => globalThis.fetch(url, init)), connect: options.connect,
    onUnpaired: (environmentId, live, token) => {
      void (async () => {
        while (pairings.size) await Promise.allSettled([...pairings]);
        if (disposed || tokens.get(environmentId)?.deviceToken !== token) return;
        if (!await preferences.credentials.deleteIfCurrent(environmentId, token) || disposed || tokens.get(environmentId)?.deviceToken !== token) return;
        end(environmentId, live ? { event: 'disconnected', actor: 'machine' } : { event: 'accessEnded' });
        tokens.delete(environmentId); refresh();
      })().catch(publish);
    },
  });
  /** Turns a machine's entry disconnected, recording what ended it. */
  function end(environmentId: string, event: Omit<MachineEvent, 'at'>) {
    preferences.update({ machines: preferences.getSnapshot().value.machines.map(machine => machine.environmentId === environmentId ? { ...machine, state: 'disconnected' as const, history: withMachineEvent(machine.history, { ...event, at: Date.now() }) } : machine) });
  }
  const stop = runtime.subscribeConnections(() => publish());
  function refresh() {
    if (disposed) return;
    runtime.setMachines(preferences.getSnapshot().value.machines.flatMap(machine => {
      const token = tokens.get(machine.environmentId); return machine.state === 'paired' && token ? [{ ...machine, ...token }] : [];
    }));
    publish();
  }
  async function load() {
    try {
      preferences.load();
      const loaded = await Promise.all(preferences.getSnapshot().value.machines.filter(machine => machine.state === 'paired').map(async machine => [machine.environmentId, await preferences.credentials.readToken(machine.environmentId)] as const));
      if (disposed) return;
      const missing = new Set(loaded.filter(([, token]) => !token).map(([id]) => id));
      for (const environmentId of missing) end(environmentId, { event: 'accessEnded' });
      tokens.clear(); for (const [id, token] of loaded) if (token) tokens.set(id, token);
      refresh();
    } catch (error) { publish(keychainInteractionNotAllowed(error) ? undefined : error); throw error; }
  }
  let ready = Promise.resolve();
  const loading = loadUntilRead(options.appState ?? AppState, () => { ready = load(); void ready.catch(() => {}); return ready; });
  function savePairing(paired: PairedHost): Promise<void> {
    const captured = { ...paired };
    const work = queue.then(async () => {
      await ready;
      if (disposed) return;
      try {
        await preferences.credentials.saveToken(captured.environmentId, captured);
        if (disposed) return;
        const { environmentId, baseUrl, name, icon } = captured;
        const machines = preferences.getSnapshot().value.machines, kept = machines.find(machine => machine.environmentId === environmentId);
        const saved = { environmentId, baseUrl, name, ...(icon ? { icon } : {}), state: 'paired' as const, history: withMachineEvent(kept?.history ?? [], { event: 'paired', at: Date.now() }) };
        preferences.update({ machines: kept ? machines.map(machine => machine === kept ? saved : machine) : [...machines, saved] });
        tokens.set(environmentId, { deviceId: captured.deviceId, deviceToken: captured.deviceToken }); unsaved = undefined; refresh();
      } catch (error) { unsaved = captured; publish(error); throw error; }
    });
    queue = work.catch(() => {}); pairings.add(work); void work.then(() => pairings.delete(work), () => pairings.delete(work));
    return work;
  }
  return { host: runtime.host, machines: runtime.machines, preferences, get ready() { return ready; },
    connection: runtime.connection, subscribeConnections: runtime.subscribeConnections, reconnect: runtime.reconnect,
    deviceId: (environmentId: string) => tokens.get(environmentId)?.deviceId,
    /** Saves this phone's name and icon here, then sets them on every paired machine open now; the others take them at their next hello. */
    saveIdentity(change: MachineIdentityChange) {
      const saved = preferences.identity.save(change);
      const open = state.machines.flatMap(machine => { const token = tokens.get(machine.environmentId); return token && runtime.machines.status(machine.environmentId).kind === 'open' ? [{ environmentId: machine.environmentId, deviceId: token.deviceId, name: machine.name }] : []; });
      return pushDeviceIdentity(runtime.host, open, saved);
    },
    pair(link: string) {
      const work = (async () => { await ready; if (disposed) throw new Error('MiniBot connections are disposed'); const paired = await runtime.exchangePairing(link); await savePairing(paired); })();
      pairings.add(work); void work.then(() => pairings.delete(work), () => pairings.delete(work)); return work;
    },
    savePairing,
    retryPairing() { return unsaved ? savePairing(unsaved) : Promise.resolve(); },
    reload: loading.run,
    async disconnect(environmentId: string) {
      await ready;
      const token = tokens.get(environmentId);
      if (token && runtime.machines.status(environmentId).kind === 'open') {
        const abort = new AbortController();
        // Host pairing_request_ms is 12000 (pairing/client.ts); Minicode uses the same revoke bound.
        const timer = setTimeout(() => abort.abort(), 12_000);
        try { await unregisterPush(runtime.host, environmentId, abort.signal); await runtime.host.call('auth.devices.revoke', { deviceId: token.deviceId }, { env: environmentId, signal: abort.signal }); } catch {} finally { clearTimeout(timer); }
      }
      if (token && !await preferences.credentials.deleteIfCurrent(environmentId, token.deviceToken)) return;
      if (disposed) return;
      end(environmentId, { event: 'disconnected', actor: 'this' });
      tokens.delete(environmentId); refresh();
    },
    getSnapshot: () => state,
    subscribe(fn: () => void) { if (disposed) return () => {}; listeners.add(fn); return () => { listeners.delete(fn); }; },
    dispose() { if (disposed) return; disposed = true; loading.stop(); stop(); runtime.dispose(); listeners.clear(); tokens.clear(); unsaved = undefined; },
  };
}
