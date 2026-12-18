import { host, type Subscription } from "@minicode/host";
import type { HostModelCatalog, ModelsChanged } from "@minicode/protocol";
import type { MachineSubscribe } from "./environments";
import { HARNESSES, type HarnessId } from "./labels";

export type ModelCatalogPhase = { kind: "idle" | "loading" | "ready" | "failed" };
export type ModelCatalogState = {
  kind: "idle" | "loading" | "ready";
  providers: Record<HarnessId, ModelCatalogPhase>;
  catalog: HostModelCatalog;
  readErrors?: Record<string, string>;
  savedAt?: number;
};

const emptyState = (): ModelCatalogState => ({
  kind: "idle",
  providers: { claude: { kind: "idle" }, codex: { kind: "idle" }, opencode: { kind: "idle" }, pi: { kind: "idle" }, antigravity: { kind: "idle" } },
  catalog: { models: {}, errors: {} },
});

type WatchConnection = (changed: (online: boolean) => void) => () => void;
type Read = (env: string | undefined, projectId: string | undefined, harness: HarnessId) => Promise<HostModelCatalog>;
type Saved = (env: string | undefined, projectId: string | undefined, harness: HarnessId) => { value: HostModelCatalog; savedAt: number } | undefined;

function savedState(env: string | undefined, projectId: string | undefined, saved: Saved | undefined): { state: ModelCatalogState; harnesses: Set<HarnessId> } {
  const state = emptyState(), harnesses = new Set<HarnessId>();
  for (const harness of HARNESSES) {
    const hit = saved?.(env, projectId, harness), models = hit?.value.models[harness];
    if (!hit || !models) continue;
    state.catalog.models[harness] = models;
    state.savedAt = Math.min(state.savedAt ?? hit.savedAt, hit.savedAt);
    harnesses.add(harness);
  }
  return { state, harnesses };
}

export function createModelCatalogStore(read: Read = (env, projectId, harness) =>
  host.call("models.list", { projectId, harnesses: [harness] }, env === undefined ? undefined : { env }), saved?: Saved) {
  type Scope = ReturnType<typeof makeScope>;
  type Machine = {
    scopes: Map<string, Scope>; online: boolean; ready: boolean; epoch: number;
    subscription?: Subscription; stop?: () => void; attached: boolean;
  };
  const machines = new Map<string, Machine>();
  const machine = (env: string | undefined) => {
    const key = env ?? "";
    let entry = machines.get(key);
    if (!entry) {
      entry = { scopes: new Map(), online: false, ready: false, epoch: 0, attached: false };
      machines.set(key, entry);
    }
    return entry;
  };

  function makeScope(env: string | undefined, projectId: string | undefined, owner: Machine) {
    const seeded = savedState(env, projectId, saved);
    let state = seeded.state;
    const savedHarnesses = seeded.harnesses;
    let active = false;
    const listeners = new Set<() => void>();
    const running = new Map<HarnessId, Promise<void>>();
    const dirty = new Set<HarnessId>();
    const notify = () => { for (const listener of listeners) listener(); };
    const publish = (harness: HarnessId, kind: ModelCatalogPhase["kind"], catalog = state.catalog, readError?: string) => {
      if (catalog !== state.catalog && JSON.stringify(catalog) === JSON.stringify(state.catalog)) catalog = state.catalog;
      if (state.providers[harness].kind === kind && catalog === state.catalog && state.readErrors?.[harness] === readError) return;
      const providers = { ...state.providers, [harness]: { kind } };
      const readErrors = { ...state.readErrors };
      if (readError !== undefined) readErrors[harness] = readError;
      else delete readErrors[harness];
      if (kind === "ready" || kind === "failed") savedHarnesses.delete(harness);
      const savedAt = savedHarnesses.size ? state.savedAt : undefined;
      state = { kind: HARNESSES.some(id => providers[id].kind === "idle" || providers[id].kind === "loading") ? "loading" : "ready", providers, catalog,
        ...(Object.keys(readErrors).length ? { readErrors } : {}), ...(savedAt === undefined ? {} : { savedAt }) };
      notify();
    };
    const one = (harness: HarnessId, refresh: boolean): Promise<void> => {
      if (!owner.online || !owner.ready) return Promise.resolve();
      const pending = running.get(harness);
      if (pending) return pending;
      if (!refresh && state.providers[harness].kind !== "idle") return Promise.resolve();
      const epoch = owner.epoch;
      if (state.providers[harness].kind !== "ready" && !state.catalog.errors[harness]) publish(harness, "loading");
      const request = read(env, projectId, harness).then(result => {
        if (owner.epoch !== epoch || dirty.has(harness)) return;
        const errors = { ...state.catalog.errors };
        if (result.errors[harness]) errors[harness] = result.errors[harness];
        else delete errors[harness];
        // A failed daemon refresh still answers the list it kept beside the error.
        const kept = result.models[harness] ?? (result.errors[harness] ? state.catalog.models[harness] : undefined);
        const models = { ...state.catalog.models };
        if (kept) models[harness] = kept;
        else delete models[harness];
        publish(harness, result.errors[harness] ? "failed" : "ready", { models, errors });
      }, error => {
        if (owner.epoch !== epoch || dirty.has(harness)) return;
        if (state.providers[harness].kind === "ready" || state.catalog.errors[harness]) return;
        const errors = { ...state.catalog.errors };
        delete errors[harness];
        publish(harness, "failed", { ...state.catalog, errors }, error instanceof Error ? error.message : String(error));
      }).finally(() => {
        if (running.get(harness) !== request) return;
        running.delete(harness);
        if (dirty.delete(harness)) void one(harness, true);
        notify();
      });
      running.set(harness, request);
      return request;
    };
    return {
      getSnapshot: () => state,
      subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
      load(harnesses: readonly HarnessId[] = HARNESSES, refresh = false): Promise<void> {
        active = true;
        if (!refresh && harnesses.every(id => state.providers[id].kind === "ready" || state.providers[id].kind === "failed"))
          return Promise.resolve();
        if (!owner.ready) return new Promise(resolve => {
          for (const harness of harnesses) if (state.providers[harness].kind === "idle") publish(harness, "loading");
          const done = () => {
            if (!harnesses.every(id => !running.has(id) && (state.providers[id].kind === "ready" || state.providers[id].kind === "failed"))) return;
            listeners.delete(done); resolve();
          };
          listeners.add(done);
        });
        return Promise.all(harnesses.map(harness => one(harness, refresh))).then(() => undefined);
      },
      changed(harnesses: readonly HarnessId[]) {
        if (!active) return;
        for (const harness of harnesses) {
          if (running.has(harness)) dirty.add(harness);
          else void one(harness, true);
        }
      },
      disconnected(forget = false) {
        running.clear(); dirty.clear();
        if (forget) { state = emptyState(); savedHarnesses.clear(); notify(); }
      },
    };
  }

  return {
    scope(env: string | undefined, projectId?: string) {
      const owner = machine(env);
      const key = projectId ?? "";
      let scope = owner.scopes.get(key);
      if (!scope) { scope = makeScope(env, projectId, owner); owner.scopes.set(key, scope); }
      return scope;
    },
    attach(env: string | undefined, subscribe: MachineSubscribe, watch: WatchConnection) {
      const owner = machine(env);
      if (owner.attached) return;
      owner.attached = true;
      owner.stop = watch(online => {
        if (online === owner.online) return;
        owner.online = online; owner.ready = false; owner.epoch++;
        owner.subscription?.close(); owner.subscription = undefined;
        for (const scope of owner.scopes.values()) scope.disconnected();
        if (!online) return;
        const epoch = owner.epoch;
        const receive = ({ harnesses }: ModelsChanged) => {
          if (owner.epoch !== epoch) return;
          const wanted = owner.ready ? HARNESSES.filter(id => harnesses.includes(id)) : HARNESSES;
          owner.ready = true;
          for (const scope of owner.scopes.values()) scope.changed(wanted);
        };
        owner.subscription = subscribe("models.changed", {}, {
          snapshot: receive, event: receive,
          error(error) { if (error.code === "not_found") receive({ harnesses: [] }); },
          end() { if (!owner.ready) receive({ harnesses: [] }); },
        }, env);
      });
    },
    forget(env: string | undefined) {
      const owner = machines.get(env ?? "");
      if (!owner) return;
      owner.epoch++; owner.online = false; owner.ready = false;
      owner.stop?.(); owner.subscription?.close();
      machines.delete(env ?? "");
      for (const scope of owner.scopes.values()) scope.disconnected(true);
    },
    forgetAll() { for (const env of machines.keys()) this.forget(env || undefined); },
  };
}

export const modelCatalogs = createModelCatalogStore();
