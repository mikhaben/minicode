import type {
  AccountsSnapshot,
  AccountView,
  AccountPlace,
  AccountProvider,
  SignInFlow,
  SignInProgress,
} from "@minicode/protocol";
import type { MockContext, MockDomain } from "../state";
import { localWorld } from "../worldDescriptor";
import { accountFixtures } from "../contextFixtures";
import { invalidateAntigravityUsage } from "./usage";
import * as demo from "../fixtures/demo/accounts";
import * as empty from "../fixtures/empty/accounts";
import * as stress from "../fixtures/stress/accounts";
import * as remote from "../fixtures/demo/remote";

/** A sign-in that hasn't ended: its timers, so finishing it cancels them. */
type SignInRun = { progress: SignInProgress; timers: (() => void)[] };
declare module "../state" {
  interface MockSlices {
    accounts: {
      pools: Record<string, AccountsSnapshot>;
      /** Each provider's latest sign-in progress, `null` before any. */
      signins: Partial<Record<AccountProvider, SignInProgress | null>>;
      running: Record<string, SignInRun>;
      /** Pasted tokens and OpenCode keys by account id: a second add of a key fails `token_exists`, and each reads back. */
      keys: Record<string, string>;
      revision: number;
    };
  }
}
const fixtures = { demo, empty, stress, agents: demo };
function pool(
  ctx: MockContext,
  provider: AccountProvider,
  mutate = false,
): AccountsSnapshot {
  const snapshot = ctx.slice("accounts").pools[provider];
  if (!snapshot)
    ctx.fail(
      "bad_request",
      undefined,
      `Unknown account provider ${provider}`,
    );
  if (ctx.scenario === "empty")
    snapshot.manager = {
      status: ctx.slice("settings").settings["accounts.manageCredentials"]
        ? "managing"
        : "unmanaged",
    };
  const settings = ctx.slice("settings").settings;
  const enabled = provider === "unknown" ? false : settings["accounts.autoRotate"]?.[provider] ?? false;
  snapshot.rotation = {
    state: enabled ? "observing" : "off",
    ...snapshot.rotation,
    enabled,
    excludedAccountIds: [...(settings["accounts.rotationExcluded"] ?? [])],
  };
  if (mutate && snapshot.manager.status !== "managing") {
    const { status, namespace, pid } = snapshot.manager;
    const reason =
      status === "initializing"
        ? "credentials_initializing"
        : status === "managedElsewhere"
          ? "credentials_managed_elsewhere"
          : "credentials_unmanaged";
    ctx.fail(
      status === "initializing" ? "unavailable" : "conflict",
      reason,
      status === "initializing"
        ? "this daemon is still preparing to manage credentials; try again in a moment"
        : status === "managedElsewhere"
          ? `provider credentials are managed by the ${namespace ?? "other"} daemon${pid == null ? "" : ` (pid ${pid})`}`
          : "no daemon manages provider credentials right now; a dev daemon needs accounts.manageCredentials on, and host.log says why the credential lock wasn't taken",
    );
  }
  return snapshot;
}
function place(
  ctx: MockContext,
  snapshot: AccountsSnapshot,
  id: string,
): AccountPlace {
  return (
    snapshot.places.find((item) => item.id === id) ??
    ctx.fail("not_found", "unknown_place", `Unknown place ${id}`)
  );
}
function account(
  ctx: MockContext,
  snapshot: AccountsSnapshot,
  id: string,
): AccountView {
  return (
    snapshot.accounts.find((item) => item.id === id) ??
    ctx.fail("not_found", "unknown_account", `Unknown account id: ${id}`)
  );
}
function checkLive(ctx: MockContext, places: AccountPlace[], force?: boolean) {
  if (!force && places.some((item) => item.liveSessions > 0))
    ctx.fail(
      "busy",
      "account_in_use",
      "Changing the login stops running sessions; confirm Stop sessions first.",
    );
  if (force) for (const item of places) item.liveSessions = 0;
}
/** `keepRunning` on a change that rewrites a login (backend D271). */
function refuseKeep(ctx: MockContext): never {
  return ctx.fail(
    "conflict",
    "keep_running_unsupported",
    "This change rewrites the login in that folder, so the sessions there must stop; only a setup token change can keep them running",
  );
}
function publish(
  ctx: MockContext,
  provider: AccountProvider,
  snapshot: AccountsSnapshot,
) {
  ctx.publish("accounts", (params) => params.provider === provider, {
    kind: "event",
    data: structuredClone(snapshot),
    cursor: String(++ctx.slice("accounts").revision),
  });
}
function park(
  ctx: MockContext,
  snapshot: AccountsSnapshot,
  target: AccountPlace,
): AccountView | undefined {
  const record = snapshot.accounts.find(
    (item) => item.id === target.login?.accountId,
  );
  if (record) {
    record.placeIds = record.placeIds.filter((id) => id !== target.id);
    record.pooled = true;
    if (!record.placeIds.length) record.parkedAt = ctx.scheduler.now();
  }
  const nativeLogin =
    target.native && record?.kind === "token" && record.provider === "claude"
      ? snapshot.accounts.find(
          (item) => item.kind === "oauth" && item.placeIds.includes(target.id),
        )
      : undefined;
  target.login = nativeLogin
    ? {
        accountId: nativeLogin.id,
        kind: nativeLogin.kind,
        expiresAt: nativeLogin.expiresAt,
      }
    : null;
  return record;
}
function activate(
  ctx: MockContext,
  provider: AccountProvider,
  recordId: string,
  targetId: string,
  sourceId?: string,
  force?: boolean,
  keepRunning?: boolean,
) {
  const snapshot = pool(ctx, provider, true),
    record = account(ctx, snapshot, recordId),
    target = place(ctx, snapshot, targetId);
  // The folder's own login under a Claude token takes the folder back: the token's assignment ends.
  if (record.placeIds.includes(targetId) && record.kind === "oauth" && target.login?.kind === "token") {
    if (!keepRunning) checkLive(ctx, [target], force);
    const displaced = park(ctx, snapshot, target);
    publish(ctx, provider, snapshot);
    return {
      displaced: displaced ? structuredClone(displaced) : null,
      backupId: `mock-backup-${ctx.slice("accounts").revision}`,
    };
  }
  if (record.placeIds.includes(targetId))
    ctx.fail(
      "conflict",
      "already_active",
      "This login is already active in that folder",
    );
  if (!target.spawnable && record.kind !== "oauth" && target.harness !== "antigravity")
    ctx.fail(
      "conflict",
      "place_cannot_hold",
      "This place cannot hold this kind of login",
    );
  if (!sourceId && !record.pooled)
    ctx.fail(
      "conflict",
      undefined,
      "Move this login from its current folder instead",
    );
  const source = sourceId ? place(ctx, snapshot, sourceId) : undefined;
  checkReadable(ctx, [target]);
  if (!keepRunning) checkLive(ctx, source ? [source, target] : [target], force);
  else if (provider !== "claude" || record.kind !== "token" || source) refuseKeep(ctx);
  const nativeToken =
    provider === "claude" && target.native && record.kind === "token";
  const displaced =
    nativeToken && target.login?.kind === "oauth"
      ? undefined
      : park(ctx, snapshot, target);
  if (source) park(ctx, snapshot, source);
  record.placeIds.push(targetId);
  record.parkedAt = null;
  // Tokens and OpenCode keys stay in the pool while active.
  record.pooled = record.kind === "token" || record.kind === "key";
  target.login = {
    accountId: record.id,
    kind: record.kind,
    expiresAt: record.expiresAt,
  };
  publish(ctx, provider, snapshot);
  if (target.harness === "antigravity") invalidateAntigravityUsage(ctx);
  return {
    displaced: displaced ? structuredClone(displaced) : null,
    backupId: `mock-backup-${ctx.slice("accounts").revision}`,
  };
}
/** The backend's `signin_timeout`: 600 s, 900 s for a Codex device code. */
const SIGNIN_TIMEOUT_MS = { loopback: 600_000, code: 600_000, device: 900_000 } as const;
/** How long the mock's provider takes to answer a loopback or device sign-in: a display interval, not a deadline. */
const PROVIDER_ANSWER_MS = 5000;
/** Each commit step (exchanging, adopting) the mock shows before the next. */
const COMMIT_STEP_MS = 100;

const SIGNIN_FLOWS: Partial<Record<AccountProvider, SignInFlow[]>> = {
  claude: ["loopback", "code"],
  codex: ["loopback", "device"],
  antigravity: ["loopback", "code"],
};

const AGY_CODE = /^[\w./~-]{1,2048}$/;

function startUrl(provider: AccountProvider, flow: SignInFlow, signinId: string) {
  if (provider === "antigravity")
    return flow === "loopback"
      ? `https://accounts.google.com/o/oauth2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A51121%2Foauth-callback&state=${signinId}`
      : `https://accounts.google.com/o/oauth2/auth?response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=${signinId}`;
  if (provider === "claude") return `https://claude.ai/oauth/authorize?code=${flow === "code"}&state=${signinId}`;
  return flow === "device" ? "https://auth.openai.com/codex/device" : `https://auth.openai.com/oauth/authorize?state=${signinId}`;
}

function landSignIn(snapshot: AccountsSnapshot, record: AccountView): Pick<SignInProgress, "reason" | "error"> {
  const target = snapshot.places.find((item) => item.id === "default");
  if (record.placeIds.length || !target || target.login) return {};
  if (target.unavailable) return { reason: target.unavailable.reason, error: target.unavailable.message };
  if (target.liveSessions > 0) return { reason: "account_in_use", error: "Changing the login stops running sessions; confirm Stop sessions first." };
  record.placeIds = [target.id];
  record.pooled = record.kind === "token" || record.kind === "key";
  record.parkedAt = null;
  target.login = { accountId: record.id, kind: record.kind, expiresAt: record.expiresAt };
  return {};
}

function signInProgress(ctx: MockContext, run: SignInRun, change: Partial<SignInProgress>) {
  run.progress = { ...run.progress, ...change };
  const progress = structuredClone(run.progress);
  ctx.slice("accounts").signins[progress.provider] = progress;
  ctx.publish("accounts.signin", (params) => params.provider === progress.provider, {
    kind: "event",
    data: progress,
    cursor: String(++ctx.slice("accounts").revision),
  });
  return progress;
}

function endSignIn(ctx: MockContext, run: SignInRun, change: Partial<SignInProgress>) {
  for (const stop of run.timers) stop();
  delete ctx.slice("accounts").running[run.progress.signinId];
  return signInProgress(ctx, run, change);
}

/** The code is traded, the pool saves the login, and the sign-in ends with its account. */
function commitSignIn(ctx: MockContext, run: SignInRun, accountId: string | null | undefined) {
  for (const stop of run.timers) stop();
  run.timers = [];
  signInProgress(ctx, run, { state: "exchanging" });
  run.timers.push(ctx.scheduler.setTimeout(() => {
    signInProgress(ctx, run, { state: "adopting" });
    run.timers.push(ctx.scheduler.setTimeout(() => {
      const provider = run.progress.provider;
      const snapshot = pool(ctx, provider);
      const known = accountId ? snapshot.accounts.find((item) => item.id === accountId) : undefined;
      if (known) {
        known.status = "ok";
        known.expiresAt = null;
      } else {
        // A new identity becomes a parked account.
        const id = `login-${++ctx.slice("accounts").revision}`;
        snapshot.accounts.push({
          id,
          provider,
          kind: "oauth",
          identityKey: `mock/${id}`,
          identity:
            provider === "antigravity"
              ? { email: "signed-in@example.com", name: "Google User", plan: "Pro" }
              : { email: "signed-in@example.com", plan: provider === "claude" ? "Max" : "Pro" },
          placeIds: [],
          pooled: true,
          status: "ok",
          createdAt: ctx.scheduler.now(),
          parkedAt: ctx.scheduler.now(),
        });
        accountId = id;
      }
      const landing = landSignIn(snapshot, account(ctx, snapshot, accountId!));
      publish(ctx, provider, snapshot);
      if (provider === "antigravity") invalidateAntigravityUsage(ctx);
      endSignIn(ctx, run, { state: "succeeded", accountId, ...landing });
    }, COMMIT_STEP_MS));
  }, COMMIT_STEP_MS));
}

function signInRun(ctx: MockContext, signinId: string): SignInRun {
  return ctx.slice("accounts").running[signinId]
    ?? ctx.fail("not_found", "signin_not_found", `No sign-in ${signinId} is running`);
}

/** OpenCode's place can't be read or changed while OpenCode can't run there. */
function checkReadable(ctx: MockContext, places: AccountPlace[]) {
  const unavailable = places.find((item) => item.unavailable)?.unavailable;
  if (unavailable) ctx.fail("unavailable", unavailable.reason, unavailable.message);
}

/** The mock's OpenCode Go usage check: a key starting `rejected` answers 401. */
function checkKey(ctx: MockContext, key: string) {
  if (!key.trim() || key.startsWith("rejected")) ctx.fail("bad_request", "key_rejected", "Key rejected");
}

function pastedSecret(ctx: MockContext, provider: AccountProvider, token: string, refusal: (prefix: string) => string): { kind: "key" | "token"; secret: string } {
  if (provider === "opencode" || provider === "antigravity") {
    const key = token.trim();
    checkKey(ctx, key);
    return { kind: "key", secret: key };
  }
  const prefix = provider === "claude" ? "sk-ant-oat" : "at-";
  if (!token.startsWith(prefix) || token.length <= prefix.length) ctx.fail("bad_request", undefined, refusal(prefix));
  return { kind: "token", secret: token };
}

export const accountsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => {
    // The remote machine keeps its own pool; the empty scenario has no logins anywhere.
    const source = world.remote && scenario !== "empty" ? remote : fixtures[scenario];
    return {
    accounts: {
      pools: structuredClone({
        claude: accountFixtures(source.claude, world),
        codex: accountFixtures(source.codex, world),
        opencode: accountFixtures(source.opencode, world),
        antigravity: accountFixtures(source.antigravity, world),
      }),
      signins: {},
      running: {},
      keys: {},
      revision: 1,
    },
    };
  },
  methods: {
    "accounts.rotation.set": (ctx, params) => {
      if (params.kind === "unknown") return ctx.fail("bad_request", "invalid_rotation_edit", "Unknown rotation edit");
      const snapshot = pool(ctx, params.provider);
      const settings = ctx.slice("settings");
      if (params.kind === "provider") {
        settings.settings["accounts.autoRotate"] = { ...settings.settings["accounts.autoRotate"], [params.provider]: params.enabled };
      } else {
        account(ctx, snapshot, params.accountId);
        const excluded = (settings.settings["accounts.rotationExcluded"] ?? []).filter(id => id !== params.accountId);
        if (!params.included) excluded.push(params.accountId);
        settings.settings["accounts.rotationExcluded"] = excluded.sort();
      }
      settings.revision++;
      ctx.publish("settings", () => true, { kind: "event", data: structuredClone(settings), cursor: String(settings.revision) });
      const updated = pool(ctx, params.provider);
      updated.rotation!.state = updated.rotation!.enabled ? "observing" : "off";
      publish(ctx, params.provider, updated);
      return structuredClone(updated);
    },
    "accounts.activate": (ctx, params) =>
      activate(
        ctx,
        params.provider,
        params.accountId,
        params.placeId,
        undefined,
        params.force,
        params.keepRunning,
      ),
    "accounts.move": (ctx, params) => {
      if (params.provider === "opencode")
        ctx.fail("bad_request", undefined, "OpenCode has one place; activate a key instead");
      const snapshot = pool(ctx, params.provider, true),
        from = place(ctx, snapshot, params.fromPlaceId);
      if (from.login?.kind === "token")
        ctx.fail("conflict", "token_assigned", "A setup token is assigned to that folder; use the folder's own login there, or park the token, before moving its login");
      const accountId =
        from.login?.accountId ??
        ctx.fail("conflict", undefined, "This folder holds no login");
      return activate(
        ctx,
        params.provider,
        accountId,
        params.toPlaceId,
        params.fromPlaceId,
        params.force,
      );
    },
    "accounts.park": (ctx, params) => {
      const snapshot = pool(ctx, params.provider, true),
        target = place(ctx, snapshot, params.placeId);
      checkReadable(ctx, [target]);
      if (!params.keepRunning) checkLive(ctx, [target], params.force);
      else if (params.provider !== "claude" || target.login?.kind !== "token") refuseKeep(ctx);
      const record =
        park(ctx, snapshot, target) ??
        ctx.fail("conflict", undefined, "This folder holds no login");
      publish(ctx, params.provider, snapshot);
      if (target.harness === "antigravity") invalidateAntigravityUsage(ctx);
      return structuredClone(record);
    },
    "accounts.forget": (ctx, params) => {
      const snapshot = pool(ctx, params.provider, true),
        record = account(ctx, snapshot, params.accountId);
      if (record.placeIds.length)
        ctx.fail(
          "conflict",
          "account_active",
          "Park this login before forgetting it",
        );
      snapshot.accounts = snapshot.accounts.filter((item) => item !== record);
      publish(ctx, params.provider, snapshot);
      return {};
    },
    "accounts.addToken": (ctx, params) => {
      const snapshot = pool(ctx, params.provider, true), state = ctx.slice("accounts");
      const { kind, secret } = pastedSecret(ctx, params.provider, params.token, prefix => `That does not look like a ${params.provider} token (expected ${prefix}…)`);
      if (kind === "key" && Object.values(state.keys).includes(secret)) ctx.fail("conflict", "token_exists", "The pool already holds this key");
      const id = `${kind}-${++state.revision}`;
      state.keys[id] = secret;
      const record: AccountView = {
        id,
        provider: params.provider,
        kind,
        identityKey: `${kind}:${id}`,
        ...(kind === "key" ? { keyHint: secret.slice(-4) } : {}),
        placeIds: [],
        pooled: true,
        status: "ok",
        createdAt: ctx.scheduler.now(),
        parkedAt: ctx.scheduler.now(),
      };
      snapshot.accounts.push(record);
      if (params.provider === "opencode") landSignIn(snapshot, record);
      publish(ctx, params.provider, snapshot);
      return structuredClone(record);
    },
    "accounts.replaceToken": (ctx, params) => {
      const snapshot = pool(ctx, params.provider, true),
        record = account(ctx, snapshot, params.accountId);
      if (record.kind !== "token" && record.kind !== "key")
        ctx.fail(
          "conflict",
          "not_a_token_account",
          "Only a pasted token can be replaced",
        );
      const { secret } = pastedSecret(ctx, params.provider, params.token, prefix => `Expected ${prefix}…`);
      ctx.slice("accounts").keys[record.id] = secret;
      record.status = "ok";
      if (record.kind === "key") record.keyHint = secret.slice(-4);
      else record.expiresAt = null;
      publish(ctx, params.provider, snapshot);
      return structuredClone(record);
    },
    "accounts.revealToken": (ctx, params) => {
      const record = account(ctx, pool(ctx, params.provider), params.accountId);
      if (record.kind !== "token" && record.kind !== "key")
        ctx.fail("conflict", "not_a_token", "A browser login has no token to show");
      // A fixture's token was never pasted here, so the mock makes one up.
      const prefix = params.provider === "claude" ? "sk-ant-oat01-" : params.provider === "codex" ? "at-" : "";
      return { token: ctx.slice("accounts").keys[record.id] ?? `${prefix}mock-${record.id}` };
    },
    "accounts.keepAlive": (ctx, params) => {
      const snapshot = pool(ctx, params.provider, true);
      if (ctx.scenario === "stress")
        ctx.fail(
          "unavailable",
          "credential_unreadable",
          "Could not refresh a parked login",
        );
      for (const item of snapshot.accounts)
        if (!item.placeIds.length && item.status === "ok")
          item.refreshedAt = ctx.scheduler.now();
      publish(ctx, params.provider, snapshot);
      return structuredClone(snapshot);
    },
    "accounts.signin.start": (ctx, params) => {
      const { provider, flow } = params;
      pool(ctx, provider, true);
      if (!SIGNIN_FLOWS[provider]?.includes(flow))
        ctx.fail("bad_request", "flow_unsupported", `${provider} doesn't sign in by ${flow}`);
      if (flow === "loopback" && ctx.env !== undefined)
        ctx.fail("bad_request", "loopback_not_local", "A browser on this machine can't reach the other machine's sign-in listener");
      const state = ctx.slice("accounts");
      if (Object.values(state.running).some((run) => run.progress.provider === provider))
        ctx.fail("conflict", "signin_running", `A ${provider} sign-in is already running on this machine`);
      if (provider === "codex" && flow === "loopback" && ctx.scenario === "stress")
        ctx.fail("unavailable", "port_in_use", "Port 1455 is in use");
      if (params.accountId && !pool(ctx, provider).accounts.some((item) => item.id === params.accountId))
        ctx.fail("not_found", undefined, `Unknown account id: ${params.accountId}`);
      const signinId = `signin-${++state.revision}`;
      const run: SignInRun = {
        progress: {
          signinId,
          provider,
          flow,
          state: "waiting",
          url: provider === "antigravity" && flow === "code" ? null : startUrl(provider, flow, signinId),
          ...(flow === "device" ? { userCode: `MOCK-${String(state.revision).padStart(4, "0")}` } : {}),
          ...(params.accountId ? { accountId: params.accountId } : {}),
          expiresAt: ctx.scheduler.now() + SIGNIN_TIMEOUT_MS[flow as keyof typeof SIGNIN_TIMEOUT_MS],
        },
        timers: [],
      };
      state.running[signinId] = run;
      run.timers.push(ctx.scheduler.setTimeout(
        () => endSignIn(ctx, run, { state: "expired", reason: "timeout", error: "The sign-in timed out." }),
        SIGNIN_TIMEOUT_MS[flow as keyof typeof SIGNIN_TIMEOUT_MS],
      ));
      if (provider === "antigravity" && flow === "code")
        run.timers.push(ctx.scheduler.setTimeout(() => signInProgress(ctx, run, { url: startUrl(provider, flow, signinId) }), COMMIT_STEP_MS));
      // The provider answers a loopback or device sign-in by itself; the stress world's device code is never approved.
      if (flow !== "code" && !(flow === "device" && ctx.scenario === "stress"))
        run.timers.push(ctx.scheduler.setTimeout(() => commitSignIn(ctx, run, run.progress.accountId), PROVIDER_ANSWER_MS));
      return signInProgress(ctx, run, {});
    },
    "accounts.signin.code": (ctx, params) => {
      const run = signInRun(ctx, params.signinId);
      if (run.progress.flow !== "code") ctx.fail("bad_request", "not_a_code_flow", "This sign-in takes no code");
      if (run.progress.state !== "waiting") ctx.fail("conflict", "signin_not_waiting", "This sign-in already has its code");
      const code = params.code.trim();
      if (run.progress.provider === "antigravity") {
        if (!run.progress.url)
          ctx.fail("conflict", "signin_not_waiting", "This sign-in has no sign-in page yet; wait for its link, then paste the code");
        const callback = code.startsWith("https://antigravity.google/oauth-callback?") ? new URL(code) : null;
        if (!AGY_CODE.test(code) && !callback)
          ctx.fail("bad_request", "code_malformed", "Paste the code the Antigravity page shows, or that page's whole address");
        if (callback && callback.searchParams.get("state") !== run.progress.signinId)
          ctx.fail("bad_request", "state_mismatch", "That page belongs to another sign-in; paste the code from this sign-in's page");
        commitSignIn(ctx, run, run.progress.accountId);
        return structuredClone(run.progress);
      }
      if (!code.includes("#") && !code.startsWith("https://")) ctx.fail("bad_request", "code_malformed", "Paste the whole code the page shows");
      if (code.startsWith("rejected"))
        return endSignIn(ctx, run, { state: "failed", reason: "code_rejected", error: "The code was rejected." });
      const accountId = pool(ctx, run.progress.provider).accounts.find((item) => item.id === run.progress.accountId)?.id;
      commitSignIn(ctx, run, accountId);
      return structuredClone(run.progress);
    },
    "accounts.signin.cancel": (ctx, params) => {
      const run = signInRun(ctx, params.signinId);
      if (run.progress.state !== "waiting")
        ctx.fail("conflict", "signin_committing", "The code is being traded; the login will land");
      return endSignIn(ctx, run, { state: "cancelled" });
    },
  },
  topics: {
    accounts: (ctx, params, sink) => {
      sink.snapshot(
        structuredClone(pool(ctx, params.provider)),
        String(ctx.slice("accounts").revision),
      );
      return { close() {} };
    },
    "accounts.signin": (ctx, params, sink) => {
      pool(ctx, params.provider);
      sink.snapshot(
        structuredClone(ctx.slice("accounts").signins[params.provider] ?? null),
        String(ctx.slice("accounts").revision),
      );
      return { close() {} };
    },
  },
} satisfies MockDomain;
