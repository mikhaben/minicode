import { accountLabelKey, keepsRunning, loginDisplayName, placesBehindToken, refreshUnresolved, type NamedLogin } from "./accounts";
import { HARNESS_TITLE, harnessTitle } from "./labels";
import { loginUsage, loginUsageSource, usageSlot, usageSourceKey, type LoginUsage } from "./loginUsage";
import { formatDate, formatDayTime, type ClockFormat } from "./time";
import type { HostDataSource } from "@minicode/host";
import type {
  AccountIdentity,
  AccountKind,
  AccountPlace,
  AccountsSnapshot,
  AccountView,
  CredentialManagerView,
  LimitWindow,
  SignInFlow,
  SignInProgress,
  UsageReport,
  UsageReset,
} from "@minicode/protocol";

/** What a setup token starts with, for the CLIs whose logins take one. */
export const TOKEN_PREFIX: Record<"claude" | "codex", string> = {
  claude: "sk-ant-oat",
  codex: "at-",
};

/** Pasted tokens often carry line breaks or spaces from the terminal. */
export function normalizeToken(value: string): string {
  return value.replace(/\s+/g, "");
}

/**
 * How a machine's sign-in reaches the provider's consent: a browser on this device reaches only
 * this device's listener, so another machine takes the code Claude's page shows, or Codex's
 * device code (part 1 D09d).
 */
export function signInFlow(local: boolean, provider: "claude" | "codex" | "antigravity"): SignInFlow {
  return local ? "loopback" : provider === "codex" ? "device" : "code";
}

/** The CLIs the Accounts page lists logins for. */
export type LoginProvider = "claude" | "codex" | "opencode" | "antigravity";
export const LOGIN_PROVIDERS = ["claude", "codex", "opencode", "antigravity"] as const satisfies readonly LoginProvider[];

/** The CLI's own data folder, or pi's slot. */
export type LoginPlace = Pick<
  AccountPlace,
  "id" | "path" | "harness" | "spawnable" | "liveSessions" | "login" | "unavailable"
>;

/** A place is named by its CLI ("claude", "codex", "pi"), never by its folder. */
export const placeName = (place: Pick<LoginPlace, "harness">) => place.harness;

/** A login of the pool, or OpenCode's API key (`apiKey`). */
export type LoginView = Pick<AccountView, "id" | "placeIds" | "status"> & {
  kind: AccountKind | "apiKey";
  identity: AccountIdentity | null;
  /** The user's name for it (`accounts.labels`). */
  label: string | null;
  expiresAt: number | null;
  /** An API key's last characters. */
  keyHint: string | null;
  usage: LoginUsage;
  resets: UsageReset[];
};

export type ProviderLogins = {
  provider: LoginProvider;
  places: LoginPlace[];
  logins: LoginView[];
};

const FINAL_SIGN_IN_STATES: ReadonlySet<SignInProgress["state"]> = new Set(["succeeded", "failed", "cancelled", "expired"]);
/** A sign-in that succeeded, failed, was cancelled or expired. */
export const signInEnded = (progress: Pick<SignInProgress, "state">) => FINAL_SIGN_IN_STATES.has(progress.state);
export const SIGN_IN_NOT_ACTIVATED_READ_MS = 6000;
export const signInNotActivated = (progress: Pick<SignInProgress, "state" | "error">): string | null =>
  progress.state === "succeeded" && progress.error ? `Signed in, but not activated: ${progress.error}` : null;

export type CredentialsView = {
  manager: CredentialManagerView;
  /** `accounts.manageCredentials`. */
  enabled: boolean;
};

export type PlaceAction = "activate" | "move" | "park";

/**
 * The running sessions an activation, move or park stops: those in the place
 * it changes, and for a move the place the login leaves as well.
 */
export function sessionsStopped(
  action: PlaceAction,
  login: Pick<LoginView, "placeIds">,
  placeId: string,
  places: readonly Pick<LoginPlace, "id" | "liveSessions">[],
): number {
  const count = (id: string) =>
    places.find((place) => place.id === id)?.liveSessions ?? 0;
  if (action !== "move") return count(placeId);
  return count(placeId) + login.placeIds.reduce((sum, id) => sum + count(id), 0);
}

export const PROVIDER_TITLE: Record<LoginProvider, string> = {
  claude: HARNESS_TITLE.claude,
  codex: HARNESS_TITLE.codex,
  opencode: HARNESS_TITLE.opencode,
  antigravity: HARNESS_TITLE.antigravity,
};

/** A login provider by its own name, where the place a login is active in takes the harness's: "Claude" logins, active in "Claude Code". */
export const PROVIDER_NAME: Record<LoginProvider, string> = {
  claude: "Claude",
  codex: "Codex",
  opencode: "OpenCode",
  antigravity: "Google",
};

export const AUTH_LABEL: Record<LoginView["kind"], string> = {
  oauth: "Browser login",
  token: "Setup token",
  apiKey: "API key",
  key: "API key",
  unknown: "Login",
};

/**
 * A plan as every app's badge reads it, from what the daemon serves: Claude's raw tier or plan word
 * (`Default_claude_max_20x`, `Claude_pro`), or Codex's already named plan (`Pro 5x`, `Enterprise Flex`).
 * Anthropic renamed Max 5x to Max and Max 20x to Ultra (https://x.com/mboverell/status/2116221457252659275).
 */
export function planLabel(plan: string | null | undefined): string | null {
  const text = plan?.trim();
  if (!text) return null;
  const key = text.toLowerCase().replace(/[\s-]+/g, "_").replace(/^default_/, "").replace(/^claude_/, "");
  if (key === "max_20x") return "Ultra";
  if (key === "max_5x") return "Max";
  const words = text.includes("_") ? key.replace(/_+/g, " ").trim() : text;
  return words ? words[0].toUpperCase() + words.slice(1) : null;
}

/** A card's second line: who signed in, else how it signs in. The first line is `loginDisplayName`. */
export function loginIdentityLine(login: NamedLogin & { kind: LoginView["kind"] }, provider: keyof typeof HARNESS_TITLE): string {
  const name = loginDisplayName(login, provider), { email, name: actual } = login.identity ?? {};
  if (email && email !== name) return email;
  if (actual && actual !== name) return actual;
  return AUTH_LABEL[login.kind];
}

export type LoginStateBadge = { key: string; label: string; harness: LoginPlace["harness"] | null; behindToken: boolean };

/** A login's state as badges: the harness of each place holding it, or Parked. */
export function loginStateBadges(login: Pick<LoginView, "id" | "placeIds">, places: readonly Pick<LoginPlace, "id" | "harness" | "login">[]): LoginStateBadge[] {
  if (isParked(login)) return [{ key: "parked", label: "Parked", harness: null, behindToken: false }];
  const behind = placesBehindToken(login, places);
  return places.filter(place => login.placeIds.includes(place.id)).map(place => {
    const behindToken = behind.includes(place.id);
    return { key: place.id, label: behindToken ? `${placeName(place)} · behind token` : placeName(place), harness: place.harness, behindToken };
  });
}

/** Details kept off the tile: a real organization, a token's expiry, a key's last characters. */
export function loginDetails(login: Pick<NamedLogin, "identity"> & { kind: string; expiresAt?: number | null; keyHint?: string | null }, now: number): string {
  const { email, organization } = login.identity ?? {};
  const org =
    organization &&
    organization !== "Personal" &&
    organization !== `${email}'s Organization`
      ? organization
      : null;
  const expiry =
    login.kind === "token" && login.expiresAt != null
      ? `${login.expiresAt <= now ? "Expired" : "Expires"} ${formatDate(login.expiresAt, now)}`
      : null;
  const key = login.keyHint ? `Key ${login.keyHint}` : null;
  return [org, expiry, key].filter(Boolean).join(" · ");
}

export const isParked = (login: Pick<LoginView, "placeIds">) =>
  login.placeIds.length === 0;

/** Active logins first, then the pool, each in snapshot order. */
export function orderLogins(logins: readonly LoginView[]): LoginView[] {
  return [
    ...logins.filter((login) => !isParked(login)),
    ...logins.filter(isParked),
  ];
}

export function meterTitle(
  window: Pick<LimitWindow, "resetsAt">,
  now: number,
  clock: ClockFormat,
): string {
  return window.resetsAt == null
    ? "Starts with the next request"
    : `Resets ${formatDayTime(window.resetsAt, now, clock)}`;
}


export type CredentialsState = {
  /** This daemon may change logins. */
  managed: boolean;
  note: string | null;
  tone: "plain" | "warn" | "busy";
};

export function credentialsState({
  manager,
}: CredentialsView): CredentialsState {
  switch (manager.status) {
    case "managing":
      return { managed: true, note: null, tone: "plain" };
    case "initializing":
      return { managed: false, note: "Taking over logins…", tone: "busy" };
    case "managedElsewhere": {
      const holder = manager.namespace
        ? `The ${manager.namespace} daemon`
        : "Another daemon";
      const pid = manager.pid != null ? ` (pid ${manager.pid})` : "";
      return {
        managed: false,
        note: `${holder}${pid} manages logins, so they are read-only here.`,
        tone: "warn",
      };
    }
    default:
      return { managed: false, note: null, tone: "plain" };
  }
}

type SecretRule = {
  /** "setup token" or "API key". */
  noun: string;
  /** What a valid secret starts with, when the provider fixes one. */
  prefix: string | null;
};

export const SECRET_RULE: Record<LoginProvider, SecretRule> = {
  claude: { noun: "setup token", prefix: TOKEN_PREFIX.claude },
  codex: { noun: "setup token", prefix: TOKEN_PREFIX.codex },
  opencode: { noun: "API key", prefix: null },
  antigravity: { noun: "API key", prefix: null },
};

/** A pasted secret of the wrong kind, said before it is sent. */
export function secretProblem(
  provider: LoginProvider,
  value: string,
): string | null {
  const { noun, prefix } = SECRET_RULE[provider];
  const secret = normalizeToken(value);
  if (!prefix || secret.length < prefix.length || secret.startsWith(prefix))
    return null;
  return `This is not a ${PROVIDER_TITLE[provider]} ${noun}. It starts with ${prefix}.`;
}

export function secretReady(provider: LoginProvider, value: string): boolean {
  const { prefix } = SECRET_RULE[provider];
  const secret = normalizeToken(value);
  return prefix
    ? secret.length > prefix.length && secret.startsWith(prefix)
    : secret.length > 0;
}

function readForAnotherLogin(report: UsageReport, account: AccountView, accounts: readonly AccountView[]): boolean {
  const readFor = report.identityKey;
  return readFor != null && readFor !== account.identityKey && accounts.some((other) => other.identityKey === readFor);
}

export function servedReport<Report extends UsageReport>(
  provider: LoginProvider,
  account: AccountView,
  snapshot: Pick<AccountsSnapshot, "accounts" | "places">,
  usage: Readonly<Record<string, Report>>,
): Report | undefined {
  const read = usage[usageSourceKey(loginUsageSource(provider, account.id, usageSlot(account, snapshot.places)))];
  return read && !readForAnotherLogin(read, account, snapshot.accounts) ? read : undefined;
}

/** One provider's card from a machine's account store entry, the usage it serves and its login names. */
export function providerLoginsView(
  provider: LoginProvider,
  snapshot: AccountsSnapshot | undefined,
  usage: Readonly<Record<string, UsageReport>>,
  labels: Readonly<Record<string, string>>,
): ProviderLogins {
  if (!snapshot) return { provider, places: [], logins: [] };
  const places: LoginPlace[] = snapshot.places.map((place) => ({
    id: place.id,
    path: place.path,
    harness: place.harness,
    spawnable: place.spawnable,
    liveSessions: place.liveSessions,
    unavailable: place.unavailable,
    login: place.login ?? null,
  }));
  const logins: LoginView[] = snapshot.accounts.map((account) => {
    const report = servedReport(provider, account, snapshot, usage);
    return {
      id: account.id,
      placeIds: account.placeIds,
      status: account.status,
      kind: account.kind === "key" ? "apiKey" : account.kind,
      identity: account.identity ?? null,
      label: labels[accountLabelKey(account.id)]?.trim() || null,
      expiresAt: account.expiresAt ?? null,
      keyHint: account.keyHint ?? null,
      usage: loginUsage(report),
      resets: report?.resets ?? [],
    };
  });
  return { provider, places, logins };
}

export function accountPickerRows(view: ProviderLogins, login: LoginView, action: PlaceAction, snapshot?: AccountsSnapshot) {
  if (action !== "park" && refreshUnresolved(login)) return [];
  const behind = login.kind === "oauth" ? placesBehindToken(login, view.places) : [];
  return view.places.filter(place => {
    if (place.unavailable || snapshot?.places.find(item => item.id === place.id)?.unavailable) return false;
    if (action === "park") return login.placeIds.includes(place.id) && !behind.includes(place.id);
    return !behind.length && !login.placeIds.includes(place.id) && !(login.kind === "token" && place.harness === "pi");
  }).map(place => {
    const holder = view.logins.find(other => other.id === place.login?.accountId);
    const detail = [holder ? `${loginDisplayName(holder, view.provider)} is active here` : "No login here",
      place.liveSessions ? `${place.liveSessions} running chat${place.liveSessions === 1 ? "" : "s"}` : ""].filter(Boolean).join(" · ");
    return { place, detail };
  });
}

export function accountDestinations(view: ProviderLogins, login: LoginView, snapshot?: AccountsSnapshot) {
  return accountPickerRows(view, login, "move", snapshot);
}

export function accountPlaceAction(view: ProviderLogins, login: LoginView, snapshot?: AccountsSnapshot): "activate" | "move" | undefined {
  if (!accountDestinations(view, login, snapshot).length) return;
  if (!login.placeIds.length || login.kind === "token") return "activate";
  if (view.provider !== "opencode") return "move";
}

export function accountParkText(view: ProviderLogins, login: LoginView, placeId: string) {
  const place = view.places.find(item => item.id === placeId);
  if (!place) return "";
  const ownLogin = view.logins.some(other => other.id !== login.id && other.kind !== "token" && other.placeIds.includes(placeId));
  return login.kind === "token" && ownLogin
    ? `${harnessTitle(place.harness)} returns to its own login.`
    : `Leaves ${harnessTitle(place.harness)} without a login.`;
}

/** Sends a place change picked in an account picker. */
export function sendPlaceChange(call: HostDataSource["call"], env: string, provider: LoginProvider, login: Pick<LoginView, "id" | "placeIds">, action: PlaceAction, placeId: string, force: boolean, keepRunning = false) {
  if (action === "move") return call("accounts.move", { provider, fromPlaceId: login.placeIds[0], toPlaceId: placeId, force }, { env });
  if (action === "park") return call("accounts.park", { provider, placeId, force, keepRunning }, { env });
  return call("accounts.activate", { provider, accountId: login.id, placeId, force, keepRunning }, { env });
}

export function accountChangePreview(view: ProviderLogins, login: LoginView, placeId: string, action: PlaceAction, keepRunning = false) {
  const place = view.places.find(item => item.id === placeId);
  if (!place) return { lines: [], sessions: 0, canKeepRunning: false };
  const lines: string[] = [];
  const source = action !== "park" && login.kind !== "token" ? view.places.filter(item => login.placeIds.includes(item.id) && item.id !== placeId) : [];
  const holder = view.logins.find(other => other.id !== login.id && other.id === place.login?.accountId);
  if (action === "park") lines.push(accountParkText(view, login, placeId));
  else if (login.kind === "token") {
    if (holder?.kind === "token") lines.push(`${loginDisplayName(holder, view.provider)} will be parked.`);
    const ownLogin = view.logins.some(other => other.id !== login.id && other.kind !== "token" && other.placeIds.includes(placeId));
    lines.push(ownLogin ? `${harnessTitle(place.harness)} keeps its own login behind the setup token.` : `${harnessTitle(place.harness)} will use the setup token.`);
  }
  else {
    const displaced = view.logins.filter(other => other.id !== login.id && other.id !== holder?.id && other.placeIds.includes(placeId));
    for (const other of [...(holder ? [holder] : []), ...displaced]) lines.push(`${loginDisplayName(other, view.provider)} will be parked.`);
  }
  for (const item of source) lines.push(`Leaves ${harnessTitle(item.harness)} without a login.`);
  const affected = [...source, place];
  for (const item of affected) if (item.liveSessions) lines.push(`${item.liveSessions} running chat${item.liveSessions === 1 ? "" : "s"} in ${harnessTitle(item.harness)} ${keepRunning ? `will keep running on ${item.liveSessions === 1 ? "its" : "their"} current login.` : "will stop."}`);
  return { lines, sessions: affected.reduce((sum, item) => sum + item.liveSessions, 0), canKeepRunning: keepsRunning(view.provider, action, login, place) };
}
