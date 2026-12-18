import { agentLiveStatus } from "../../src/agentLiveStatus";
import { agentRowTime } from "../../src/agentRows";
import { chainLabel } from "../../src/agents";
import type { AgentStatusFields } from "../../src/agentRows";
import type { BackgroundWork, workStatus } from "../../src/workStatus";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const ROWS: { name: string; row: AgentStatusFields; followed?: { turn?: ReturnType<typeof workStatus>; background?: BackgroundWork } }[] = [
  { name: "nothing", row: {} },
  { name: "a question", row: { needsInput: true, attention: { kind: "question", title: "Pick" } as never } },
  { name: "an approval", row: { needsInput: true } },
  { name: "a failed turn", row: { latestTurn: { runId: "r", state: "failed" } } },
  { name: "deleted by you", row: { tombstone: { title: "x", deletedAt: 5, deletedBy: { kind: "user" }, affected: 1 } as never } },
  { name: "deleted by an agent", row: { tombstone: { title: "x", deletedAt: 5, deletedBy: { kind: "agent" }, affected: 1 } as never } },
  { name: "archived", row: { archived: true } },
  { name: "archived by the daemon", row: { archived: true, archivedBy: { kind: "daemon" } } },
  { name: "archived by an automation", row: { archived: true, archivedBy: { kind: "automation" } } },
  { name: "running, messaged", row: { status: "running", latestTurn: { runId: "r", state: "running", lastUserInputAt: 5 } } },
  { name: "running with followed words", row: { status: "running" }, followed: { turn: { key: "k", label: "Reading file…", live: false, wave: true } } },
  { name: "running, model changed after", row: { status: "running", latestTurn: { runId: "r", state: "running", lastUserInputAt: 5 }, lastUserChange: { at: 9, changes: [{ kind: "model" }] } } },
  { name: "sending", row: { sending: true } },
  { name: "sending with background agents", row: { sending: true, backgroundTasks: 2, backgroundAgents: 1 } },
  { name: "background commands", row: { backgroundTasks: 2 } },
  { name: "background with followed titles", row: { backgroundTasks: 1 }, followed: { background: { tasks: ["pnpm dev"] } } },
  { name: "effort changed", row: { lastUserChange: { at: 9, changes: [{ kind: "modelSetting", key: "reasoningEffort" }] }, latestTurn: { runId: "r", state: "settled", endedAt: 5 } } },
  { name: "harness switched", row: { lastUserChange: { at: 9, changes: [{ kind: "harness", to: "codex" }] } } },
  { name: "an unknown harness", row: { lastUserChange: { at: 9, changes: [{ kind: "harness", to: "future" }] } } },
  { name: "several settings", row: { lastUserChange: { at: 9, changes: [{ kind: "model" }, { kind: "runtimeMode" }] } } },
  { name: "access changed", row: { lastUserChange: { at: 9, changes: [{ kind: "runtimeMode" }] } } },
  { name: "a change before the turn ended", row: { lastUserChange: { at: 3, changes: [{ kind: "model" }] }, latestTurn: { runId: "r", state: "settled", endedAt: 5 } } },
  { name: "answered you", row: { latestTurn: { runId: "r", state: "settled", provenance: { initiatedBy: { kind: "user" }, exchangeId: "e" } } } },
  { name: "done", row: { latestTurn: { runId: "r", state: "settled" } } },
  { name: "stopped by you", row: { latestTurn: { runId: "r", state: "stopped", stoppedBy: { kind: "user" } } } },
  { name: "interrupted", row: { latestTurn: { runId: "r", state: "interrupted" } } },
  { name: "an interrupted session", row: { status: "interrupted" } },
];
type ChainRow = { id: string; title: string; parentSessionId?: string };
const CHAIN_TREE: ChainRow[] = [
  { id: "child", title: "Child", parentSessionId: "root" },
  { id: "grand", title: "Grand", parentSessionId: "child" },
  { id: "great", title: "Great", parentSessionId: "grand" },
  { id: "deep", title: "Deep", parentSessionId: "great" },
  { id: "loose", title: "Loose", parentSessionId: "elsewhere" },
  { id: "orphan", title: "Orphan" },
];
const CHAIN_LABELS: { name: string; rows: ChainRow[]; rootId: string; sessionId: string }[] = [
  { name: "a direct child is its own title", rows: CHAIN_TREE, rootId: "root", sessionId: "child" },
  { name: "a grandchild chains from the root's child", rows: CHAIN_TREE, rootId: "root", sessionId: "grand" },
  { name: "the deepest followed level still chains", rows: CHAIN_TREE, rootId: "root", sessionId: "great" },
  { name: "past the depth limit only the title is left", rows: CHAIN_TREE, rootId: "root", sessionId: "deep" },
  { name: "a session outside the root is its own title", rows: CHAIN_TREE, rootId: "root", sessionId: "loose" },
  { name: "a parentless session is its own title", rows: CHAIN_TREE, rootId: "root", sessionId: "orphan" },
  { name: "an unlisted session has no label", rows: CHAIN_TREE, rootId: "root", sessionId: "missing" },
  { name: "a nested root chains below it", rows: CHAIN_TREE, rootId: "child", sessionId: "great" },
];

const TIME_ROWS: { name: string; row: AgentStatusFields & { createdAt?: number } }[] = [
  { name: "nothing", row: { createdAt: 1 } },
  { name: "sending", row: { sending: true, createdAt: 1 } },
  { name: "deleted", row: { tombstone: { title: "x", deletedAt: 50, deletedBy: { kind: "user" }, affected: 1 } as never } },
  { name: "archived at a time", row: { archived: true, archivedAt: 40 } },
  { name: "archived without a time", row: { archived: true } },
  { name: "changed after the turn", row: { lastUserChange: { at: 30, changes: [{ kind: "model" }] }, latestTurn: { runId: "r", state: "settled", startedAt: 5, endedAt: 9 } } },
  { name: "done with its duration", row: { latestTurn: { runId: "r", state: "settled", startedAt: 5, endedAt: 9 } } },
  { name: "done without a start", row: { latestTurn: { runId: "r", state: "settled", endedAt: 9 } } },
  { name: "done ending before it started", row: { latestTurn: { runId: "r", state: "settled", startedAt: 12, endedAt: 9 } } },
  { name: "done without an end", row: { latestTurn: { runId: "r", state: "settled", startedAt: 5 } } },
  { name: "failed with its duration", row: { latestTurn: { runId: "r", state: "failed", startedAt: 5, endedAt: 7 } } },
  { name: "running, messaged", row: { status: "running", latestTurn: { runId: "r", state: "running", startedAt: 5, lastUserInputAt: 8 } } },
  { name: "running, changed after the message", row: { status: "running", latestTurn: { runId: "r", state: "running", startedAt: 5, lastUserInputAt: 8 }, lastUserChange: { at: 11, changes: [{ kind: "runtimeMode" }] } } },
  { name: "running, answered you without a message time", row: { status: "running", latestTurn: { runId: "r", state: "running", startedAt: 5, provenance: { initiatedBy: { kind: "user" }, exchangeId: "e" } } } },
  { name: "running from its turn start", row: { status: "running", latestTurn: { runId: "r", state: "running", startedAt: 5 }, createdAt: 1 } },
  { name: "running before any turn", row: { status: "running", createdAt: 1 } },
  { name: "waiting before any turn", row: { needsInput: true, createdAt: 1 } },
  { name: "waiting in a turn without a start", row: { needsInput: true, latestTurn: { runId: "r", state: "running" }, createdAt: 1 } },
  { name: "background from its turn start", row: { backgroundTasks: 2, latestTurn: { runId: "r", state: "settled", startedAt: 5, endedAt: 9 } } },
];

export const AGENT_ROW_VECTORS: Record<string, () => string> = {
  "agent-rows/status": () =>
    vectorFile(ROWS.map((input) => ({ input, output: agentLiveStatus(input.row, input.followed) }))),
  "agent-rows/time": () =>
    vectorFile(TIME_ROWS.map((input) => ({ input, output: agentRowTime(input.row) }))),
  "agents/chain-label": () =>
    vectorFile(CHAIN_LABELS.map((input) => ({ input, output: chainLabel(input.rows, input.rootId, input.sessionId) }))),
};
