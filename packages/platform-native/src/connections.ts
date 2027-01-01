import { subscribeRecovering, type MachineAccess, type RecoveringOptions } from '@minicode/client';
import type { HostStatus, Subscription, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { createConnectionGrace, type ConnectionGrace, type MachineConnection, type MachineRelease } from '@minicode/core';
import type { BuildStamp, DeviceIdentity, TopicName } from '@minicode/protocol';
import { createConnector, lanRoute, type Connector, type SocketFactory } from '@minicode/host/connector';
import { pairedConnectInfo, pairedDirectDial, pairWithHost, type FetchLike, type PairedHost } from '@minicode/host/pairing';
import { createRouter, type Router } from '@minicode/host/router';
import { keychainInteractionNotAllowed, type CredentialRepository } from './credentials';
import { openLanSocket, type LanSocketFactory } from './lanSocket';

type NetworkState = { isConnected?: boolean };
export type NativeIdentity = { read(): DeviceIdentity; adopt?(identity: DeviceIdentity): void };
export type NativeConnectionOptions = {
  credentials: CredentialRepository;
  identity: NativeIdentity;
  appState: { readonly currentState: string; addEventListener(event: 'change', listener: (state: string) => void): { remove(): void } };
  network: { read(): Promise<NetworkState>; subscribe(listener: (state: NetworkState) => void): { remove(): void } };
  openSocket: SocketFactory;
  openLan?: LanSocketFactory;
  fetch: FetchLike;
  onUnpaired?: (environmentId: string, live: boolean, deviceToken: string) => void;
  connect?: (credential: PairedHost, client: NativeClient) => Connector;
  /** The app this phone's hellos and pairings act for (backend D323). */
  app: string;
  /** This app's release, which each hello tells its machine (backend D383). */
  release?: MachineRelease | undefined;
};
type NativeClient = { id: string; name: string; kind: 'mobile'; app: string; version?: string | null; stamp?: BuildStamp | null };
async function exchangeNativePairing(options: Pick<NativeConnectionOptions, 'credentials' | 'identity' | 'fetch' | 'app'>, link: string): Promise<PairedHost> {
  const identity = options.identity.read();
  return pairWithHost(options.fetch, link, { name: identity.name, ...(identity.icon ? { icon: identity.icon } : {}), ...(identity.updatedAt === undefined ? {} : { updatedAt: identity.updatedAt }), kind: 'mobile', app: options.app, key: await options.credentials.deviceKey() });
}
export const BACKGROUND_RECONNECT_MS = 60_000;
/**
 * How long a probe waits when an open socket may have died silently: back from a shorter trip away,
 * or after the device's network path changed. t3code's QUICK_CONNECTION_PROBE_TIMEOUT
 * (packages/client-runtime/src/connection/supervisor.ts:51): mobile resumes and network changes
 * "want a fast answer".
 */
export const QUICK_PROBE_MS = 3_000;
export const RESUME_REPLACE_AFTER_MS = 150;

type Machine = { connector: Connector; credential: PairedHost; client: NativeClient; stop: () => void; grace: ConnectionGrace; probing: boolean; dialed?: string; lanUnsaved?: boolean };

export function createNativeConnections(options: NativeConnectionOptions) {
  const router = createRouter({ peerOffline: 'queue' });
  const host = router;
  const launchId = crypto.randomUUID();
  /**
   * A machine's connection ended unpaired. `live`: the open connection was ended (a `bye revoked` or
   * close 4401); otherwise a refused ticket ended the dial. `deviceToken` is the token it dialed with.
   */
  type Unpaired = (environmentId: string, live: boolean, deviceToken: string) => void;
  /** Makes a machine's connector; tests serve machines from mock hosts through it. */
  type Connect = (credential: PairedHost, client: Machine['client']) => Connector;
  /**
   * `online` is the device's last known connectivity, which every connector follows, those made
   * later included; `refreshNetwork` reads it again.
   */
  let runtime: {
    router: Router; machines: Map<string, Machine>; stop: () => void; onUnpaired?: Unpaired; connect: Connect; backgrounded?: number;
    online: boolean; refreshNetwork: () => void;
  } | undefined;
  const listeners = new Set<() => void>();
  function changed() { for (const listener of [...listeners]) listener(); }

  /**
   * Serves every paired machine at once through one router with no primary (root D20): a call or
   * subscription names its machine with `env`, and one without fails `env_required`. A machine that
   * isn't open queues new calls and keeps its subscriptions, which resume when it reconnects.
   */
  function startHostRuntime() {
    if (runtime) return;
    const machines = new Map<string, Machine>();
    // iOS suspends the app and its sockets, and runs its timers late on return. Into the background,
    // every connector stops its deadlines and dials, so none decides a socket's health from a timer
    // that ran while the app was frozen. Back, every machine that isn't open redials at once instead
    // of waiting out its backoff, still counting the attempts of its outage, and an open one that was
    // away long enough is replaced, each under a fresh grace. An open one back from a shorter trip, or
    // from a glance at Control Center, is probed at once with a fresh deadline, so a socket that died
    // meanwhile is replaced within seconds.
    const appState = options.appState.addEventListener('change', state => {
      if (!runtime) return;
      if (state === 'background') {
        runtime.backgrounded = Date.now();
        for (const machine of machines.values()) machine.connector.suspend();
        return;
      }
      if (state !== 'active') return;
      const away = runtime.backgrounded === undefined ? undefined : Date.now() - runtime.backgrounded;
      runtime.backgrounded = undefined;
      runtime.refreshNetwork();
      for (const machine of machines.values()) {
        const kind = machine.connector.status.kind;
        if (kind === 'open' && (away === undefined || away < BACKGROUND_RECONNECT_MS)) machine.connector.wake({ probeMs: QUICK_PROBE_MS, replaceAfterMs: RESUME_REPLACE_AFTER_MS });
        else if (away === undefined || kind === 'failed') machine.connector.wake();
        else {
          if (kind === 'open') machine.connector.reconnect(); else machine.connector.wake();
          // A fresh grace, unlike Retry and the backoff, which never extend one: a deadline armed
          // before iOS suspended the app would show the warning on return.
          machine.grace.restart();
        }
      }
      changed();
    });
    // Connectivity is `isConnected`: false is offline, true or unknown online (t3code,
    // apps/mobile/src/connection/platform.ts:34-41). Any path change while online, a new network of
    // the same type or a VPN's route included, may leave a socket dead without a close event, so each
    // open machine gets a quick probe, one waiting out its backoff redials at once, and a dial that
    // started on the old path starts afresh. A probe in
    // flight absorbs the rest of a burst of changes, so the burst sends one ping.
    let stopped = false;
    let networkRevision = 0;
    const apply = (state: NetworkState, pathChanged: boolean) => {
      if (!runtime) return;
      const online = state.isConnected !== false;
      const networkReturned = online && !runtime.online;
      if (online !== runtime.online) {
        runtime.online = online;
        for (const machine of machines.values()) {
          machine.grace.setNetwork(online);
          machine.connector.setOnline(online);
        }
        changed();
      }
      if (online && (pathChanged || networkReturned) && runtime.backgrounded === undefined) for (const machine of machines.values()) machine.connector.wake({ probeMs: QUICK_PROBE_MS });
    };
    // The listener reports changes only, so the state is read at launch, on each return to the
    // foreground, and on Retry: a change missed while the app was suspended would leave it stale.
    const refreshNetwork = () => {
      const revision = ++networkRevision;
      options.network.read().then(state => { if (!stopped && revision === networkRevision) apply(state, false); }, () => {});
    };
    const network = options.network.subscribe(state => { networkRevision++; apply(state, true); });
    runtime = {
      router, machines, stop: () => { stopped = true; appState.remove(); network.remove(); }, onUnpaired: options.onUnpaired, connect: options.connect ?? connectPaired,
      online: true, refreshNetwork,
    };
    refreshNetwork();
  }

  /**
   * One connector per paired machine: a new machine connects without touching the others, and a
   * machine no longer paired closes. When a machine has several saved pairings the newest wins; a
   * new pairing of a connected machine keeps its connector, outbox and subscriptions and redials
   * with the new credential (mobile-app D37).
   */
  function setMachines(records: readonly PairedHost[]) {
    if (!runtime) throw new Error('The host runtime is not started');
    const { router, machines } = runtime;
    const newest = new Map<string, PairedHost>();
    for (const record of records) newest.set(record.environmentId, record);
    for (const environmentId of [...machines.keys()]) if (!newest.has(environmentId)) close(router, machines, environmentId);
    for (const credential of newest.values()) {
      const current = machines.get(credential.environmentId);
      if (!current) open(router, machines, credential);
      else if (current.credential.deviceId !== credential.deviceId || current.credential.deviceToken !== credential.deviceToken) {
        current.credential = credential;
        current.client.id = `${credential.deviceId}:${launchId}`;
        current.connector.reconnect();
      }
    }
    changed();
  }
  /** The paired daemon's connector: pairing tickets and the phone's socket. */
  function connectPaired(credential: PairedHost, client: Machine['client']): Connector {
    // A new pairing of the machine swaps the credential its next dial reads (`setMachines`).
    const dialed = () => {
      const used = runtime?.machines.get(credential.environmentId)?.credential ?? credential;
      // Remembered so an `unpaired` ending names the credential it ended, not a newer one saved since.
      const machine = runtime?.machines.get(credential.environmentId);
      if (machine) machine.dialed = used.deviceToken;
      return used;
    };
    return createConnector({
      openSocket: options.openSocket, connectInfo: signal => pairedConnectInfo(options.fetch, dialed())(signal), direct: () => pairedDirectDial(dialed()), client, device: deviceHello, features: ['gateway-stream-v1', 'session-append-v1'], expectEnvironmentId: credential.environmentId,
      lan: {
        headStartMs: RESUME_REPLACE_AFTER_MS, deadlineMs: QUICK_PROBE_MS,
        open: () => {
          const used = dialed(), route = lanRoute(used.lan);
          return route && (options.openLan ?? openLanSocket)(route, used.deviceToken);
        },
        learned: lan => {
          const machine = runtime?.machines.get(credential.environmentId);
          if (!machine || !machine.lanUnsaved && JSON.stringify(machine.credential.lan) === JSON.stringify(lan)) return;
          machine.credential = { ...machine.credential, lan };
          options.credentials.saveLan(credential.environmentId, machine.credential.deviceToken, lan).then(() => { machine.lanUnsaved = false; }, error => {
            machine.lanUnsaved = true;
            if (!keychainInteractionNotAllowed(error)) console.error('Local route not saved');
          });
        },
      },
      // Fast reconnect D2, owner policy 2026-10-19: discover a returning machine within 10 s plus one dial.
      maxDelayMs: 10_000, compress: true, online: runtime?.online ?? true,
      onProbeChange: pending => {
        const machine = runtime?.machines.get(credential.environmentId);
        if (!machine) return;
        machine.probing = pending;
        machine.grace.setProbing(pending);
        changed();
      },
    });
  }
  /** This iPhone's own name and icon, which each hello brings its machine (D252). */
  function deviceHello() { return options.identity.read(); }
  function open(router: Router, machines: Map<string, Machine>, credential: PairedHost) {
    const client = { id: `${credential.deviceId}:${launchId}`, name: options.identity.read().name, kind: 'mobile' as const, app: options.app, ...options.release };
    const connector = runtime!.connect(credential, client);
    // A grace due while the app is away (on iOS, overdue at resume, maybe before the return is
    // reported) stays on, and the return starts a fresh one.
    const grace = createConnectionGrace(connector.status, { network: runtime!.online, onChange: changed, held: () => runtime?.backgrounded !== undefined, lastHeard: () => connector.lastHeard() });
    const machine: Machine = { connector, credential, client, stop: () => {}, grace, probing: false };
    machine.stop = connector.onStatus(status => {
      if (!runtime || machines.get(credential.environmentId) !== machine) return;
      const wasReconnecting = grace.connection.status.kind === 'reconnecting';
      const wasOpen = grace.connection.status.kind === 'open';
      if (status.kind !== 'open') machine.probing = false;
      grace.update(status);
      // The machine's copy of this iPhone's name and icon, when newer, as after a rename made there (D252).
      if (status.kind === 'open' && status.welcome.device) options.identity.adopt?.(status.welcome.device);
      if (status.kind === 'open' && wasReconnecting && runtime?.backgrounded === undefined) {
        for (const other of machines.values()) if (other !== machine && other.connector.status.kind === 'reconnecting') other.connector.wake();
      }
      changed();
      if (status.kind === 'failed' && status.reason === 'unpaired') runtime?.onUnpaired?.(credential.environmentId, wasOpen, machine.dialed ?? machine.credential.deviceToken);
    });
    if (runtime!.backgrounded !== undefined) connector.suspend();
    machines.set(credential.environmentId, machine);
    router.addPeer(credential.environmentId, connector, { name: credential.name, baseUrl: credential.baseUrl });
    grace.start();
  }
  function close(router: Router, machines: Map<string, Machine>, environmentId: string) {
    const machine = machines.get(environmentId)!;
    machines.delete(environmentId);
    router.removePeer(environmentId);
    machine.grace.stop();
    machine.stop();
    machine.connector.close();
  }

  /**
   * Lets a run of the app in the background, after a refresh push or a background task, reach its
   * machines. While the runtime is away every connector redials now, as after a long trip away
   * (`woke`), and `release` suspends them all again and counts the runtime away from then on, so a
   * later return replaces the sockets iOS froze. A release after the app came back to the
   * foreground does nothing; one from a cold background launch, whose connectors dialed at launch,
   * only suspends.
   */
  function wakeInBackground(): { woke: boolean; release(): void } {
    if (!runtime) return { woke: false, release() {} };
    const woke = runtime.backgrounded !== undefined;
    if (woke) {
      runtime.backgrounded = undefined;
      runtime.refreshNetwork();
      for (const machine of runtime.machines.values()) {
        if (machine.connector.status.kind === 'open') machine.connector.reconnect(); else machine.connector.wake();
        machine.grace.restart();
      }
    }
    let released = false;
    return {
      woke,
      release() {
        if (released || !runtime) return;
        released = true;
        if (options.appState.currentState === 'active') return;
        runtime.backgrounded = Date.now();
        for (const machine of runtime.machines.values()) machine.connector.suspend();
      },
    };
  }

  /** Replaces the machine's connection now, under a grace; one already running keeps its deadline. */
  function redial(machine: Machine) {
    machine.connector.reconnect();
    machine.grace.start();
  }

  /** The machine's connection, the same object until it changes; undefined for a machine that isn't paired. */
  function machineConnection(environmentId: string): MachineConnection | undefined {
    return runtime?.machines.get(environmentId)?.grace.connection;
  }
  const NOT_PAIRED: HostStatus = { kind: 'failed', reason: 'stopped', message: 'This machine is not connected' };
  /** The machine's connection status; a machine this iPhone holds no connection to reads as stopped. */
  function machineStatus(environmentId: string): HostStatus {
    return machineConnection(environmentId)?.status ?? NOT_PAIRED;
  }
  /** Calls `listener` each time this machine's status changes, and only then. */
  function onMachineStatus(environmentId: string, listener: (status: HostStatus) => void): () => void {
    let last = machineStatus(environmentId);
    return onMachineConnections(() => {
      const next = machineStatus(environmentId);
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
  function machineSubscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, env?: string, options: RecoveringOptions = {}): Subscription {
    if (env === undefined) return host.subscribe(topic, params, handlers);
    return subscribeRecovering(params, handlers, {
      open: (value, callbacks, opened) => host.subscribe(topic, value, callbacks, { ...opened, env }),
      watch: listener => onMachineStatus(env, status => listener(status.kind === 'open')),
      ready: () => machineStatus(env).kind === 'open',
    }, options);
  }
  function machineProbing(environmentId: string): boolean {
    const machine = runtime?.machines.get(environmentId);
    return !!machine && machine.grace.connection.status.kind === 'open' && (machine.probing || runtime!.backgrounded !== undefined);
  }
  function onMachineProbing(environmentId: string, listener: (probing: boolean) => void): () => void {
    let last = machineProbing(environmentId);
    return onMachineConnections(() => {
      const next = machineProbing(environmentId);
      if (next !== last) { last = next; listener(next); }
    });
  }
  function onMachineConnections(listener: () => void): () => void {
    if (!runtime) return () => {};
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }
  /**
   * Redials one machine now, under a grace; the others are untouched. The device's connectivity is
   * read again, so a stale offline reading doesn't hold the dial back.
   */
  function reconnectMachine(environmentId: string) {
    const machine = runtime?.machines.get(environmentId);
    if (!machine) return;
    redial(machine);
    runtime!.refreshNetwork();
  }

  function closeHostRuntime() {
    if (!runtime) return;
    const { router, machines, stop } = runtime;
    for (const environmentId of [...machines.keys()]) close(router, machines, environmentId);
    stop();
    runtime = undefined;
    changed();
    listeners.clear();
  }

  startHostRuntime();
  const machines: MachineAccess = {
    status: machineStatus, subscribeStatus: onMachineStatus, probing: machineProbing, subscribeProbing: onMachineProbing,
    subscribe: (topic, params, handlers, env, config) => machineSubscribe(topic, params, handlers, env, config),
  };
  return { host, machines, setMachines, reconnect: reconnectMachine, wakeInBackground, dispose: closeHostRuntime,
    connection: machineConnection, subscribeConnections: onMachineConnections,
    exchangePairing: (link: string) => runtime ? exchangeNativePairing(options, link) : Promise.reject(new Error('Native connections are disposed')) };
}
