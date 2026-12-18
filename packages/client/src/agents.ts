import { watchAgents } from "@minicode/core";
import type { HostDataSource } from "@minicode/host";
import type { WatchedSessions } from "@minicode/protocol";
import type { Client, ClientOptions, Managed, ReadState, SessionRef } from "./types";

type Entry = { ref: SessionRef; state: ReadState<WatchedSessions>; refs: number; listeners: Set<() => void>; stop: () => void; cancel?: () => void };
export function createAgentStore(options: ClientOptions): Managed<Client["agents"]> {
  const entries = new Map<string, Entry>();
  let disposed = false;
  const keyOf = (ref: SessionRef) => JSON.stringify([ref.environmentId, ref.sessionId]);
  const close = (entry: Entry) => { entry.stop(); entry.cancel?.(); entry.listeners.clear(); };
  return {
    acquire(ref) {
      if (disposed) throw new Error("Client source is disposed");
      const key = keyOf(ref);
      let entry = entries.get(key);
      if (!entry) {
        entry = { ref: { ...ref }, state: { kind: "loading" }, refs: 0, listeners: new Set(), stop: () => {} };
        entries.set(key, entry);
        const created = entry;
        const live = () => !disposed && entries.get(key) === created;
        const publish = (state: ReadState<WatchedSessions>) => {
          if (!live()) return;
          if (state.kind === "live" && created.state.kind === "live" && JSON.stringify(state.value) === JSON.stringify(created.state.value)) return;
          created.state = state; created.cancel?.();
          created.cancel = options.notify(() => { for (const listener of [...created.listeners]) listener(); });
        };
        const source: HostDataSource = Object.create(options.host);
        source.subscribe = (topic, params, handlers) => options.machines.subscribe(topic, params, {
          ...handlers,
          end(reason) {
            if (!live() || reason === "unsubscribed") return;
            const previous = created.state.kind === "live" || created.state.kind === "stale" ? created.state.value : undefined;
            publish(previous ? { kind: "stale", value: previous, cause: "offline" } : { kind: "error", message: reason });
          },
        }, ref.environmentId);
        created.stop = watchAgents(source, ref.sessionId, value => publish({ kind: "live", value }), ref.environmentId);
      }
      const held = entry;
      held.refs++;
      let released = false;
      const listeners = new Set<() => void>();
      return {
        getSnapshot: () => held.state,
        subscribe(fn) { if (released) return () => {}; listeners.add(fn); held.listeners.add(fn); return () => { listeners.delete(fn); held.listeners.delete(fn); }; },
        release() {
          if (released) return;
          released = true;
          for (const listener of listeners) held.listeners.delete(listener);
          if (--held.refs || disposed || entries.get(key) !== held) return;
          entries.delete(key); close(held);
        },
      };
    },
    forgetMachine(environmentId) { for (const [key, entry] of entries) if (entry.ref.environmentId === environmentId) { entries.delete(key); close(entry); } },
    dispose() { if (disposed) return; disposed = true; for (const entry of entries.values()) close(entry); entries.clear(); },
  };
}
