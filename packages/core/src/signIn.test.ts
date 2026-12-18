import { afterEach, expect, it, vi } from "vitest";
import type { Subscription, SubscriptionHandlers } from "@minicode/host";
import type { SignInProgress } from "@minicode/protocol";
import { forgetAccounts, type SignInSubscribe } from "./accounts";
import { createSignIn, SIGN_IN_LOST_TEXT } from "./signIn";

const ENV = "sign-in-machine";
afterEach(() => forgetAccounts(ENV));

function machine(start: (params: { provider: string; flow: string }) => Promise<SignInProgress> = async params => progress(`signin-${params.provider}`)) {
  const topics: SubscriptionHandlers<"accounts.signin">[] = [];
  const subscribe: SignInSubscribe = (_params, handlers) => {
    topics.push(handlers);
    return { close() {}, restart() {}, input() {} } satisfies Subscription;
  };
  const call = vi.fn(async (method: string, params: unknown) => {
    if (method === "accounts.signin.start") return start(params as { provider: string; flow: string });
    return {};
  });
  const signIn = createSignIn({ call: call as never, subscribe, env: ENV });
  const push = (value: SignInProgress | null) => { for (const topic of topics) topic.event(value, "1"); };
  const cancels = () => call.mock.calls.filter(([method]) => method === "accounts.signin.cancel").map(([, params]) => params);
  return { signIn, call, push, cancels };
}
const progress = (signinId: string, state: SignInProgress["state"] = "waiting"): SignInProgress =>
  ({ signinId, provider: "claude", flow: "code", state, url: "https://synthetic.test/sign-in" }) as SignInProgress;

it("starts the phone's flow, follows its topic, and remembers a vanished attempt as ended", async () => {
  const { signIn, call, push } = machine();
  const detach = signIn.attach();
  await signIn.start("codex");
  expect(call).toHaveBeenCalledWith("accounts.signin.start", { provider: "codex", flow: "device" }, { env: ENV });
  push(progress("signin-codex", "unknown"));
  expect(signIn.getState().progress?.state).toBe("unknown");
  push(null);
  expect(signIn.getState().progress).toMatchObject({ state: "failed", error: SIGN_IN_LOST_TEXT });
  detach();
});

it("cancels a waiting or late attempt it leaves, never a committing one", async () => {
  let answer!: (value: SignInProgress) => void;
  const late = machine(() => new Promise(resolve => { answer = resolve; }));
  const detach = late.signIn.attach();
  void late.signIn.start("claude");
  detach();
  answer(progress("late"));
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(late.cancels()).toEqual([{ signinId: "late" }]);

  const committing = machine();
  const leave = committing.signIn.attach();
  await committing.signIn.start("claude");
  committing.push(progress("signin-claude", "exchanging"));
  leave();
  expect(committing.cancels()).toEqual([]);
});

it("sends a trimmed code, stays busy until the machine answers, and lands once", async () => {
  const { signIn, call, push } = machine();
  const detach = signIn.attach();
  await signIn.start("claude");
  const sent = signIn.submitCode("  synthetic#code \n");
  expect(signIn.getState().sending).toBe(true);
  await sent;
  expect(signIn.getState().sending).toBe(false);
  expect(call).toHaveBeenCalledWith("accounts.signin.code", { signinId: "signin-claude", code: "synthetic#code" }, { env: ENV });
  const landed = progress("signin-claude", "succeeded");
  push(landed);
  push({ ...landed, accountId: "again" });
  expect(signIn.getState().landed).toBe(landed);
  detach();
});
