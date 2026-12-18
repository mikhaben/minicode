import { MACHINE_STATUS_WORD, type MachineStatusKind } from "./machineStatus";

const EXPO_ERRORS: Readonly<Record<string, string>> = {
  InvalidCredentials: "Expo rejected this app’s push credentials",
  MessageTooBig: "Expo refused an alert as too big",
};
/** What `lastError`, the code of Expo's last refusal, tells the user; a code this build doesn't know still names itself. */
export function pushErrorText(code: string): string {
  return EXPO_ERRORS[code] ?? `Expo refused the last alert: ${code}`;
}

export function pushTokenFailure(reason: string): string {
  return `Couldn’t get a push token: ${reason}`;
}

export type PushRowKind = "loading" | "on" | "off" | "connecting" | "offline" | "refused" | "expo";
export type PushTone = "warn" | "idle" | "bad";
/** One machine on a phone's Notifications page. `word` is empty for `on` and `loading`, which show no sentence. */
export type PushRow = { kind: PushRowKind; word: string; tone?: PushTone };

/**
 * What stands between this phone and a machine's alerts, the most immediate first: the connection, a refused registration,
 * the machine's switch, then Expo's last refusal. `on` is undefined until the machine has said; `problem` is a failed read or write there.
 */
export function pushRow({ name, status, on, refused, problem, lastError }: {
  name: string; status: MachineStatusKind | undefined; on?: boolean; refused?: string; problem?: string; lastError?: string | null;
}): PushRow {
  if (status === undefined) return { kind: "loading", word: "" };
  if (status === "connecting" || status === "reconnecting") return { kind: "connecting", word: MACHINE_STATUS_WORD[status], tone: "idle" };
  if (status !== "online") return { kind: "offline", word: MACHINE_STATUS_WORD[status], tone: "idle" };
  if (refused) return { kind: "refused", word: `Not registered on ${name}: ${refused}`, tone: "bad" };
  if (problem) return { kind: "refused", word: problem, tone: "bad" };
  if (on === undefined) return { kind: "loading", word: "" };
  if (!on) return { kind: "off", word: `Off on ${name}`, tone: "warn" };
  if (lastError) return { kind: "expo", word: pushErrorText(lastError), tone: "bad" };
  return { kind: "on", word: "" };
}

const TONE_ORDER: readonly PushTone[] = ["bad", "warn", "idle"];
/** The tone of the Settings row's dot: the worst fault among a phone's machines, none when they're all fine or still connecting. */
export function pushAttention(rows: readonly PushRow[]): PushTone | undefined {
  const faults = rows.filter(row => row.kind !== "on" && row.kind !== "loading" && row.kind !== "connecting");
  return TONE_ORDER.find(tone => faults.some(row => row.tone === tone));
}
