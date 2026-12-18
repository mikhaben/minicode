import type { HostDataSource } from "@minicode/host";
import type { SignInProgress } from "@minicode/protocol";
import { readSignIns, subscribeSignIns, watchSignIn, type SignInSubscribe } from "./accounts";
import { signInEnded, signInFlow } from "./accountsView";

export type PhoneSignIn = "claude" | "codex" | "antigravity";
export const SIGN_IN_LOST_TEXT = "This sign-in ended on the machine.";

export type SignInView = {
  provider: PhoneSignIn | undefined;
  progress: SignInProgress | undefined;
  failure: unknown;
  starting: boolean;
  sending: boolean;
  landed: SignInProgress | undefined;
};

export type SignInOptions = { call: HostDataSource["call"]; subscribe: SignInSubscribe; env: string; accountId?: string };

export type SignInController = {
  getState(): SignInView;
  subscribe(listener: () => void): () => void;
  attach(): () => void;
  start(provider: PhoneSignIn): Promise<SignInProgress | undefined>;
  submitCode(code: string): Promise<void>;
  clearFailure(): void;
  back(): void;
};

const IDLE: SignInView = { provider: undefined, progress: undefined, failure: undefined, starting: false, sending: false, landed: undefined };

export const signInCancellable = (progress: Partial<Pick<SignInProgress, "state">>) =>
  !signInEnded(progress as Pick<SignInProgress, "state">) && progress.state !== "exchanging" && progress.state !== "adopting";

export function createSignIn({ call, subscribe, env, accountId }: SignInOptions): SignInController {
  let state = IDLE, attempt = 0, attached = 0;
  let started: SignInProgress | undefined, seen: SignInProgress | undefined, lost: SignInProgress | undefined;
  let release: (() => void) | undefined, watched: PhoneSignIn | undefined;
  const listeners = new Set<() => void>();
  const options = { env };

  function set(change: Partial<SignInView>) {
    state = { ...state, ...change };
    for (const listener of listeners) listener();
  }
  function cancel(progress: SignInProgress | undefined) {
    if (progress && signInCancellable(progress)) void call("accounts.signin.cancel", { signinId: progress.signinId }, options).catch(() => undefined);
  }
  function current(): SignInProgress | undefined {
    if (!state.provider || !started) return undefined;
    const latest = readSignIns(env)[state.provider];
    if (latest && latest.signinId === started.signinId) return seen = latest;
    if (!seen || latest === undefined) return started;
    if (lost?.signinId !== seen.signinId) lost = { ...seen, state: "failed", error: SIGN_IN_LOST_TEXT };
    return lost;
  }
  function refresh() {
    const progress = current();
    if (progress === state.progress) return;
    set({ progress, ...(progress?.state === "succeeded" && !state.landed ? { landed: progress } : {}) });
  }
  function watch(provider: PhoneSignIn) {
    if (watched === provider && release) return;
    release?.();
    watched = provider;
    release = watchSignIn(env, provider, subscribe);
  }
  function back() {
    attempt++;
    cancel(state.progress);
    started = seen = lost = undefined;
    set({ progress: undefined, failure: undefined, starting: false, sending: false, landed: undefined });
  }

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    attach() {
      attached++;
      const unsubscribe = subscribeSignIns(refresh);
      if (state.provider) watch(state.provider);
      return () => {
        unsubscribe();
        if (--attached > 0) return;
        back();
        release?.();
        release = watched = undefined;
      };
    },
    async start(provider) {
      back();
      const at = attempt;
      watch(provider);
      set({ provider, starting: true });
      try {
        const value = await call("accounts.signin.start", { provider, flow: signInFlow(false, provider), ...(accountId ? { accountId } : {}) }, options);
        if (at !== attempt || !attached) { cancel(value); return undefined; }
        started = value;
        set({ starting: false });
        refresh();
        return value;
      } catch (failure) {
        if (at === attempt) set({ starting: false, failure });
        return undefined;
      }
    },
    async submitCode(code) {
      const progress = state.progress;
      if (!progress || !code.trim() || state.sending) return;
      const at = attempt;
      set({ sending: true, failure: undefined });
      try { await call("accounts.signin.code", { signinId: progress.signinId, code: code.trim() }, options); }
      catch (failure) { if (at === attempt) set({ failure }); }
      finally { if (at === attempt) set({ sending: false }); }
    },
    clearFailure() { if (state.failure !== undefined) set({ failure: undefined }); },
    back,
  };
}
