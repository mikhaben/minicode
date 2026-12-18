import type { HostDataSource } from "@minicode/host";
import type { PushAlerts, PushPhone, SettingsState } from "@minicode/protocol";
import type { MachineAccess } from "./types";

/** `pairing_request_ms=12000`, the deadline `pushDeviceIdentity` and Minicode's revoke use for a one-off call to a machine. */
const PUSH_CALL_MS = 12_000;

export type PushTarget = { environmentId: string; name: string };
export type PushFailure = { environmentId: string; message: string };
/** What a machine should hold for this phone: a token and what alerts it. */
export type PushWant = { token: string; alerts: PushAlerts };
const failureText = (error: unknown) => error instanceof Error ? error.message : String(error);

/**
 * Keeps every machine in `listTargets` holding what `getWant` says: a want registers, null unregisters, undefined means
 * not known yet and sends nothing, so a phone that hasn't got its token back since launch leaves its machines' rows alone.
 * It runs on `sync` and on each machine's open, one call per machine at a time, and a want that changed during a call
 * goes out when it ends, so the newest always lands last. Both methods are idempotent, so every run sends.
 */
export function reconcilePush(host: Pick<HostDataSource, "call">, machines: MachineAccess, listTargets: () => readonly PushTarget[], getWant: () => PushWant | null | undefined) {
  type Slot = { stop(): void; running: boolean; again: boolean; abort?: AbortController };
  const slots = new Map<string, Slot>(), listeners = new Set<() => void>();
  let failures: readonly PushFailure[] = [];
  function setFailure(environmentId: string, message?: string) {
    const held = failures.find(failure => failure.environmentId === environmentId);
    if (held?.message === message) return;
    failures = [...failures.filter(failure => failure !== held), ...message === undefined ? [] : [{ environmentId, message }]];
    for (const listener of [...listeners]) listener();
  }
  async function run(environmentId: string, slot: Slot) {
    if (slot.running) { slot.again = true; return; }
    slot.running = true;
    do {
      slot.again = false;
      const want = getWant();
      if (want === undefined || machines.status(environmentId).kind !== "open") break;
      const abort = slot.abort = new AbortController(), timer = setTimeout(() => abort.abort(), PUSH_CALL_MS);
      try {
        const options = { env: environmentId, signal: abort.signal };
        await (want === null ? host.call("push.unregister", {}, options) : host.call("push.register", want, options));
        if (slots.get(environmentId) === slot) setFailure(environmentId);
      } catch (error) {
        // A machine that dropped mid-call shows as offline and hears this again on its next open.
        if (slots.get(environmentId) === slot && machines.status(environmentId).kind === "open") setFailure(environmentId, abort.signal.aborted ? "didn’t answer" : failureText(error));
      } finally { clearTimeout(timer); }
    } while (slot.again && slots.get(environmentId) === slot);
    slot.running = false;
  }
  function follow(environmentId: string) {
    const slot: Slot = { stop: () => {}, running: false, again: false };
    slot.stop = machines.subscribeStatus(environmentId, status => { if (status.kind === "open") void run(environmentId, slot); });
    slots.set(environmentId, slot);
    return slot;
  }
  function drop(environmentId: string, slot: Slot) {
    slots.delete(environmentId); slot.stop(); slot.abort?.abort();
    setFailure(environmentId);
  }
  return {
    sync() {
      const targets = new Set(listTargets().map(target => target.environmentId));
      for (const [environmentId, slot] of slots) if (!targets.has(environmentId)) drop(environmentId, slot);
      for (const environmentId of targets) void run(environmentId, slots.get(environmentId) ?? follow(environmentId));
    },
    failures: () => failures,
    subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
    dispose() { for (const [environmentId, slot] of slots) drop(environmentId, slot); listeners.clear(); },
  };
}
export type PushReconciler = ReturnType<typeof reconcilePush>;

/** What one machine says about its phone alerts: `on` and `phones` are undefined until it has answered; `problem` is a read or write that failed there. */
export type PushMachine = { on?: boolean; phones?: readonly PushPhone[]; problem?: string };
const NOTHING_YET: PushMachine = {};

/**
 * The machines' `notifications.push` and `push.status` for a settings screen: one subscription and one read per machine,
 * dropped with the screen. Status has no topic, so it's read when a machine opens and at `refresh`.
 */
export function createPushOverview(host: Pick<HostDataSource, "call">, machines: MachineAccess, listTargets: () => readonly PushTarget[]) {
  type Held = { stop(): void; reads: number; writes: number };
  const held = new Map<string, Held>(), listeners = new Set<() => void>();
  let snapshot: Readonly<Record<string, PushMachine>> = {};
  function patch(environmentId: string, change: PushMachine) {
    if (!held.has(environmentId)) return;
    snapshot = { ...snapshot, [environmentId]: { ...snapshot[environmentId] ?? NOTHING_YET, ...change } };
    for (const listener of [...listeners]) listener();
  }
  async function read(environmentId: string) {
    const entry = held.get(environmentId);
    if (!entry || machines.status(environmentId).kind !== "open") return;
    const reading = ++entry.reads, abort = new AbortController(), timer = setTimeout(() => abort.abort(), PUSH_CALL_MS);
    try {
      const { phones } = await host.call("push.status", {}, { env: environmentId, signal: abort.signal });
      if (entry.reads === reading) patch(environmentId, { phones, problem: undefined });
    } catch (error) {
      if (entry.reads === reading && machines.status(environmentId).kind === "open") patch(environmentId, { problem: `Couldn’t read its phones: ${abort.signal.aborted ? "it didn’t answer" : failureText(error)}` });
    } finally { clearTimeout(timer); }
  }
  function hold(environmentId: string) {
    const entry: Held = { stop: () => {}, reads: 0, writes: 0 };
    held.set(environmentId, entry);
    const apply = (state: SettingsState) => { if (!entry.writes) patch(environmentId, { on: state.settings["notifications.push"] ?? true }); };
    const topic = machines.subscribe("settings", {}, { snapshot: apply, event: apply }, environmentId);
    const status = machines.subscribeStatus(environmentId, next => { if (next.kind === "open") void read(environmentId); });
    entry.stop = () => { topic.close(); status(); };
    void read(environmentId);
  }
  return {
    getSnapshot: () => snapshot,
    subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
    sync() {
      const targets = new Set(listTargets().map(target => target.environmentId));
      for (const [environmentId, entry] of held) if (!targets.has(environmentId)) {
        entry.stop(); held.delete(environmentId);
        const { [environmentId]: _gone, ...rest } = snapshot; snapshot = rest;
      }
      for (const environmentId of targets) if (!held.has(environmentId)) hold(environmentId);
    },
    /** Writes the machine's switch: the new value shows at once, and a refusal puts the machine's own back and says why. */
    async setOn(environmentId: string, on: boolean) {
      const entry = held.get(environmentId);
      if (!entry) return;
      const before = snapshot[environmentId]?.on;
      entry.writes++;
      patch(environmentId, { on, problem: undefined });
      try {
        const { saved } = await host.call("settings.set", { key: "notifications.push", value: on }, { env: environmentId });
        if (--entry.writes === 0 && saved.key === "notifications.push") patch(environmentId, { on: saved.value });
      } catch (error) {
        if (--entry.writes === 0) patch(environmentId, { on: before, problem: `Couldn’t change phone alerts: ${failureText(error)}` });
      }
    },
    refresh() { for (const environmentId of held.keys()) void read(environmentId); },
    dispose() { for (const entry of held.values()) entry.stop(); held.clear(); },
  };
}
export type PushOverview = ReturnType<typeof createPushOverview>;

/** Tells a machine to stop alerting this phone, before the phone forgets it. Best effort: the machine's own check finds a revoked device at its next send. */
export async function unregisterPush(host: Pick<HostDataSource, "call">, environmentId: string, signal: AbortSignal): Promise<void> {
  await host.call("push.unregister", {}, { env: environmentId, signal }).catch(() => undefined);
}
