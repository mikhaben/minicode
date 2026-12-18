import { createContext, createElement, useContext, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { BackendStatus } from "@minicode/protocol";
import { createMachinePanel, type MachinePanel, type MachinePanelState } from "./machines";
import { createPushOverview, type PushMachine, type PushOverview, type PushTarget } from "./pushTokens";
import type { Client, ClientOptions, MachineAccess, Store } from "./types";

const Context = createContext<Client | null>(null);
export function ClientProvider({ client, children }: { client: Client; children: ReactNode }) {
  return createElement(Context.Provider, { value: client }, children);
}
export function useClient(): Client {
  const client = useContext(Context);
  if (!client) throw new Error("ClientProvider is missing");
  return client;
}
export function useStoreSelector<T, S>(store: Store<T>, select: (value: T) => S, equal: (a: S, b: S) => boolean = Object.is): S {
  const memo = useRef<{ store: Store<T>; state: T; select: typeof select; equal: typeof equal; value: S }>(undefined);
  return useSyncExternalStore(store.subscribe, () => {
    const state = store.getSnapshot(), old = memo.current;
    if (old && old.store === store && old.state === state && old.select === select && old.equal === equal) return old.value;
    const value = select(state);
    memo.current = { store, state, select, equal, value: old && old.store === store && equal(old.value, value) ? old.value : value };
    return memo.current.value;
  });
}

const emptyPanel: MachinePanelState = { online: false, samples: [], openedAt: 0, readAt: 0, busy: false };
const noPanel = { subscribe: () => () => {}, getSnapshot: () => emptyPanel };
/** One machine's panel, held while mounted; without a host or machine access there is none. */
export function useMachinePanel(host: ClientOptions["host"] | undefined, machines: MachineAccess | undefined, environmentId: string) {
  const [held, setHeld] = useState<{ host: typeof host; machines: typeof machines; environmentId: string; panel: MachinePanel }>();
  useEffect(() => {
    if (!host || !machines) return;
    const panel = createMachinePanel(host, machines, environmentId);
    setHeld({ host, machines, environmentId, panel });
    return () => panel.dispose();
  }, [host, machines, environmentId]);
  const panel = held && held.host === host && held.machines === machines && held.environmentId === environmentId ? held.panel : undefined;
  const state = useSyncExternalStore((panel ?? noPanel).subscribe, (panel ?? noPanel).getSnapshot);
  return { panel, state };
}

const NO_PUSH: Readonly<Record<string, PushMachine>> = {};
const noOverview = () => () => {};
/** The machines' phone alerts while mounted; a screen drops its subscriptions with it, and `targets` may change under it. */
export function usePushOverview(host: ClientOptions["host"] | undefined, machines: MachineAccess | undefined, targets: readonly PushTarget[]) {
  const latest = useRef(targets);
  useEffect(() => { latest.current = targets; });
  const [overview, setOverview] = useState<PushOverview>();
  useEffect(() => {
    if (!host || !machines) return;
    const created = createPushOverview(host, machines, () => latest.current);
    created.sync();
    setOverview(created);
    return () => { setOverview(undefined); created.dispose(); };
  }, [host, machines]);
  const key = targets.map(target => target.environmentId).join("\n");
  useEffect(() => { overview?.sync(); }, [overview, key]);
  return { overview, state: useSyncExternalStore(overview?.subscribe ?? noOverview, overview?.getSnapshot ?? (() => NO_PUSH)) };
}

/** The name and icon a machine gave itself (`backend.status`), while mounted; both absent until it says them. */
export function useMachineIdentity(machines: MachineAccess | undefined, environmentId: string | undefined): { name?: string; icon?: string } {
  const [held, setHeld] = useState<{ key: string; value: Pick<BackendStatus, "name" | "icon"> }>();
  useEffect(() => {
    if (!machines || !environmentId) return;
    const receive = (value: BackendStatus) => setHeld(current => current?.key === environmentId && current.value.name === value.name && current.value.icon === value.icon ? current : { key: environmentId, value: { name: value.name, icon: value.icon } });
    const subscription = machines.subscribe("backend.status", {}, { snapshot: receive, event: receive }, environmentId);
    return () => subscription.close();
  }, [machines, environmentId]);
  const value = held && held.key === environmentId ? held.value : undefined;
  return { ...(value?.name ? { name: value.name } : {}), ...(value?.icon ? { icon: value.icon } : {}) };
}
