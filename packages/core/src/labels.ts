import type { DeviceKind, HarnessInfo, RuntimeMode, TurnHandoff } from "@minicode/protocol";

export type HarnessId = "claude" | "codex" | "opencode" | "pi" | "antigravity";

export const HARNESSES: HarnessId[] = ["claude", "codex", "opencode", "pi", "antigravity"];

export const HARNESS_LABEL: Record<HarnessId, string> = {
  claude: "claude",
  codex: "codex",
  opencode: "opencode",
  pi: "pi",
  antigravity: "antigravity",
};

export const HARNESS_TITLE: Record<HarnessId, string> = {
  claude: "Claude Code",
  codex: "Codex",
  opencode: "OpenCode",
  pi: "Pi",
  antigravity: "Antigravity",
};

/** The modes a client can pick; the wire's `unknown` is a decoding fallback, never a choice. */
export type AccessMode = Exclude<RuntimeMode, "unknown">;

export const RUNTIME_MODES: AccessMode[] = [
  "supervised",
  "auto-accept-edits",
  "auto",
  "full-access",
];

export const RUNTIME_MODE_LABEL: Record<AccessMode, string> = {
  supervised: "Supervised",
  "auto-accept-edits": "Auto-accept edits",
  auto: "Auto",
  "full-access": "Full access",
};

export const UNATTENDED_FULL_ACCESS = "Runs unattended with full access";

export function harnessAccess(mode: string, harness?: Pick<HarnessInfo, "accessModes" | "accessFallbacks">) {
  if (!harness) return { shown: mode, choices: RUNTIME_MODES };
  const known = (item: RuntimeMode): item is AccessMode => item !== "unknown";
  const choices = harness.accessModes.every(known) ? harness.accessModes : harness.accessModes.filter(known);
  const fallback = harness.accessFallbacks?.find(item => item.from === mode && choices.some(choice => choice === item.to));
  return { shown: fallback?.to ?? mode, choices };
}

/** The stored title: `"<harness> · <title>"`, or the bare harness label when empty. */
export function formatSessionTitle(harness: HarnessId, title: string): string {
  const trimmed = title.trim();
  if (!trimmed) return HARNESS_LABEL[harness];
  return `${HARNESS_LABEL[harness]} · ${trimmed}`;
}

/** The name each harness gives its own session ids, in the line Copy session ID writes (owner, 2026-10-13). */
const HARNESS_SESSION_KEY: Record<HarnessId, string> = {
  claude: "claude-code",
  codex: "codex",
  opencode: "opencode",
  pi: "pi",
  antigravity: "antigravity",
};

/**
 * Both ids of a session on one line an agent can take: `minicode-session-id:<id>`, then
 * `<harness>-session-id:<id>` once the harness has given the session one.
 */
export function sessionIdLine(sessionId: string, harness: string, harnessSessionId?: string | null): string {
  const key = HARNESS_SESSION_KEY[harness as HarnessId] ?? harness;
  return harnessSessionId ? `minicode-session-id:${sessionId} ${key}-session-id:${harnessSessionId}` : `minicode-session-id:${sessionId}`;
}

/** Title without the harness prefix stored for the tab strip. */
export function sessionDisplayTitle(title: string, harness: HarnessId): string {
  const prefix = `${HARNESS_LABEL[harness]} · `;
  if (title.startsWith(prefix)) return title.slice(prefix.length);
  if (title === HARNESS_LABEL[harness] || title === HARNESS_TITLE[harness]) {
    return "New session";
  }
  return title;
}

const APP_LABEL = new Map([["minicode", "Minicode"], ["minibot", "Mini"]]);

/** The product name of the app a paired device acts for; an app this build doesn't name shows its id (MiniBot D-DEVICES). */
export function appLabel(app: string): string {
  return APP_LABEL.get(app) ?? app;
}

const DEVICE_KIND_LABEL: Record<DeviceKind, string> = { desktop: "Computer", mobile: "Phone", web: "Browser", unknown: "Device" };

/** What a paired device is, without a product name; the app label beside it names the product. */
export function deviceKindLabel(kind: DeviceKind): string {
  return DEVICE_KIND_LABEL[kind];
}

/** The display names machines described for harness ids, from `backend.describe` (backend K8). */
const describedTitles = new Map<string, string>();

/** Keeps the display names a machine's `backend.describe` lists, so a harness this build doesn't name shows its own. */
export function rememberHarnessTitles(harnesses: readonly { id: string; displayName: string }[]): void {
  for (const harness of harnesses) describedTitles.set(harness.id, harness.displayName);
}

/** A harness's product name: this build's, else the one a machine described, else the id. */
export function harnessTitle(harness: string): string {
  return HARNESS_TITLE[harness as HarnessId] ?? describedTitles.get(harness) ?? harness;
}

/**
 * "Switches to Codex after this turn" while the running turn's harness differs from the
 * session's, which the next turn runs on (D243); null otherwise.
 */
export function harnessSwitchLabel(sessionHarness: string, runningTurnHarness: string | undefined): string | null {
  if (!runningTurnHarness || runningTurnHarness === sessionHarness) return null;
  return `Switches to ${harnessTitle(sessionHarness)} after this turn`;
}

/** "Continued from Claude Code · 12 messages", with "· 3 omitted" only when some were left out (D243). */
export function handoffLabel(handoff: Pick<TurnHandoff, "from" | "messages" | "omitted">): string {
  const count = `${handoff.messages} ${handoff.messages === 1 ? "message" : "messages"}`;
  const omitted = handoff.omitted > 0 ? ` · ${handoff.omitted} omitted` : "";
  return `Continued from ${harnessTitle(handoff.from)} · ${count}${omitted}`;
}
