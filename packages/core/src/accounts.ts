import type { Subscription, SubscriptionHandlers } from "@minicode/host";
import type { AccountProvider, AccountsSnapshot, EndReason, SignInProgress, UsageReport, UsageResult, UsageSource } from "@minicode/protocol";
import type { MachineSubscribe } from "./environments";
import { HARNESS_TITLE } from "./labels";
import { usageSourceKey } from "./loginUsage";

/**
 * One provider's places and pool records on a machine; `error` is the last failed read or topic
 * end, and `reason` that end's reason, for a client's plain words.
 */
export type AccountsEntry = { snapshot: AccountsSnapshot | undefined; error: string | null; reason?: EndReason; savedAt?: number };
export type HeldUsage = UsageReport & { savedAt?: number };
export type AccountsEntries = Partial<Record<AccountProvider, AccountsEntry>>;

/** One machine's account state; each field is replaced on change, so a read returns the same object until then. */
type MachineAccounts = {
  accounts: AccountsEntries;
  /** The usage the machine served, by `usageSourceKey`. */
  usage: Readonly<Record<string, HeldUsage>>;
  /** Each provider's latest sign-in progress from the machine's `accounts.signin` topic. */
  signIns: Partial<Record<AccountProvider, SignInProgress | null>>;
};
type Watch = { machine: string; owners: number; subscription?: Subscription };

/** Keyed by environment id; "" is the machine a call without `env` reaches. */
const machines = new Map<string, MachineAccounts>();
const watches = new Map<string, Watch>();
const accountListeners = new Set<() => void>();
const usageListeners = new Set<() => void>();
const signInListeners = new Set<() => void>();
const noAccounts: AccountsEntries = {};
const noSignIns: Partial<Record<AccountProvider, SignInProgress | null>> = {};
const noUsage: Readonly<Record<string, HeldUsage>> = {};
const machineKey = (env: string | undefined) => env ?? "";

function machine(env: string | undefined): MachineAccounts {
  const key = machineKey(env);
  let state = machines.get(key);
  if (!state) { state = { accounts: noAccounts, usage: noUsage, signIns: noSignIns }; machines.set(key, state); }
  return state;
}

function notify(listeners: Set<() => void>) { for (const listener of listeners) listener(); }

function putAccounts(state: MachineAccounts, provider: AccountProvider, entry: AccountsEntry) {
  state.accounts = { ...state.accounts, [provider]: entry };
  notify(accountListeners);
}

export function readAccounts(env?: string): AccountsEntries {
  return machines.get(machineKey(env))?.accounts ?? noAccounts;
}

const listenTo = (listeners: Set<() => void>) => (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};

export const subscribeAccounts = listenTo(accountListeners);

/** The usage one machine served, keyed by `usageSourceKey`. */
export function readUsage(env?: string): Readonly<Record<string, HeldUsage>> {
  return machines.get(machineKey(env))?.usage ?? noUsage;
}

export const subscribeUsage = listenTo(usageListeners);

/**
 * Writes into one machine's state as it is now. Once the machine is forgotten, a read that started
 * earlier and finishes through this writer changes nothing.
 */
export type AccountStoreWriter = {
  setAccounts(provider: AccountProvider, entry: AccountsEntry): void;
  /** The source's usage, or none: `null` drops what was kept. */
  setUsage(source: UsageSource, report: UsageReport | null): void;
};
function mergeUsage(held: HeldUsage | undefined, incoming: UsageReport): UsageReport {
  const previous = held && withoutSavedAt(held);
  if (!previous || previous.identityKey !== incoming.identityKey) return incoming;
  if (!incoming.windows.length && incoming.fetchedAt == null && incoming.failure &&
    ["notSignedIn", "signInExpired", "noSubscription", "creditsExhausted", "notReported", "cliNotInstalled"].includes(incoming.failure.reason)) return incoming;
  const sameWindow = (a: UsageReport["windows"][number], b: UsageReport["windows"][number]) => a.kind === b.kind && a.model === b.model;
  const observed = (window: UsageReport["windows"][number], report: UsageReport) => window.observedAt ?? report.fetchedAt ?? -Infinity;
  const windows = incoming.windows.map(window => {
    const old = previous.windows.find(candidate => sameWindow(candidate, window));
    return old && observed(old, previous) > observed(window, incoming) ? old : window;
  });
  for (const old of previous.windows) {
    if (!windows.some(window => sameWindow(window, old)) && observed(old, previous) > (incoming.fetchedAt ?? -Infinity)) windows.push(old);
  }
  const metadata = (previous.fetchedAt ?? -Infinity) > (incoming.fetchedAt ?? -Infinity) ? previous : incoming;
  return { ...metadata, windows };
}

function withoutSavedAt(held: HeldUsage): UsageReport {
  const { savedAt: _savedAt, ...report } = held;
  return report;
}

export function accountStoreWriter(env?: string): AccountStoreWriter {
  const state = machine(env);
  const current = () => machines.get(machineKey(env)) === state;
  return {
    setAccounts(provider, entry) { if (current()) putAccounts(state, provider, entry); },
    setUsage(source, report) {
      if (!current()) return;
      const key = usageSourceKey(source);
      if (report) state.usage = { ...state.usage, [key]: mergeUsage(state.usage[key], report) };
      else if (key in state.usage) {
        const { [key]: _dropped, ...rest } = state.usage;
        state.usage = rest;
      } else return;
      notify(usageListeners);
    },
  };
}

/**
 * Follows a machine's `accounts {provider}` topic while anyone owns it: the first owner opens one
 * subscription through the app's `subscribe` (part 2 F-D2), later owners share it, the last
 * release closes it. A topic end other than unsubscribing keeps the last snapshot beside the error.
 */
export function watchAccounts(env: string | undefined, provider: AccountProvider, subscribe: MachineSubscribe): () => void {
  return own(env, provider, live => {
    const update = (snapshot: AccountsSnapshot) => { if (live()) putAccounts(machine(env), provider, { snapshot, error: null }); };
    const saved = (snapshot: AccountsSnapshot, savedAt: number) => {
      const state = machine(env);
      if (live() && !state.accounts[provider]?.snapshot) putAccounts(state, provider, { snapshot, error: null, savedAt });
    };
    return subscribe("accounts", { provider }, {
      snapshot: update, event: update, saved,
      end: reason => {
        if (reason === "unsubscribed" || !live()) return;
        const state = machine(env);
        putAccounts(state, provider, { snapshot: state.accounts[provider]?.snapshot, error: `Account updates unavailable (${reason}).`, reason });
      },
    }, env);
  });
}

function own(env: string | undefined, topic: string, open: (live: () => boolean) => Subscription): () => void {
  const key = `${machineKey(env)}:${topic}`;
  let watch = watches.get(key);
  if (!watch) {
    const created: Watch = { machine: machineKey(env), owners: 0 };
    watch = created;
    watches.set(key, created);
    created.subscription = open(() => watches.get(key) === created);
  }
  const owned = watch;
  owned.owners++;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (--owned.owners > 0 || watches.get(key) !== owned) return;
    watches.delete(key);
    owned.subscription?.close();
  };
}

/**
 * Follows a source's `usage {source}` topic into its machine's usage while anyone owns it, as
 * `watchAccounts` does. The machine answers from the read it stored, reads a followed source again
 * on its own (`served-usage-v1`), and sends each read that completes, whoever asked for it. `null`
 * says it holds no read for the source now (never read, another login took the place, or a
 * sign-out dropped it), so what was kept goes; the machine reads it again at once, for every source.
 */
export function watchUsage(env: string | undefined, source: UsageSource, subscribe: MachineSubscribe): () => void {
  return own(env, `usage:${usageSourceKey(source)}`, live => {
    const writer = accountStoreWriter(env);
    const update = (result: UsageResult | null) => { if (live()) writer.setUsage(source, served(result)); };
    const saved = (result: UsageResult | null, savedAt: number) => {
      const state = machine(env), report = served(result), sourceKey = usageSourceKey(source);
      if (!live() || !report || state.usage[sourceKey]) return;
      state.usage = { ...state.usage, [sourceKey]: { ...report, savedAt } };
      notify(usageListeners);
    };
    return subscribe("usage", { source }, { snapshot: update, event: update, saved }, env);
  });
}

/** The usage a `usage.get` answer or `usage` topic item carries. */
const served = (result: UsageResult | null): UsageReport | null => (result?.kind === "fetch" ? result.usage : null);

/** A machine's latest sign-in progress for each provider it was watched for; `null` before any. */
export function readSignIns(env?: string): Partial<Record<AccountProvider, SignInProgress | null>> {
  return machines.get(machineKey(env))?.signIns ?? noSignIns;
}

export const subscribeSignIns = listenTo(signInListeners);

/**
 * Follows a machine's `accounts.signin {provider}` topic while anyone owns it, as `watchAccounts`
 * does: a sign-in goes on in the daemon whether or not this client stays, so the topic, not the
 * start call, says where it stands.
 */
export type SignInSubscribe = (
  params: { provider: AccountProvider },
  handlers: SubscriptionHandlers<"accounts.signin">,
  env: string | undefined,
) => Subscription;
export function watchSignIn(env: string | undefined, provider: AccountProvider, subscribe: SignInSubscribe): () => void {
  return own(env, `signin:${provider}`, live => {
    const update = (progress: SignInProgress | null) => {
      if (!live()) return;
      const state = machine(env);
      state.signIns = { ...state.signIns, [provider]: progress };
      notify(signInListeners);
    };
    return subscribe({ provider }, { snapshot: update, event: update }, env);
  });
}

/** Drops a machine's snapshots and usage and closes its topics once its pairing ends or it is forgotten (root D18). */
export function forgetAccounts(env: string | undefined): void {
  for (const [key, watch] of [...watches]) {
    if (watch.machine !== machineKey(env)) continue;
    watches.delete(key);
    watch.subscription?.close();
  }
  if (!machines.delete(machineKey(env))) return;
  notify(accountListeners);
  notify(usageListeners);
  notify(signInListeners);
}

/** What names a login: the user's label, its email, and its kind (`apiKey` is OpenCode's key). */
export type NamedLogin = {
  label?: string | null;
  identity?: { email?: string | null; name?: string | null; organization?: string | null } | null;
  kind: string;
};

/** The user's name for a login, kept under `account:<id>` in the machine's `accounts.labels`. */
export const accountLabelKey = (accountId: string) => `account:${accountId}`;

/** The user's name, else the email, else what kind of login it is. */
export function loginDisplayName(login: NamedLogin, provider: keyof typeof HARNESS_TITLE): string {
  if (login.label) return login.label;
  if (login.identity?.name) return login.identity.name;
  if (login.identity?.email) return login.identity.email;
  if (login.kind === "apiKey" && provider === "antigravity") return "Gemini API key";
  // OpenCode's key is its OpenCode Go subscription's (usage source `opencodeGo`).
  if (login.kind === "apiKey") return "OpenCode Go";
  if (login.kind === "token") return `${HARNESS_TITLE[provider]} token`;
  return `${HARNESS_TITLE[provider]} login`;
}

/** The email under the name; nothing when the name already is it. */
export function loginSubline(login: NamedLogin, provider: keyof typeof HARNESS_TITLE): string | null {
  const email = login.identity?.email ?? null;
  return email && email !== loginDisplayName(login, provider) ? email : null;
}

/**
 * The places that hold `login` while a Claude setup token is assigned there: the folder keeps the
 * login, but the machine's sessions there run on the token.
 */
export function placesBehindToken(
  login: { id: string; placeIds: readonly string[] },
  places: readonly { id: string; login?: { accountId: string } | null }[],
): string[] {
  return login.placeIds.filter((id) => {
    const held = places.find((place) => place.id === id)?.login;
    return held != null && held.accountId !== login.id;
  });
}

/**
 * Whether activating or parking `login` in `place` only changes the Claude setup token assigned
 * there. Claude Code reads the token once, at spawn, so sessions already running there can keep
 * the login they started with (`keepRunning`, backend D271).
 */
export function keepsRunning(
  provider: string,
  action: "activate" | "move" | "park",
  login: { id: string; kind: string; placeIds: readonly string[] },
  place: { id: string; login?: { accountId: string; kind: string } | null },
): boolean {
  if (provider !== "claude") return false;
  if (action === "park") return place.login?.kind === "token";
  if (action === "move") return false;
  return login.kind === "token" || placesBehindToken(login, [place]).includes(place.id);
}

export const refreshUnresolved = (login: { status: string }) => login.status === "uncertain" || login.status === "reconnect";

export function loginProblem(
  login: { status: string; expiresAt?: number | null },
  now: number,
): "Sign in again" | "Refresh unconfirmed" | "Token expired" | null {
  if (login.status === "uncertain") return "Refresh unconfirmed";
  if (login.status === "reconnect") return "Sign in again";
  if (login.expiresAt != null && login.expiresAt <= now) return "Token expired";
  return null;
}

/**
 * Whether a login of the machine needs the user (`loginProblem`). Only providers whose last read
 * or topic item succeeded count, so an offline machine has no trouble until its first snapshot
 * after reconnect (E30).
 */
export function trouble(env?: string, now = Date.now()): boolean {
  return Object.values(readAccounts(env)).some(entry => entry?.error === null && entry.snapshot?.accounts.some(account =>
    loginProblem(account, now) != null));
}
