import type { HostDataSource } from "@minicode/host";
import type { AccountsSnapshot, UsageConsumeResetCreditParams, UsageReport, UsageReset } from "@minicode/protocol";
import { accountLabelKey, accountStoreWriter, readAccounts, readUsage } from "./accounts";
import {
  accountChangePreview, LOGIN_PROVIDERS, sendPlaceChange, servedReport, sessionsStopped,
  type LoginProvider, type LoginView, type PlaceAction, type ProviderLogins,
} from "./accountsView";
import { loginUsageSources, nextReset, resetPlaceId, usageSourceKey } from "./loginUsage";

type Call = HostDataSource["call"];

async function finishRefreshes(requests: Promise<void>[]) {
  const failure = (await Promise.allSettled(requests)).find(result => result.status === "rejected");
  if (failure) throw failure.reason;
}

export async function refreshAccounts(call: Call, env: string): Promise<void> {
  const writer = accountStoreWriter(env);
  await finishRefreshes(LOGIN_PROVIDERS.map(async provider => {
    const before = readAccounts(env)[provider];
    const snapshot = await call("accounts.keepAlive", { provider }, { env });
    if (readAccounts(env)[provider] === before) writer.setAccounts(provider, { snapshot, error: null });
    const current = readAccounts(env)[provider];
    await finishRefreshes(loginUsageSources(provider, current?.snapshot).map(async source => {
      const key = usageSourceKey(source), held = readUsage(env)[key];
      const reply = await call("usage.get", { source }, { env });
      if (reply.kind === "fetch" && readAccounts(env)[provider] === current && readUsage(env)[key] === held) {
        writer.setUsage(source, reply.usage);
      }
    }));
  }));
}

const labelWrites = new Map<string, Promise<void>>();

export async function saveAccountLabel(call: Call, env: string | undefined, loginId: string, name: string): Promise<void> {
  const machine = env ?? "";
  const previous = labelWrites.get(machine) ?? Promise.resolve();
  const write = previous.catch(() => {}).then(async () => {
    const options = env === undefined ? undefined : { env };
    const current = (await call("settings.get", { keys: ["accounts.labels"] }, options)).values.find(item => item.key === "accounts.labels");
    if (!current) throw new Error("The machine did not return accounts.labels");
    const value = { ...current.value }, key = accountLabelKey(loginId), label = name.trim();
    if (label) value[key] = label;
    else delete value[key];
    await call("settings.set", { key: "accounts.labels", value }, options);
  });
  labelWrites.set(machine, write);
  try { await write; }
  finally { if (labelWrites.get(machine) === write) labelWrites.delete(machine); }
}

export type StopChoice = "stop" | "keep";
export type StopAsk = { count: number; keepable: boolean; refusal?: unknown };
export type AskStop = (ask: StopAsk) => Promise<StopChoice | undefined>;
export type PlaceChange = { call: Call; env: string; view: ProviderLogins; login: LoginView; action: PlaceAction; placeId: string };

export const refusedInUse = (error: unknown) => (error as { wire?: { reason?: string } } | null)?.wire?.reason === "account_in_use";

export async function changePlace(change: PlaceChange, ask: AskStop, picked?: StopChoice): Promise<boolean> {
  const { call, env, view, login, action, placeId } = change;
  const preview = accountChangePreview(view, login, placeId, action);
  const choice = picked ?? (preview.sessions > 0 ? await ask({ count: preview.sessions, keepable: preview.canKeepRunning }) : undefined);
  if (preview.sessions > 0 && !choice) return false;
  const keepRunning = choice === "keep", force = preview.sessions > 0 && !keepRunning;
  try {
    await sendPlaceChange(call, env, view.provider, login, action, placeId, force, keepRunning);
    return true;
  } catch (error) {
    if (force || keepRunning || !refusedInUse(error)) throw error;
    const places = readAccounts(env)[view.provider]?.snapshot?.places ?? view.places;
    const again = await ask({ count: Math.max(1, sessionsStopped(action, login, placeId, places)), keepable: preview.canKeepRunning, refusal: error });
    if (!again) return false;
    await sendPlaceChange(call, env, view.provider, login, action, placeId, again === "stop", again === "keep");
    return true;
  }
}

export type ResetRequest = { credit: UsageReset; params: UsageConsumeResetCreditParams & { provider: "claude" | "codex" | "antigravity" } };

export function resetRequest(
  env: string,
  provider: LoginProvider,
  snapshot: AccountsSnapshot | undefined,
  usage: Readonly<Record<string, UsageReport>>,
  loginId: string,
): ResetRequest | null {
  const account = snapshot?.accounts.find(item => item.id === loginId);
  if (!snapshot || !account || provider === "opencode") return null;
  const report = servedReport(provider, account, snapshot, usage);
  const placeId = resetPlaceId(account.placeIds, snapshot.places), credit = nextReset(report?.resets ?? []);
  if (!placeId || !credit) return null;
  return {
    credit,
    params: {
      provider, accountId: placeId, creditId: credit.id, expectedIdentityKey: account.identityKey,
      idempotencyKey: `${env}:${loginId}:${credit.id}:${report?.fetchedAt ?? "unread"}`,
    },
  };
}
