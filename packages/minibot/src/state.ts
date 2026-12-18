import { createPreviewData, NOTARY_DONE } from "./fixtures";
import type {
  FixtureSettings,
  PreviewData,
  ThreadItem,
  SideTaskState,
  ArchivedMain,
} from "./types";
import type { Connection, Release, Scenario } from "./source";
export type MinibotState = FixtureSettings & {
  preview: PreviewData;
  connection: Connection;
  release: Release;
  releaseAlways: boolean;
  firstRun: boolean;
  threadId: string;
  thread: ThreadItem[];
  fileUndone: boolean;
  tasks: SideTaskState[];
  archives: ArchivedMain[];
  forms: {
    connectorError: string | null;
    pairError: string | null;
    sshError: string | null;
  };
};
export function initialState(scenario: Scenario): MinibotState {
  const preview = createPreviewData(scenario === "long-values" || scenario === "empty" || scenario === "loading" || scenario === "error" || scenario === "offline" || scenario === "permission-denied" ? scenario : "populated");
  const f = preview.data;
  const release: Release =
    scenario === "working"
      ? "running"
      : scenario === "caught-up"
        ? "done"
        : "pending";
  return {
    preview,
    connection:
      (scenario === "offline" || scenario === "error" || scenario === "permission-denied")
        ? { kind: "offline" }
        : (scenario === "connecting" || scenario === "loading")
          ? { kind: "connecting", step: "reach" }
          : { kind: "online" },
    release,
    releaseAlways: false,
    firstRun: scenario === "first-run" || scenario === "empty" || scenario === "loading" || scenario === "error",
    threadId: "main-thread-0",
    thread: scenario === "first-run" ? [] : f.thread,
    tasks:
      scenario === "first-run"
        ? []
        : f.tasks.map((t) =>
            t.id === "notary" && release === "done"
              ? {
                  ...t,
                  status: {
                    kind: "done",
                    text: "Four of five poll every 20–30 s",
                  },
                  thread: [structuredClone(NOTARY_DONE)],
                }
              : t,
          ),
    archives: f.archives,
    fileUndone: false,
    mini: f.mini,
    alwaysAllowed: f.alwaysAllowed,
    memory: f.memory,
    routines: f.routines,
    connectors: f.connectors,
    plugins: f.plugins,
    approvals: f.approvals,
    chats: f.chats,
    notifications: f.notifications,
    engine: f.engine,
    machines: f.machines,
    devices: f.devices,
    forms: { connectorError: null, pairError: null, sshError: null },
  };
}
export function nextId(state: MinibotState, prefix: string): string {
  const used = new Set([
    state.threadId,
    ...state.tasks.map((t) => t.id),
    ...state.archives.map((a) => a.id),
    ...state.routines.map((r) => r.id),
    ...state.connectors.map((c) => c.id),
    ...state.machines.others.map((m) => m.id),
    ...state.memory.groups.flatMap((g) => g.items.map((i) => i.id)),
    ...[
      state.thread,
      ...state.tasks.map((t) => t.thread),
      ...state.archives.map((a) => a.items),
    ]
      .flat()
      .flatMap((i) => ("id" in i ? [i.id] : [])),
  ]);
  let n = 1;
  while (used.has(prefix + "-" + n)) n++;
  return prefix + "-" + n;
}
