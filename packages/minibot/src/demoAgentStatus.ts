import type { AgentStatusFields, AgentTurnView } from "@minicode/core";
import type { AgentMessage, Session } from "@minicode/protocol";
import { agentStatus, reportAgentStatus, sessionAgentStatus, turnAgentStatus, type AgentStatusView, type ReadFields } from "./agentStatus";

export type AgentStatusSample = { id: string; view: AgentStatusView; row?: AgentStatusFields & ReadFields; session?: Session; turn?: AgentTurnView; messages?: readonly AgentMessage[] };

const child: Session = {
  id: "status-child", title: "Status child", cwd: "/synthetic/minibot", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", busy: false,
  blocks: [{ id: "u", role: "user", text: "Inspect the project", turn: { runId: "status-run", state: "settled" } }, { id: "read", role: "tool", title: "Read README.md", kind: "read", status: "completed" }],
};
const rowSamples: { id: string; row: AgentStatusFields & ReadFields; session?: Session }[] = [
  { id: "starting", row: { status: "running" } },
  { id: "reading", row: { status: "running" }, session: child },
  { id: "editing", row: { status: "running" }, session: { ...child, blocks: [...child.blocks!, { id: "edit", role: "tool", title: "Edit README.md", kind: "edit", status: "in_progress" }] } },
  { id: "approval", row: { status: "running", needsInput: true } },
  { id: "question", row: { needsInput: true, attention: { kind: "question", title: "Which project?" } } },
  { id: "background", row: { backgroundTasks: 1 }, session: { ...child, backgroundTasks: ["pnpm dev"] } },
  { id: "sending", row: { sending: true } },
  { id: "done", row: { latestTurn: { runId: "r", state: "settled" }, updatedAt: 1, seenAt: null } },
  { id: "stopped", row: { latestTurn: { runId: "r", state: "stopped", stoppedBy: { kind: "user" } }, updatedAt: 1, seenAt: null } },
  { id: "failed", row: { latestTurn: { runId: "r", state: "failed" } } },
  { id: "idle", row: {} },
];
const turn: AgentTurnView = {
  kind: "agent", id: "agent:commands", state: "done", harness: "claude", model: "claude:opus", parts: [], streaming: false, copyText: "", durationMs: 120000,
  blocks: Array.from({ length: 4 }, (_, index) => ({ id: `command-${index}`, role: "tool", title: "Run tests", kind: "execute", status: "completed" })),
};
const messages: AgentMessage[] = [{ version: 1, from: child.id, to: "home", kind: "outcome", status: "settled", body: "The check is complete." }];

/** Synthetic status inputs for either renderer; importing the live entry never initializes them. */
export const AGENT_STATUS_SAMPLES: readonly AgentStatusSample[] = [
  ...rowSamples.map(sample => ({ ...sample, view: sample.session ? sessionAgentStatus(sample.row, sample.session) : agentStatus(sample.row) })),
  { id: "finished-turn", turn, view: turnAgentStatus(turn) },
  { id: "receipt", messages, view: reportAgentStatus(messages) },
];
