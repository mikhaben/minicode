import { host, HostError, type CallOptions } from "@minicode/host";
import type { ClientDocument, SettingChange as DaemonSettingChange, SettingKey as DaemonSettingKey, SettingsState } from "@minicode/protocol";
import type { MachineSubscribe } from "./environments";

/**
 * Minicode's own settings, which the daemon never reads: kept in the app's `settings` client
 * document, each under its key (backend D331). Client documents never reach a machine through
 * another's daemon, so only a setting the app reads from the machine it is connected to belongs here.
 */
type AppSettingValues = {
  "notifications.enabled": boolean;
  "editor.formatOnSave": boolean;
  "editor.autosave": boolean;
};
type AppSettingKey = keyof AppSettingValues;
type AppSettingChange = { [K in AppSettingKey]: { key: K; value: AppSettingValues[K] } }[AppSettingKey];
const APP_SETTINGS_DOCUMENT = "settings";

/** A machine's settings: the daemon's, then Minicode's own. */
export type SettingValues = { [K in DaemonSettingKey]: Extract<DaemonSettingChange, { key: K }>["value"] } & AppSettingValues;
export type SettingKey = keyof SettingValues;
export type SettingChange = DaemonSettingChange | AppSettingChange;

export function defaultBackendSettings(): SettingValues {
  return {
    "worktrees.branchNamingMode": "static", "worktrees.branchPrefix": "mc", "worktrees.branchInstructions": "",
    "worktrees.deleteWithSession": false, "worktrees.deleteMerged": false, "worktrees.inactiveDays": null,
    "worktrees.settledDays": null, "worktrees.deleteUnchanged": false,
    "worktrees.keepLocalChanges": "uncommitted-changes", "worktrees.keepUnpushed": true,
    "providers.binaryPaths": {}, "providers.dataFolders": {}, "sessions.followUpBehavior": "steer",
    "sessions.idleCompaction": true,
    "sessions.autoResumeAtReset": false,
    "sessions.autoArchiveDays.minicode": null, "sessions.autoArchiveDays.minibot": 7,
    "models.defaults": { defaultModels: {}, defaultModelSettings: {} },
    "models.lastUsed": { settingsByHarness: {} },
    "models.favorites": [],
    "models.pickerHidden": [],
    "models.fallbacks": [],
    "providers.claudeHooks": true,
    "notifications.projects": {}, "notifications.catalog": [], "notifications.push": true,
    "notifications.enabled": false, "editor.formatOnSave": true, "editor.autosave": false,
    "accounts.labels": {},
    "accounts.autoRotate": { antigravity: false, claude: false, codex: false, opencode: false },
    "accounts.rotationExcluded": [],
    "inbox.scope": null,
    "accounts.manageCredentials": false,
    "agents.disableBuiltinSubagents": false,
    "machines.updateMode": "manual",
    "plugins.enabled": [], "plugins.settings": {},
    "jobs.slots": null,
    "jobs.battery": {},
    "jobs.acceptRemote": false,
    "agents.acceptRemote": false,
    "agents.remoteLimit": 1,
    "simulators.acceptRemote": false,
    "connections.allowLocal": false,
  };
}

export const AUTO_ARCHIVE_DAYS: readonly number[] = [1, 7, 30];
export function autoArchiveLabel(days: number | null): string {
  return days === null ? "Off" : `${days} ${days === 1 ? "day" : "days"}`;
}
export function autoArchiveChoices(current: number | null | undefined): (number | null)[] {
  const days = current === null || current === undefined || AUTO_ARCHIVE_DAYS.includes(current) ? AUTO_ARCHIVE_DAYS : [...AUTO_ARCHIVE_DAYS, current].sort((a, b) => a - b);
  return [null, ...days];
}

/** What a machine without a stored value reads; shared so repeated reads return the same object. */
const fallback = defaultBackendSettings();

const APP_KEYS: readonly AppSettingKey[] = ["notifications.enabled", "editor.formatOnSave", "editor.autosave"];
const isAppKey = (key: SettingKey): key is AppSettingKey => (APP_KEYS as readonly string[]).includes(key);
const isAppChange = (change: SettingChange): change is AppSettingChange => isAppKey(change.key);
const DAEMON_KEYS = (Object.keys(fallback) as SettingKey[]).filter((key): key is DaemonSettingKey => !isAppKey(key));

/** One machine's settings. Revisions and pending writes belong to that machine's settings service. */
type EnvSettingsState = {
  confirmed: SettingValues;
  values: SettingValues;
  revisions: Map<DaemonSettingKey, number>;
  /** When the settings document the values came from was written; -1 before one arrived. */
  documentAt: number;
  pending: Map<SettingKey, SettingChange>;
  writes: Promise<void>;
  /** Bumped by every topic item and save, so a key read that started earlier is dropped. */
  activity: number;
  /** The machine's subscription ended; values stay as they were last confirmed. */
  stale: boolean;
  /** Keys whose value came from the machine: a snapshot, a key read or a save's receipt. */
  loaded: Set<SettingKey>;
};

/** Keyed by environment id; "" is the machine a call without `env` reaches. */
const machines = new Map<string, EnvSettingsState>();
const listeners = new Map<string, Map<SettingKey, Set<() => void>>>();
const errorListeners = new Set<(error: unknown) => void>();
const machineKey = (env: string | undefined) => env ?? "";
const callOptions = (env: string | undefined): CallOptions | undefined => env === undefined ? undefined : { env };

function machine(env: string | undefined): EnvSettingsState {
  const key = machineKey(env);
  let state = machines.get(key);
  if (!state) {
    state = {
      confirmed: defaultBackendSettings(), values: defaultBackendSettings(),
      revisions: new Map(), documentAt: -1, pending: new Map(), writes: Promise.resolve(), activity: 0, stale: false, loaded: new Set(),
    };
    machines.set(key, state);
  }
  return state;
}
/** A read, save or topic item begun before the machine was forgotten applies to nothing. */
const current = (env: string | undefined, state: EnvSettingsState) => machines.get(machineKey(env)) === state;

function publish(env: string | undefined, previous: SettingValues, next: SettingValues) {
  for (const [key, subscribers] of listeners.get(machineKey(env)) ?? []) {
    if (JSON.stringify(previous[key]) !== JSON.stringify(next[key]))
      for (const listener of subscribers) listener();
  }
}

/** Records keys as loaded from the machine and tells their subscribers, whose controls may now write. */
function markLoaded(env: string | undefined, state: EnvSettingsState, keys: Iterable<SettingKey>) {
  for (const key of keys) {
    if (state.loaded.has(key)) continue;
    state.loaded.add(key);
    for (const listener of listeners.get(machineKey(env))?.get(key) ?? []) listener();
  }
}

/** What a machine's settings read: the confirmed values with the unsaved edits over them. */
export function pendingSettingValues(confirmed: SettingValues, pending: Iterable<SettingChange>): SettingValues {
  const next = { ...confirmed };
  for (const change of pending) Object.assign(next, { [change.key]: change.value });
  return next;
}

function render(env: string | undefined, state: EnvSettingsState) {
  const next = pendingSettingValues(state.confirmed, state.pending.values());
  const previous = state.values;
  state.values = next;
  publish(env, previous, next);
}

/** Takes a daemon setting unless a newer revision of the key came first. */
export function acceptSettingChange(state: { confirmed: SettingValues; revisions: Map<DaemonSettingKey, number> }, change: DaemonSettingChange, revision: number) {
  if (revision < (state.revisions.get(change.key) ?? -1)) return;
  state.revisions.set(change.key, revision);
  Object.assign(state.confirmed, { [change.key]: structuredClone(change.value) });
}

function snapshot(env: string | undefined, state: EnvSettingsState, data: SettingsState) {
  state.activity++;
  state.stale = false;
  for (const change of snapshotSettingChanges(data)) acceptSettingChange(state, change, data.revision);
  render(env, state);
  markLoaded(env, state, DAEMON_KEYS);
}

/** Every daemon setting a `settings` topic item holds, a key it lacks reading its default. */
export function snapshotSettingChanges(data: SettingsState): DaemonSettingChange[] {
  const next = { ...defaultBackendSettings(), ...data.settings };
  return DAEMON_KEYS.map((key) => ({ key, value: next[key] }) as DaemonSettingChange);
}

/** The app's settings a stored document holds; a key it lacks, or holds with another type, reads its default. */
export function appSettings(value: unknown): AppSettingValues {
  const stored = value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};
  const flag = (key: AppSettingKey) => {
    const held = stored[key];
    return typeof held === "boolean" ? held : fallback[key];
  };
  return {
    "notifications.enabled": flag("notifications.enabled"),
    "editor.formatOnSave": flag("editor.formatOnSave"),
    "editor.autosave": flag("editor.autosave"),
  };
}

/** Takes the machine's settings document, from its topic or a save's receipt, unless a newer one came first. */
function acceptDocument(env: string | undefined, state: EnvSettingsState, document: Pick<ClientDocument, "value" | "updatedAt">) {
  const at = document.updatedAt ?? 0;
  if (at < state.documentAt) return;
  state.documentAt = at;
  Object.assign(state.confirmed, appSettings(document.value));
  render(env, state);
  markLoaded(env, state, APP_KEYS);
}

/** Saves one of the app's settings as its entry of the machine's settings document. */
async function saveAppSetting(env: string | undefined, state: EnvSettingsState, change: AppSettingChange) {
  const saved = await host.call("client.document.update", { key: APP_SETTINGS_DOCUMENT, entry: change.key, value: change.value }, callOptions(env));
  if (current(env, state)) acceptDocument(env, state, saved);
}

/**
 * Whether the key's value came from the machine. Every setting is saved whole, so an edit made
 * before then would replace the machine's stored value with the defaults plus the edit.
 */
export function backendSettingLoaded(key: SettingKey, env?: string): boolean {
  return machines.get(machineKey(env))?.loaded.has(key) ?? false;
}

/** Why an edit of a key whose value hasn't come from the machine yet is refused. */
function unloaded(state: EnvSettingsState, change: SettingChange): HostError | null {
  return state.loaded.has(change.key)
    ? null
    : new HostError(`The machine's ${change.key} hasn't loaded yet, so it can't be changed.`);
}

export function readBackendSetting<K extends SettingKey>(key: K, env?: string): SettingValues[K] {
  return (machines.get(machineKey(env))?.values ?? fallback)[key];
}

export function subscribeBackendSetting(key: SettingKey, listener: () => void, env?: string): () => void {
  const byKey = listeners.get(machineKey(env)) ?? new Map<SettingKey, Set<() => void>>();
  listeners.set(machineKey(env), byKey);
  const subscribers = byKey.get(key) ?? new Set<() => void>();
  byKey.set(key, subscribers);
  subscribers.add(listener);
  return () => { subscribers.delete(listener); };
}

/** True while the machine's settings topic is down; its last values stay readable. */
export function backendSettingsStale(env?: string): boolean {
  return machines.get(machineKey(env))?.stale ?? false;
}

export function onBackendSettingsError(listener: (error: unknown) => void): () => void {
  errorListeners.add(listener);
  return () => { errorListeners.delete(listener); };
}

/** Follows one machine's `settings` topic through the app's `subscribe`, which reopens it when the machine returns. */
export function attachBackendSettings(env: string | undefined, subscribe: MachineSubscribe): () => void {
  const state = machine(env);
  const apply = (data: SettingsState) => { if (current(env, state)) snapshot(env, state, data); };
  const receive = (document: ClientDocument) => { if (current(env, state)) acceptDocument(env, state, document); };
  const end = () => { if (current(env, state)) state.stale = true; };
  const savedSettings = (data: SettingsState) => {
    if (!current(env, state) || state.loaded.size) return;
    for (const change of snapshotSettingChanges(data)) Object.assign(state.confirmed, { [change.key]: structuredClone(change.value) });
    state.stale = true;
    render(env, state);
  };
  const savedDocument = (document: ClientDocument) => {
    if (!current(env, state) || state.documentAt >= 0) return;
    Object.assign(state.confirmed, appSettings(document.value));
    state.stale = true;
    render(env, state);
  };
  const subscription = subscribe("settings", {}, { snapshot: apply, event: apply, end, saved: savedSettings }, env);
  const appDocument = subscribe("client.document", { key: APP_SETTINGS_DOCUMENT }, { snapshot: receive, event: receive, end, saved: savedDocument }, env);
  return () => { subscription.close(); appDocument.close(); };
}

/** Drops a machine's values, revisions and unsaved edits once its pairing ends or it is forgotten (root D18). */
export function forgetBackendSettings(env: string | undefined): void {
  const state = machines.get(machineKey(env));
  if (!state) return;
  machines.delete(machineKey(env));
  publish(env, state.values, fallback);
}

export async function primeBackendSettings(env: string | undefined): Promise<void> {
  const state = machine(env);
  const started = state.activity;
  const [result, document] = await Promise.all([
    host.call("settings.get", { keys: DAEMON_KEYS }, callOptions(env)),
    host.call("client.document.get", { key: APP_SETTINGS_DOCUMENT }, callOptions(env)),
  ]);
  if (!current(env, state)) return;
  acceptDocument(env, state, document);
  // A key read has no revision; a topic item or a save received meanwhile is newer.
  if (started !== state.activity) return;
  for (const change of result.values) Object.assign(state.confirmed, { [change.key]: change.value });
  render(env, state);
  markLoaded(env, state, result.values.map((change) => change.key));
}

/** Saves and waits for the receipt; a key that hasn't loaded from the machine rejects without a call. */
export async function writeBackendSetting(change: SettingChange, env?: string): Promise<void> {
  const state = machine(env);
  const refused = unloaded(state, change);
  if (refused) throw refused;
  if (isAppChange(change)) return saveAppSetting(env, state, change);
  state.activity++;
  const result = await host.call("settings.set", change, callOptions(env));
  if (!current(env, state)) return;
  state.activity++;
  acceptSettingChange(state, result.saved, result.revision);
  render(env, state);
}

/**
 * Publishes the edit immediately and serializes saves per machine so rapid edits keep their order.
 * An edit of a key whose value hasn't loaded from the machine yet changes nothing and sends
 * nothing, since the whole value would replace the machine's: it reaches `onBackendSettingsError`
 * and the returned promise resolves. A failed save
 * rolls back and reaches `onBackendSettingsError`; the returned promise settles when the save has
 * and never rejects.
 */
export function saveBackendSetting(change: SettingChange, env?: string): Promise<void> {
  const state = machine(env);
  const refused = unloaded(state, change);
  if (refused) {
    if (current(env, state)) for (const listener of errorListeners) listener(refused);
    return Promise.resolve();
  }
  state.activity++;
  const edit = structuredClone(change);
  state.pending.set(edit.key, edit);
  render(env, state);
  state.writes = state.writes.then(async () => {
    if (!current(env, state)) return;
    try {
      if (isAppChange(edit)) { await saveAppSetting(env, state, edit); return; }
      const result = await host.call("settings.set", edit, callOptions(env));
      if (!current(env, state)) return;
      state.activity++;
      acceptSettingChange(state, result.saved, result.revision);
    } catch (error) {
      if (current(env, state)) for (const listener of errorListeners) listener(error);
    } finally {
      if (state.pending.get(edit.key) === edit) state.pending.delete(edit.key);
      if (current(env, state)) render(env, state);
    }
  });
  return state.writes;
}
