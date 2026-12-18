import { PROTOCOL_GENERATION, type BackendDescription, type DeviceKind, type DeviceView, type RunningWork } from "@minicode/protocol";
import { buildLabel, commandLabel, deviceBuildLabel, deviceUpdateNote, runningItems, systemLabel, type MachineRelease } from "../../src/backendLabels";
import { deviceKindLabel, formatSessionTitle, sessionIdLine, type HarnessId } from "../../src/labels";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const STAMP = { committedAt: 1_760_000_000, commit: "a1b2c3d4e5f6", dirty: false };
const BUILDS: { release: MachineRelease | null; build: string | null }[] = [
  { release: null, build: null },
  { release: null, build: "dev-build" },
  { release: { version: "0.4.0" }, build: "dev-build" },
  { release: { version: "0.4.0", stamp: STAMP }, build: "dev-build" },
  { release: { stamp: { ...STAMP, dirty: true } }, build: null },
  { release: { version: "" }, build: "" },
];
const DEVICES: Pick<DeviceView, "appVersion" | "appStamp" | "appProtocol">[] = [
  {},
  { appVersion: "1.2.0", appProtocol: PROTOCOL_GENERATION },
  { appVersion: "1.2.0", appStamp: { ...STAMP, dirty: true }, appProtocol: PROTOCOL_GENERATION - 1 },
  { appStamp: STAMP, appProtocol: PROTOCOL_GENERATION + 1 },
];
const SYSTEMS: Pick<BackendDescription, "platform" | "arch">[] = [
  { platform: "darwin", arch: "aarch64" },
  { platform: "darwin", arch: "x86_64" },
  { platform: "linux", arch: "aarch64" },
  { platform: "unknown" as BackendDescription["platform"], arch: "riscv64" },
];
const RUNNING: RunningWork[] = [
  { total: 0 },
  { total: 3, kinds: { session: 2, terminal: 1 } },
  { total: 4, kinds: { accountRefresh: 2, report: 1, terminal: 0, textRun: 1 } },
  { total: 1, kinds: { newKind: 1 } },
];
const KINDS: DeviceKind[] = ["desktop", "mobile", "web", "unknown"];
const METHODS = ["sessions.send", "sessions.cancel", "sessions.editLastTurn", "files.write"];
const TITLES: { harness: HarnessId; title: string }[] = [
  { harness: "claude", title: "Plan the trip" },
  { harness: "codex", title: "  Spaced\t" },
  { harness: "opencode", title: "   " },
  { harness: "pi", title: "" },
  { harness: "claude", title: "\u00a0Wide\u3000" },
];
const ID_LINES: { sessionId: string; harness: string; harnessSessionId: string | null }[] = [
  { sessionId: "s-1", harness: "claude", harnessSessionId: "c-9" },
  { sessionId: "s-1", harness: "claude", harnessSessionId: null },
  { sessionId: "s-2", harness: "codex", harnessSessionId: "x-7" },
  { sessionId: "s-3", harness: "opencode", harnessSessionId: "o-1" },
  { sessionId: "s-4", harness: "pi", harnessSessionId: "p-2" },
  { sessionId: "s-5", harness: "newcli", harnessSessionId: "n-3" },
  { sessionId: "s-6", harness: "codex", harnessSessionId: "" },
];

export const LABEL_VECTORS: Record<string, () => string> = {
  "labels/backend": () =>
    vectorFile([
      ...BUILDS.map((input) => ({ input: { build: input }, output: buildLabel(input.release ?? undefined, input.build) })),
      ...DEVICES.map((device) => ({ input: { device }, output: { build: deviceBuildLabel(device), note: deviceUpdateNote(device) } })),
      ...SYSTEMS.map((system) => ({ input: { system }, output: systemLabel(system) })),
      ...RUNNING.map((running) => ({ input: { running }, output: runningItems(running) })),
      ...KINDS.map((kind) => ({ input: { kind }, output: deviceKindLabel(kind) })),
      ...METHODS.map((method) => ({ input: { method }, output: commandLabel(method) })),
    ]),
  "labels/format-session-title": () =>
    vectorFile(TITLES.map((input) => ({ input, output: formatSessionTitle(input.harness, input.title) }))),
  "labels/session-id-line": () =>
    vectorFile(ID_LINES.map((input) => ({ input, output: sessionIdLine(input.sessionId, input.harness, input.harnessSessionId) }))),
};
