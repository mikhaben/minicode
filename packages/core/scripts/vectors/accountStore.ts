import type { SignInProgress, UsageReport } from "@minicode/protocol";
import type { SignInSubscribe } from "../../src/accounts";
import { accountStoreWriter, forgetAccounts, readSignIns, readUsage, watchSignIn } from "../../src/accounts";

const report = (at: number, used: number, identityKey = "same"): UsageReport => ({
  windows: [{ kind: "session", label: "5-hour", usedPercent: used, windowMinutes: 300, observedAt: at }, { kind: "weekly", label: "Weekly", usedPercent: used, windowMinutes: 10080, observedAt: at }],
  resets: [], fetchedAt: at, identityKey,
});
const recent = report(200, 42);
const weekly: UsageReport = { ...report(100, 12), windows: [report(100, 12).windows[1]] };
const progress = (provider: "claude" | "codex"): SignInProgress => ({ signinId: `vector-${provider}`, provider, flow: "code", state: "waiting" });
const INPUTS = [
  { kind: "usage" as const, reports: [recent, report(100, 12), weekly, { ...weekly, fetchedAt: 300 }, null] },
  { kind: "usage" as const, reports: [recent, report(100, 12, "changed")] },
  ...(["notSignedIn", "signInExpired", "noSubscription", "creditsExhausted", "notReported", "cliNotInstalled"] as const).map(reason => ({ kind: "usage" as const, reports: [recent, { windows: [], resets: [], identityKey: "same", failure: { reason, message: "Synthetic unavailable" } }] })),
  { kind: "signIn" as const, updates: [{ provider: "claude" as const, progress: progress("claude") }, { provider: "codex" as const, progress: progress("codex") }, { provider: "claude" as const, progress: null }, { provider: "codex" as const, progress: null }] },
];

export function accountStoreVectors(): string {
  const env = "account-store-vector";
  const cases = INPUTS.map(input => {
    forgetAccounts(env);
    try {
      if (input.kind === "usage") {
        const writer = accountStoreWriter(env);
        const output = input.reports.map(report => {
          writer.setUsage({ kind: "place", provider: "claude", placeId: "default" }, report);
          return structuredClone(readUsage(env)["claude:default"] ?? null);
        });
        return { input, output };
      }
      const handlers = new Map<string, Parameters<SignInSubscribe>[1]>();
      const subscribe: SignInSubscribe = (params, handler) => {
        handlers.set(params.provider, handler);
        return { close() {}, restart() {}, input() {} };
      };
      watchSignIn(env, "claude", subscribe);
      watchSignIn(env, "codex", subscribe);
      const output = input.updates.map(update => {
        handlers.get(update.provider)!.snapshot(update.progress, "vector");
        const current = readSignIns(env);
        return structuredClone({ claude: current.claude ?? null, codex: current.codex ?? null });
      });
      return { input, output };
    } finally { forgetAccounts(env); }
  });
  return `${JSON.stringify(cases, null, 2)}\n`;
}
