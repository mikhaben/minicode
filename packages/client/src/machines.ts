import { deviceNameProblem, machineIdentityParams, machineNameProblem, type MachineIdentityChange, type MachineRelease } from "@minicode/core";
import type { HostDataSource, HostStatus } from "@minicode/host";
import type { BackendDescription, BackendStatus, DeviceIdentity, DeviceView, MachineStats, PairingCreated } from "@minicode/protocol";
import type { MachineAccess, Store } from "./types";

export type CpuSample = { at: number; value: number };
/** Three minutes at monitor.stats' two-second cadence (backend D05). */
export const MACHINE_SAMPLE_COUNT = 90;
export const MACHINE_HISTORY_MS = 180_000;
export function appendCpuSample(samples: readonly CpuSample[], sample: CpuSample): CpuSample[] {
  return [...samples.filter(item => item.at > sample.at - MACHINE_HISTORY_MS), sample].slice(-MACHINE_SAMPLE_COUNT);
}

export type MachinePanelState = {
  online: boolean; stats?: MachineStats; samples: readonly CpuSample[]; openedAt: number; readAt: number; seenAt?: number;
  backend?: BackendStatus; description?: BackendDescription; descriptionSavedAt?: number; release?: MachineRelease; devices?: readonly DeviceView[];
  error?: string; pairing?: PairingCreated; busy: boolean;
};
const releaseOf = (status: HostStatus): MachineRelease | undefined => status.kind === "open" ? { version: status.welcome.version, stamp: status.welcome.stamp } : undefined;

/** One machine's screen: its monitor, backend status, description and devices, with the actions on them. One screen owns its subscriptions and history; no samples or pairing codes outlive it. */
export function createMachinePanel(host: Pick<HostDataSource, "call">, machines: MachineAccess, environmentId: string, now: () => number = Date.now) {
  let active = true, generation = 0, operation = 0;
  const first = machines.status(environmentId);
  let state: MachinePanelState = { online: first.kind === "open", release: releaseOf(first), openedAt: now(), readAt: now(), samples: [], busy: false };
  const listeners = new Set<() => void>();
  const publish = (patch: Partial<MachinePanelState>) => { if (!active) return; state = { ...state, ...patch, readAt: now() }; listeners.forEach(fn => fn()); };
  const errors = new Map<string, string>();
  const error = () => [...errors.values()][0];
  const fail = (source: string, failure: { message: string }) => { errors.set(source, failure.message); publish({ error: error() }); };
  const receive = (source: string, patch: Partial<MachinePanelState>) => { errors.delete(source); publish({ ...patch, error: error() }); };
  const offline = () => { ++generation; ++operation; publish({ online: false, stats: undefined, pairing: undefined, busy: false, error: error() }); };
  type Feed = { current?: ReturnType<MachineAccess["subscribe"]>; ended: boolean; open(): void };
  const subscriptions: Feed[] = [];
  function watch(source: string, open: (handlers: Pick<Parameters<MachineAccess["subscribe"]>[2], "error" | "end">) => ReturnType<MachineAccess["subscribe"]>) {
    const feed: Feed = { ended: false, open() {
      if (!active) return;
      feed.ended = false;
      feed.current = open({ error: failure => fail(source, failure), end: reason => {
        feed.ended = true;
        if (reason === "environment_offline") { errors.delete(source); offline(); }
        else if (reason !== "unsubscribed") fail(source, { message: `Machine data unavailable: ${reason}` });
      } });
    } };
    subscriptions.push(feed); feed.open();
  }
  const stats = (value: MachineStats | null) => receive("monitor.stats", value ? { online: machines.status(environmentId).kind === "open", stats: value, seenAt: now(), samples: appendCpuSample(state.samples, { at: now(), value: value.cpu.usagePercent }) } : { stats: undefined });
  const backend = (value: BackendStatus) => receive("backend.status", { backend: value });
  const devices = (value: { devices: DeviceView[] }) => receive("auth.devices", { devices: value.devices });
  watch("monitor.stats", handlers => machines.subscribe("monitor.stats", {}, { snapshot: stats, event: stats, ...handlers }, environmentId));
  watch("backend.status", handlers => machines.subscribe("backend.status", {}, { snapshot: backend, event: backend, ...handlers }, environmentId));
  watch("auth.devices", handlers => machines.subscribe("auth.devices", {}, { snapshot: devices, event: devices, ...handlers }, environmentId));
  let describing: number | undefined;
  async function describe() {
    const current = ++generation;
    describing = current;
    const saved = (description: BackendDescription, savedAt: number) => { if (current === generation && !state.description) publish({ description, descriptionSavedAt: savedAt }); };
    try {
      const description = machines.callCached
        ? await machines.callCached("backend.describe", {}, environmentId, saved)
        : await host.call("backend.describe", {}, { env: environmentId });
      if (current === generation) receive("describe", { description, descriptionSavedAt: undefined });
    } catch (error) { if (current === generation) fail("describe", { message: String(error instanceof Error ? error.message : error) }); }
    finally { if (describing === current) describing = undefined; }
  }
  if (state.online || machines.callCached) void describe();
  const stop = machines.subscribeStatus(environmentId, status => {
    const online = status.kind === "open", was = state.online;
    if (!online) offline(); else publish({ online, release: releaseOf(status) });
    if (online && !was && describing !== generation) void describe();
  });
  async function act<T>(run: () => Promise<T>): Promise<T | undefined> {
    if (!active || !state.online || state.busy) return;
    const current = ++operation;
    receive("action", { busy: true });
    try { return await run(); } catch (error) { if (current === operation) fail("action", { message: error instanceof Error ? error.message : String(error) }); }
    finally { if (current === operation) publish({ busy: false }); }
  }
  /** Refuses before the wire what the backend would refuse, then runs the edit; answers why it wasn't saved, or nothing once saved. */
  async function edit(problem: string | undefined, run: () => Promise<unknown>): Promise<string | undefined> {
    if (problem) { fail("action", { message: problem }); return problem; }
    if (!state.online) return "Machine is offline";
    if (state.busy) return "Another change to this machine is still saving";
    let failure: string | undefined;
    await act(async () => { try { await run(); } catch (error) { failure = error instanceof Error ? error.message : String(error); throw error; } });
    return failure;
  }
  return {
    getSnapshot: () => state,
    subscribe: ((fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn); }; }) satisfies Store<MachinePanelState>["subscribe"],
    /** Saves what changed of the machine's name and icon on it; an empty name returns it to its host name. */
    saveIdentity: (change: MachineIdentityChange) =>
      edit(change.name === undefined ? undefined : machineNameProblem(change.name), () => host.call("backend.identity.set", machineIdentityParams(change), { env: environmentId })),
    /** Renames a device paired with this machine or picks its icon. */
    updateDevice: (deviceId: string, change: MachineIdentityChange) => {
      const name = change.name?.trim();
      return edit(change.name === undefined ? undefined : deviceNameProblem(change.name), () => host.call("auth.devices.update", { deviceId, ...(name === undefined ? {} : { name }), ...(change.icon === undefined ? {} : { icon: change.icon }) }, { env: environmentId }));
    },
    revokeDevice: (deviceId: string) => act(() => host.call("auth.devices.revoke", { deviceId }, { env: environmentId })),
    pair: (address: { base: string } | { tailscale: true }) => act(async () => { const current = operation; const pairing = await host.call("auth.pairing.create", address, { env: environmentId }); if (current === operation && state.online) publish({ pairing }); }),
    closePairing: () => publish({ pairing: undefined }),
    retry: () => { subscriptions.forEach(feed => { if (feed.ended) { feed.current?.close(); feed.open(); } else feed.current?.restart(); }); if (state.online) void describe(); },
    dispose: () => { active = false; ++generation; stop(); subscriptions.forEach(feed => feed.current?.close()); listeners.clear(); },
  };
}
export type MachinePanel = ReturnType<typeof createMachinePanel>;

/** A machine this device is paired with, by its device id there. */
export type IdentityTarget = { environmentId: string; deviceId: string; name: string };
/** A machine that kept this device's old name or icon, and why. */
export type IdentityFailure = { environmentId: string; name: string; message: string };
/** `pairing_request_ms=12000`, the pairing and ticket deadline (`packages/host/src/pairing/client.ts`), as Minicode iOS's identity update uses it. */
const IDENTITY_UPDATE_MS = 12_000;

/**
 * Sets this device's name and icon on every machine in `targets` at once, each under its own device id there (backend D252).
 * A machine that refuses or doesn't answer in time keeps the old one until its next hello and comes back as a failure; it
 * never holds back the others.
 */
export async function pushDeviceIdentity(host: Pick<HostDataSource, "call">, targets: readonly IdentityTarget[], identity: DeviceIdentity): Promise<IdentityFailure[]> {
  const results = await Promise.all(targets.map(async (target): Promise<IdentityFailure | undefined> => {
    const abort = new AbortController(), timer = setTimeout(() => abort.abort(), IDENTITY_UPDATE_MS);
    try {
      await host.call("auth.devices.update", { deviceId: target.deviceId, name: identity.name, ...(identity.icon ? { icon: identity.icon } : {}) }, { env: target.environmentId, signal: abort.signal });
      return undefined;
    } catch (error) {
      return { environmentId: target.environmentId, name: target.name, message: abort.signal.aborted ? "didn't answer" : error instanceof Error ? error.message : String(error) };
    } finally { clearTimeout(timer); }
  }));
  return results.filter(result => result !== undefined);
}
