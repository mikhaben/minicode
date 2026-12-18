import { host, type HostDataSource } from "@minicode/host";
import type { AccountRotationSetParams, AccountRotationView, AccountsSnapshot, AccountView } from "@minicode/protocol";
import { dayTimeText } from "./accountWindow";
import type { ClockFormat } from "./time";
import { accountStoreWriter, readAccounts, type AccountsEntry } from "./accounts";

/** Existing records, including excluded ones; a login held in several places still counts once. */
export function rotationAccounts(snapshot: AccountsSnapshot | undefined): AccountView[] {
  const distinct = new Map((snapshot?.accounts ?? []).map(account => [account.id, account]));
  return [...distinct.values()].sort((a, b) => Number(b.placeIds.length > 0) - Number(a.placeIds.length > 0));
}

/** A missing rotation view is not a capability gate; only missing/stale accounts or credential custody prevents edits. */
export function rotationControlIssue(entry: AccountsEntry | undefined, unmanagedNote = "Turn on Manage credentials to edit auto-rotate"): string | null {
  if (entry?.error) return entry.error;
  if (!entry?.snapshot) return "Loading accounts";
  switch (entry.snapshot.manager.status) {
    case "managing": return null;
    case "initializing": return "Preparing to manage credentials";
    case "managedElsewhere": return `Credentials managed by ${entry.snapshot.manager.namespace ?? "another daemon"}`;
    case "unmanaged": return unmanagedNote;
    case "unknown": return "Credential manager unavailable";
  }
}

/** The daemon's state only: no client selection, inferred blocker kinds or rotation timers. */
export function rotationStatus(rotation: AccountRotationView | null | undefined): string {
  switch (rotation?.state) {
    case undefined: return "Off";
    case "off": return "Off";
    case "observing": return "On";
    case "waiting": return rotation.error ? "Waiting" : "Waiting for tools";
    case "switching": return "Switching login";
    case "resuming": return "Resuming conversations";
    case "blocked": return "Rotation blocked";
    case "unknown": return "Rotation status unavailable";
  }
}

type RotationEdit = Exclude<AccountRotationSetParams, { kind: "unknown" }>;

/**
 * One atomic field edit on the captured machine, through `call` (the app's host; the global facade
 * by default). A newer topic item or forgotten machine wins over a late reply.
 */
export async function setAccountRotation(env: string | undefined, edit: RotationEdit, call: HostDataSource["call"] = host.call): Promise<AccountsSnapshot> {
  const previous = readAccounts(env)[edit.provider];
  const writer = accountStoreWriter(env);
  const snapshot = await call("accounts.rotation.set", edit, env === undefined ? undefined : { env });
  if (readAccounts(env)[edit.provider] === previous) writer.setAccounts(edit.provider, { snapshot, error: null });
  return snapshot;
}

/** What the auto-rotate row says under its title, from the daemon's state. */
export type RotationLine =
  | { kind: "off" }
  | { kind: "on" }
  | { kind: "switching"; fromAccountId: string | null; toAccountId: string | null; waiting: number; resumeAt: number | null }
  | { kind: "blocked"; error: string | null; resumeAt: number | null }
  | { kind: "waiting"; error: string; resumeAt: number | null }
  | { kind: "unknown" };

/** A provider's auto-rotate row: the switch, its state line and one pill per login, each in or out of rotation. */
export type RotationRow = {
  enabled: boolean;
  line: RotationLine;
  logins: { accountId: string; included: boolean }[];
};

/** The row, or none for a provider with fewer than two logins, which has nothing to rotate to (Minicode's rule). */
export function rotationRow(snapshot: AccountsSnapshot | undefined): RotationRow | null {
  const accounts = rotationAccounts(snapshot);
  if (accounts.length < 2) return null;
  const rotation = snapshot?.rotation;
  const excluded = rotation?.excludedAccountIds ?? [];
  return {
    enabled: rotation?.enabled ?? false,
    line: rotationLine(rotation),
    logins: accounts.map(account => ({ accountId: account.id, included: !excluded.includes(account.id) })),
  };
}

function rotationLine(rotation: AccountRotationView | null | undefined): RotationLine {
  switch (rotation?.state) {
    case undefined: case "off": return { kind: "off" };
    case "observing": return { kind: "on" };
    case "waiting":
      if (rotation.error) return { kind: "waiting", error: rotation.error, resumeAt: rotation.nextResumeAt ?? null };
      return { kind: "switching", fromAccountId: rotation.fromAccountId ?? null, toAccountId: rotation.toAccountId ?? null, waiting: rotation.blockedSessions?.length ?? 0, resumeAt: rotation.nextResumeAt ?? null };
    case "switching": case "resuming":
      return { kind: "switching", fromAccountId: rotation.fromAccountId ?? null, toAccountId: rotation.toAccountId ?? null, waiting: rotation.blockedSessions?.length ?? 0, resumeAt: rotation.nextResumeAt ?? null };
    case "blocked": return { kind: "blocked", error: rotation.error ?? null, resumeAt: rotation.nextResumeAt ?? null };
    case "unknown": return { kind: "unknown" };
  }
}

/** The state line's words; a switch names its two logins separately, so the app can draw the move between them. */
export function rotationLineText(line: RotationLine, now: number, clock: ClockFormat, locale?: string): string {
  switch (line.kind) {
    case "off": return "Off";
    case "on": return "On · moves to the next login when one runs out";
    case "unknown": return "Rotation status unavailable";
    case "waiting": return ["Waiting", line.error, line.resumeAt != null ? `next attempt ${dayTimeText(line.resumeAt, now, clock, locale)}` : ""].filter(Boolean).join(" · ");
    case "blocked": {
      const until = line.resumeAt != null ? ` until ${dayTimeText(line.resumeAt, now, clock, locale)}` : "";
      return `${line.error ?? "Every included login is out"}${until}`;
    }
    case "switching": return [
      line.waiting ? `${line.waiting} ${line.waiting === 1 ? "chat waits" : "chats wait"} for a tool` : "",
      line.resumeAt != null ? `next attempt ${dayTimeText(line.resumeAt, now, clock, locale)}` : "",
    ].filter(Boolean).join(" · ");
  }
}

/** A login the running switch moves out of its place, or into it. */
export function rotationSwap(rotation: AccountRotationView | null | undefined, accountId: string): "out" | "in" | null {
  if (rotation?.state !== "waiting" && rotation?.state !== "switching" && rotation?.state !== "resuming") return null;
  return rotation.fromAccountId === accountId ? "out" : rotation.toAccountId === accountId ? "in" : null;
}
