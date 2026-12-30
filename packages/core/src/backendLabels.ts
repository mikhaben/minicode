import { olderSide, type BackendDescription, type BuildStamp, type DeviceView, type RunningWork } from "@minicode/protocol";

/** A daemon's release version and build commit, as its welcome or machine row says them. */
export type MachineRelease = { version?: string | null; stamp?: BuildStamp | null };

/** "0.1.0 · a1b2c3d", the commit marked `-dirty` when it was built with uncommitted changes; the build id when the daemon names neither. */
export function buildLabel(release: MachineRelease | undefined, build: string | null): string | null {
  const stamp = release?.stamp;
  const commit = stamp ? `${stamp.commit.slice(0, 7)}${stamp.dirty ? "-dirty" : ""}` : null;
  return [release?.version, commit].filter(Boolean).join(" · ") || build;
}

declare const __APP_RELEASE__: MachineRelease | undefined;
/** This app's own release, as its bundler stamped it (`scripts/app-release.cjs`); none where no bundler did, as in tests. */
export const appRelease = (): MachineRelease | undefined => typeof __APP_RELEASE__ === "undefined" ? undefined : __APP_RELEASE__;

/** A paired device's app build, from the last hello it sent this machine. */
export const deviceBuildLabel = (device: Pick<DeviceView, "appVersion" | "appStamp">): string | null =>
  buildLabel({ version: device.appVersion, stamp: device.appStamp }, null);

/**
 * What to update when a device's last hello spoke another generation than this machine's backend, or `null`.
 * Whoever reads the device list is connected to that backend, so its own generation is the backend's.
 */
export function deviceUpdateNote(device: Pick<DeviceView, "appProtocol">): string | null {
  const older = device.appProtocol == null ? null : olderSide([device.appProtocol]);
  return older === "other" ? "This device's app is older than this machine's backend. Update the app."
    : older === "this" ? "This machine's backend is older than this device's app. Update the backend."
    : null;
}

/** "macOS · arm64" from a daemon's description. */
export function systemLabel(facts: Pick<BackendDescription, "platform" | "arch">): string {
  const platform =
    facts.platform === "darwin"
      ? "macOS"
      : facts.platform === "linux"
        ? "Linux"
        : "Unknown system";
  // Apple calls aarch64 arm64; Linux keeps the kernel's name.
  const arch =
    facts.platform === "darwin" && facts.arch === "aarch64" ? "arm64" : facts.arch;
  return `${platform} · ${arch}`;
}

const WORK: Record<string, [one: string, many: string]> = {
  session: ["session", "sessions"],
  terminal: ["terminal", "terminals"],
  textRun: ["text run", "text runs"],
  accountOperation: ["account operation", "account operations"],
  accountRefresh: ["account refresh", "account refreshes"],
  automationLaunch: ["automation launch", "automation launches"],
  report: ["agent report", "agent reports"],
  jobs: ["job", "jobs"],
};

export type RunningItem = { kind: string; count: number; label: string };

/** The kinds of work running now; a kind the client has no label for shows under its own name. */
export function runningItems(running: RunningWork): RunningItem[] {
  return Object.entries(running.kinds ?? {})
    .filter(([, count]) => count > 0)
    .map(([kind, count]) => ({
      kind,
      count,
      label: WORK[kind]?.[count === 1 ? 0 : 1] ?? kind,
    }));
}

/** "2 sessions, 1 terminal": what a restart or stop interrupts, or `null` when nothing runs. */
export function runningSummary(running: RunningWork | null): string | null {
  const items = running ? runningItems(running) : [];
  return items.length
    ? items.map((item) => `${item.count} ${item.label}`).join(", ")
    : null;
}

const COMMAND_LABEL: Partial<Record<string, string>> = {
  "sessions.create": "New session", "sessions.fork": "Fork chat", "sessions.send": "Message", "sessions.steer": "Steer message", "sessions.queue": "Queued message",
  "sessions.editLastTurn": "Edited message", "sessions.configure": "Model change", "sessions.cancel": "Stop",
};
/** How an unsent command reads: what it was, else its method. */
export const commandLabel = (method: string) => COMMAND_LABEL[method] ?? method;

const FORK_REFUSAL: Partial<Record<string, string>> = {
  session_running: "Wait for the current turn to finish before forking this chat.",
  session_needs_input: "Respond to the pending approval or question before forking this chat.",
  session_sending: "Wait for the message in its Undo window to send before forking this chat.",
  session_empty: "Send a message before forking this chat.",
  fork_unsupported: "Forking chats is not supported in this app.",
  ask_session: "Ask sessions cannot be forked.",
};
export const forkRefusalMessage = (reason?: string) => (reason ? FORK_REFUSAL[reason] : undefined);
