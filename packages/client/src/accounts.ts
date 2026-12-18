import { forgetAccounts, LOGIN_PROVIDERS, loginUsageSources, readAccounts, subscribeAccounts, usageSourceKey, watchAccounts, watchUsage, type MachineSubscribe } from '@minicode/core';
import type { UsageSource } from '@minicode/protocol';
import { cachedSubscribe } from './caches';
import type { MachineAccess } from './types';

export type AccountBindings = ReturnType<typeof createAccountBindings>;
export function createAccountBindings(machines: MachineAccess, coreKey: (environmentId: string) => string | undefined) {
  type Hold = { owners: number; stop(): void };
  const status = new Map<string, Hold>(), usage = new Map<string, Hold>();
  const acquired = new Map<string, string | undefined>();
  let disposed = false;
  function hold(env: string, holds: Map<string, Hold>, start: (key: string | undefined, subscribe: MachineSubscribe) => () => void) {
    if (disposed) throw new Error('Account bindings are disposed');
    const key = coreKey(env); acquired.set(env, key);
    let held = holds.get(env);
    if (!held) {
      const through = cachedSubscribe(machines, env);
      const subscribe: MachineSubscribe = (topic, params, handlers) => through(topic, params, handlers, env);
      held = { owners: 0, stop: start(key, subscribe) }; holds.set(env, held);
    }
    const owned = held; owned.owners++;
    let released = false;
    return () => {
      if (released) return; released = true;
      if (--owned.owners === 0 && holds.get(env) === owned) { holds.delete(env); owned.stop(); }
    };
  }
  function stop(env: string) {
    for (const holds of [usage, status]) { const held = holds.get(env); holds.delete(env); held?.stop(); }
  }
  const bindings = {
    holdStatus(env: string) {
      return hold(env, status, (key, subscribe) => {
        const releases = LOGIN_PROVIDERS.map(provider => watchAccounts(key, provider, subscribe));
        return () => { for (const release of releases) release(); };
      });
    },
    holdUsage(env: string) {
      return hold(env, usage, (key, subscribe) => {
        const sources = new Map<string, () => void>();
        function follow() {
          const wanted = new Map<string, UsageSource>();
          const entries = readAccounts(key);
          for (const provider of LOGIN_PROVIDERS)
            for (const source of loginUsageSources(provider, entries[provider]?.snapshot)) wanted.set(usageSourceKey(source), source);
          for (const [id, release] of sources) if (!wanted.has(id)) { sources.delete(id); release(); }
          for (const [id, source] of wanted) if (!sources.has(id)) sources.set(id, watchUsage(key, source, subscribe));
        }
        follow(); const unsubscribe = subscribeAccounts(follow);
        return () => { unsubscribe(); for (const release of sources.values()) release(); sources.clear(); };
      });
    },
    holdMachine(env: string) {
      const status = bindings.holdStatus(env), usage = bindings.holdUsage(env);
      return () => { usage(); status(); };
    },
    forgetMachine(env: string) { if (disposed) return; stop(env); forgetAccounts(acquired.has(env) ? acquired.get(env) : coreKey(env)); acquired.delete(env); },
    dispose() {
      if (disposed) return; disposed = true;
      for (const env of acquired.keys()) stop(env);
      for (const key of new Set(acquired.values())) forgetAccounts(key);
      acquired.clear();
    },
  };
  return bindings;
}
