import { defaultBackendSettings, type SettingChange, type SettingKey, type SettingValues } from "./settings";

/** In-memory settings transport for presentation tests, one value set per machine ("" is this computer). */
const machines = new Map<string, SettingValues>();
const listeners = new Map<string, Map<SettingKey, Set<() => void>>>();
/** Keys whose value hasn't loaded from the machine yet. */
const unloaded = new Map<string, Set<SettingKey>>();
function values(env: string | undefined): SettingValues {
  const key = env ?? "";
  let found = machines.get(key);
  if (!found) { found = defaultBackendSettings(); machines.set(key, found); }
  return found;
}
export const settingsFixture = {
  reset() { machines.clear(); unloaded.clear(); },
  /** The machine's value of the key hasn't loaded yet. */
  unload(key: SettingKey, env?: string) {
    const keys = unloaded.get(env ?? "") ?? new Set<SettingKey>();
    keys.add(key);
    unloaded.set(env ?? "", keys);
  },
  backendSettingLoaded: (key: SettingKey, env?: string) => !unloaded.get(env ?? "")?.has(key),
  seed<K extends SettingKey>(key: K, value: SettingValues[K], env?: string) {
    Object.assign(values(env), { [key]: structuredClone(value) });
  },
  readBackendSetting: <K extends SettingKey>(key: K, env?: string) => values(env)[key],
  saveBackendSetting(change: SettingChange, env?: string) {
    Object.assign(values(env), { [change.key]: structuredClone(change.value) });
    for (const listener of listeners.get(env ?? "")?.get(change.key) ?? []) listener();
  },
  subscribeBackendSetting(key: SettingKey, listener: () => void, env?: string) {
    const byKey = listeners.get(env ?? "") ?? new Map<SettingKey, Set<() => void>>();
    listeners.set(env ?? "", byKey);
    const subscribers = byKey.get(key) ?? new Set<() => void>();
    byKey.set(key, subscribers);
    subscribers.add(listener);
    return () => { subscribers.delete(listener); };
  },
};
