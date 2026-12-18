import { cachedSubscribe, type Client, type Lease, type MachineAccess, type ReadState, type SessionRef, type Store } from "@minicode/client";
import type { HostSession, MinibotHome, MinibotProfile, MinibotProfileUpdateParams } from "@minicode/protocol";
import { homeState, resolveMachine, type AgentChoice, type HomeState, type MachinePreference, type MinibotCall } from "./home";
import { createBackgroundStops, type BackgroundStops, type BackgroundStopKeyStyle } from "./backgroundStops";

export interface LiveMinibotSource {
  client: Client;
  backgroundStops: BackgroundStops;
  machine: Store<ReadState<string | null>>;
  chooseMachine(environmentId: string | null): Promise<void>;
  home(environmentId: string): Lease<ReadState<HomeState>>;
  heldHomeState(environmentId: string): ReadState<HomeState> | undefined;
  ensureHome(environmentId: string, choice: AgentChoice): Promise<MinibotHome>;
  updateProfile(environmentId: string, patch: Omit<MinibotProfileUpdateParams, "app">): Promise<MinibotProfile>;
  /** Records that a session was shown and answers when, by the machine's clock. A failure answers nothing; the next showing repeats it. */
  markSeen(environmentId: string, projectId: string, sessionId: string): Promise<number | undefined>;
  holdOpen(slot: OpeningSlot, ref: SessionRef): void;
  showing(ref: SessionRef): () => void;
  holdChosenHome(listed: Store<readonly string[]>): () => void;
  dispose(): void;
}
export type OpeningSlot = "home" | "side";
type Subscription = ReturnType<MachineAccess["subscribe"]>;
type Home = { state: ReadState<HomeState>; refs: number; listeners: Set<() => void>; stop(): void };
type Opening = { ref: SessionRef; lease: Lease<ReadState<HostSession>> };
const sameRef = (a: SessionRef, b: SessionRef) => a.environmentId === b.environmentId && a.sessionId === b.sessionId;
const heldHome = (state: ReadState<HomeState>) => {
  const value = state.kind === "live" || state.kind === "stale" ? state.value : state.kind === "error" ? state.previous : undefined;
  return value?.kind === "ready" ? value.home : undefined;
};
const message = (error: unknown) => error instanceof Error ? error.message : String(error);

export function createMinibotSource({ client, machines, call, preference, backgroundStopKeyStyle }: { client: Client; machines: MachineAccess; call: MinibotCall; preference: MachinePreference; backgroundStopKeyStyle?: BackgroundStopKeyStyle }): LiveMinibotSource {
  const backgroundStops = createBackgroundStops({ client, machines, keyStyle: backgroundStopKeyStyle });
  let machine: ReadState<string | null> = { kind: "loading" };
  let current: string | null = null, disposed = false, version = 0;
  let queue = Promise.resolve();
  const listeners = new Set<() => void>(), homes = new Map<string, Home>(), ensures = new Map<string, Promise<MinibotHome>>();
  const abort = new AbortController();
  const openings = new Map<OpeningSlot, Opening>(), shown = new Map<string, number>();
  const shownKey = (ref: SessionRef) => JSON.stringify([ref.environmentId, ref.sessionId]);
  let chosenHomeHandedOff = () => {};
  const publish = (next: ReadState<string | null>) => {
    if (disposed) return;
    machine = next; for (const listener of [...listeners]) listener();
  };
  const disposedError = () => new Error("MiniBot source is disposed");
  function open(environmentId: string): Home {
    const created: Home = { state: { kind: "loading" }, refs: 0, listeners: new Set(), stop: () => {} };
    const set = (state: ReadState<HomeState>) => {
      if (disposed || homes.get(environmentId) !== created) return;
      created.state = state; for (const listener of [...created.listeners]) listener();
    };
    let failure: string | undefined, subscription: Subscription | undefined, generation = 0;
    let online = machines.status(environmentId).kind === "open";
    // An ended subscription is dropped and opened again when the machine next comes online, as the client's index lease does.
    const listen = () => {
      if (subscription || disposed) return;
      const owner = ++generation;
      let ended = false;
      const apply = (profile: MinibotProfile) => { if (owner === generation) { failure = undefined; set({ kind: "live", value: homeState(profile) }); } };
      const saved = (profile: MinibotProfile, savedAt: number) => {
        if (disposed || owner !== generation || created.state.kind !== "loading") return;
        created.state = { kind: "stale", value: homeState(profile), cause: "saved", savedAt };
        for (const listener of [...created.listeners]) listener();
      };
      const opened = cachedSubscribe(machines)("minibot.profile", {}, {
        snapshot: apply, event: apply, saved,
        error(wire) { if (owner === generation) failure = wire.message; },
        end(reason) {
          if (owner !== generation || reason === "unsubscribed") return;
          ended = true; subscription?.close(); subscription = undefined;
          if (reason === "environment_offline") online = false;
          if (reason === "environment_offline" && created.state.kind === "stale" && created.state.cause === "saved") return;
          const previous = created.state.kind === "live" || created.state.kind === "stale" ? created.state.value : undefined;
          set(reason === "environment_offline" && previous ? { kind: "stale", value: previous, cause: "offline" } : { kind: "error", message: failure ?? reason, ...(previous ? { previous } : {}) });
        },
      }, environmentId);
      if (ended) opened.close(); else subscription = opened;
    };
    const stopStatus = machines.subscribeStatus(environmentId, status => {
      const reopened = status.kind === "open" && !online;
      online = status.kind === "open";
      if (reopened) listen();
    });
    listen();
    created.stop = () => { generation++; stopStatus(); subscription?.close(); subscription = undefined; };
    return created;
  }
  const source: LiveMinibotSource = {
    client,
    backgroundStops,
    markSeen: (environmentId, projectId, sessionId) => call("sessions.markSeen", { projectId, sessionId }, environmentId).then(result => result.seenAt, () => undefined),
    machine: { getSnapshot: () => machine, subscribe(fn) { if (disposed) return () => {}; listeners.add(fn); return () => { listeners.delete(fn); }; } },
    chooseMachine(environmentId) {
      if (disposed) return Promise.reject(disposedError());
      version++;
      const next = queue.then(async () => {
        if (disposed) return;
        try {
          await preference.write(environmentId);
          if (disposed) return;
          current = environmentId; publish({ kind: "live", value: current });
        } catch (error) {
          publish({ kind: "error", message: message(error), previous: current });
          throw error;
        }
      });
      queue = next.catch(() => {}); return next;
    },
    home(environmentId) {
      if (disposed) throw disposedError();
      let entry = homes.get(environmentId);
      if (!entry) { entry = open(environmentId); homes.set(environmentId, entry); }
      const held = entry;
      held.refs++;
      let released = false;
      const own = new Set<() => void>();
      return {
        getSnapshot: () => held.state,
        subscribe(fn) { if (released) return () => {}; own.add(fn); held.listeners.add(fn); return () => { own.delete(fn); held.listeners.delete(fn); }; },
        release() {
          if (released) return;
          released = true;
          for (const listener of own) held.listeners.delete(listener);
          if (--held.refs || homes.get(environmentId) !== held) return;
          homes.delete(environmentId); held.stop(); held.listeners.clear();
        },
      };
    },
    heldHomeState: environmentId => disposed ? undefined : homes.get(environmentId)?.state,
    ensureHome(environmentId, choice) {
      if (disposed) return Promise.reject(disposedError());
      const running = ensures.get(environmentId);
      if (running) return running;
      const params = { harness: choice.harness, model: choice.model, modelSettings: choice.modelSettings, runtimeMode: choice.runtimeMode };
      const work: Promise<MinibotHome> = call("minibot.home.ensure", params, environmentId, abort.signal)
        .finally(() => { if (ensures.get(environmentId) === work) ensures.delete(environmentId); });
      ensures.set(environmentId, work); return work;
    },
    holdOpen(slot, ref) {
      if (disposed) return;
      const held = openings.get(slot);
      if (held && sameRef(held.ref, ref)) return;
      if (shown.has(shownKey(ref))) {
        if (held) { openings.delete(slot); held.lease.release(); }
        if (slot === "home") chosenHomeHandedOff();
        return;
      }
      openings.set(slot, { ref: { ...ref }, lease: client.sessions.acquire(ref, { view: "chat", retention: "opened" }) });
      held?.lease.release();
    },
    showing(ref) {
      const key = shownKey(ref);
      shown.set(key, (shown.get(key) ?? 0) + 1);
      for (const [slot, held] of [...openings]) if (sameRef(held.ref, ref)) {
        openings.delete(slot); held.lease.release();
        if (slot === "home") chosenHomeHandedOff();
      }
      let showingNow = true;
      return () => {
        if (!showingNow) return;
        showingNow = false;
        const left = (shown.get(key) ?? 1) - 1;
        if (left) shown.set(key, left); else shown.delete(key);
      };
    },
    holdChosenHome(listed) {
      if (disposed) return () => {};
      let home: { environmentId: string; lease: Lease<ReadState<HomeState>>; stop(): void } | undefined, stopped = false;
      const follow = () => {
        const ready = home && heldHome(home.lease.getSnapshot());
        if (home && ready) source.holdOpen("home", { environmentId: home.environmentId, sessionId: ready.sessionId });
      };
      const choose = () => {
        const chosen = machine.kind === "live" || machine.kind === "stale" ? machine.value : machine.kind === "error" ? machine.previous : undefined;
        const environmentId = chosen === undefined ? null : resolveMachine(chosen, listed.getSnapshot());
        if (stopped || home?.environmentId === environmentId) return;
        home?.stop();
        home = undefined;
        if (environmentId === null) return;
        const lease = source.home(environmentId), unsubscribe = lease.subscribe(follow);
        home = { environmentId, lease, stop: () => { unsubscribe(); lease.release(); } };
        follow();
      };
      const stopMachine = source.machine.subscribe(choose), stopListed = listed.subscribe(choose);
      const stop = () => {
        if (stopped) return;
        stopped = true; stopMachine(); stopListed(); home?.stop(); home = undefined;
        const held = openings.get("home");
        if (held) { openings.delete("home"); held.lease.release(); }
      };
      chosenHomeHandedOff = () => { stopped = true; stopMachine(); stopListed(); home?.stop(); home = undefined; };
      choose();
      return stop;
    },
    updateProfile(environmentId, patch) {
      if (disposed) return Promise.reject(disposedError());
      return call("minibot.profile.update", { ...patch }, environmentId, abort.signal);
    },
    dispose() {
      if (disposed) return;
      disposed = true; abort.abort();
      backgroundStops.dispose();
      for (const held of openings.values()) held.lease.release();
      openings.clear();
      for (const entry of homes.values()) { entry.stop(); entry.listeners.clear(); }
      homes.clear(); ensures.clear(); listeners.clear(); client.dispose();
    },
  };
  void preference.read().then(environmentId => {
    if (disposed || version) return;
    current = environmentId; publish({ kind: "live", value: current });
  }, error => { if (!disposed && !version) publish({ kind: "error", message: message(error), previous: null }); });
  return source;
}
