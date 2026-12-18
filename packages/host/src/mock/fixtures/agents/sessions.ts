import type { AgentMessage, HostSession, KnownBlock, LastUserChange } from "@minicode/protocol";
import { WORLD } from "../../world";
import { wire } from "../../wire";
import { nativeAgents, nativeBlocks } from "./native";
import { review } from "./checkpoints";

/**
 * The `agents` scenario's tree (D237): a parent with three children started across two of its
 * turns, a grandchild, and an Operator session watching a session of another project. Every
 * timestamp sits before the demo sessions', so their order stays as it was. The running agents use
 * Pi, which has no data folder, so they never block a CLI's folder change in the demo. A session
 * the agent woke itself in after its background tests finished (backend W1) still waits on the dev
 * server it left running (W10).
 */
export const T = 1791460500000;
const atlas = WORLD.demo.find((project) => project.id === "project-atlas")!;
const notes = WORLD.demo.find((project) => project.id === "project-notes")!;

/** The text a harness gets for `messages`, as the daemon's `agent_turn_text` writes it. */
function envelope(messages: AgentMessage[]): string {
  return messages.map((message) => {
    const attributes = ([["kind", message.kind], ["status", message.status], ["from", message.from], ["to", message.to], ["generation", message.generation?.toString()], ["requestId", message.requestId], ["deliveryId", message.deliveryId]] as const)
      .filter(([, value]) => value).map(([name, value]) => `${name}="${value}"`).join(" ");
    return `<minicode ${attributes}>\n${message.body}\n</minicode>`;
  }).join("\n\n");
}

/** `mascot` is the one the agents module gave a child, its `module:agents` attribute. */
function session(id: string, project: { id: string; cwd: string }, createdAt: number, updatedAt: number, fields: Partial<HostSession>, { mascot, ...body }: Partial<HostSession["session"]> & { title: string; blocks: KnownBlock[]; mascot?: string }): HostSession {
  const list: KnownBlock[] = body.blocks;
  return { app: "minicode", projectId: project.id, revision: 1, status: "idle", createdAt, updatedAt, seenAt: updatedAt, ...(mascot ? { attributes: { "module:agents": { mascot } } } : {}), ...fields,
    session: { id, cwd: project.cwd, harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", ...body, blocks: list.map(block => {
      if (block.role !== "user" || !block.turn) return block;
      const sender = block.agentMessages?.[0]?.from ?? body.parentSessionId;
      const actor = block.actor ?? (sender ? { kind: "agent" as const, sessionId: sender } : { kind: "user" as const });
      return { ...block, actor, turn: { ...block.turn, startedAt: block.startedAt,
        ...(block.startedAt != null && block.durationMs != null ? { endedAt: block.startedAt + block.durationMs } : {}),
        provenance: block.turn.provenance ?? { initiatedBy: actor, exchangeId: block.id } } };
    }) } };
}

const task: AgentMessage = { version: 1, kind: "task", from: "agent-parent", to: "agent-token-fixer", body: "Fix the token refresh race in src/auth/refresh.ts.", generation: 1, requestId: "task-token-fixer" };
const outcome: AgentMessage = { version: 1, kind: "outcome", status: "settled", from: "agent-token-fixer", to: "agent-parent", body: "Token refresh now retries once on a 401; the race is fixed.", generation: 1, requestId: "task-token-fixer", deliveryId: "delivery-token-fixer-1" };

export const sessions = [
  session("native-agent-parent", notes, T + 64000, T + 65000, {}, { title: "Review native agents", nativeAgents, blocks: [
    { id: "native-task", role: "user", text: "Review these native runs.", startedAt: T + 64000, durationMs: 1000, turn: { runId: "native-parent-turn", state: "settled" } },
    ...nativeBlocks,
  ] }),
  session("agent-intervention-parent", notes, T + 60000, T + 61000, {}, { title: "Review child interactions", blocks: [
    { id: "interventions-task", role: "user", text: "Review the agents while I work with them.", startedAt: T + 60000, durationMs: 1000, turn: { runId: "interventions", state: "settled" } },
  ] }),
  ...(["user", "stop", "settings", "archive"] as const).map((kind, index) => session(`agent-intervention-${kind}`, notes, T + 60010 + index, T + 62000, { ...(kind === "archive" ? { archived: true, archivedAt: T + 62500 } : {}) }, {
    title: { user: "User-directed check", stop: "Stopped check", settings: "Settings check", archive: "Archived check" }[kind]!, parentSessionId: "agent-intervention-parent", mascot: "frog", blocks: [
      { id: `intervention-${kind}`, role: "user", text: kind === "user" ? "Check my change too." : "Check the result.", actor: kind === "user" ? { kind: "user" } : { kind: "agent", sessionId: "agent-intervention-parent" }, startedAt: T + 61000,
        durationMs: 1000, turn: { runId: `run-${kind}`, state: kind === "stop" ? "stopped" : "settled", ...(kind === "stop" ? { stoppedBy: { kind: "user" } } : {}) } },
    ],
  })),
  session("agent-parent", atlas, T, T + 36000, { checkpoint: review }, { title: "Harden token refresh", blocks: [
    { id: "agent-parent-ask", role: "user", text: "Fix the token refresh race and update its docs.", turn: { runId: "run-agent-parent-1", state: "settled" }, startedAt: T + 1000, durationMs: 9000 },
    { id: "agent-parent-plan", role: "assistant", text: "I started Token fixer for the race and Docs updater for the README." },
    { id: "agent-parent-report", role: "user", text: envelope([outcome]), agentMessages: [outcome], turn: { runId: "run-agent-parent-2", state: "settled" }, startedAt: T + 20000, durationMs: 4000 },
    { id: "agent-parent-report-reply", role: "assistant", text: "Token fixer is done: the refresh retries once on a 401. Docs updater waits for your approval." },
    { id: "agent-parent-test", role: "user", text: "Add a regression test for the expired-token path.", turn: { runId: "run-agent-parent-3", state: "settled" }, startedAt: T + 30000, durationMs: 5000 },
    { id: "agent-parent-test-reply", role: "assistant", text: "Test writer is adding the regression test." },
  ] }),
  session("agent-token-fixer", atlas, T + 2000, T + 19000, { agentMode: "orchestrate" }, { title: "Token fixer", mascot: "frog", parentSessionId: "agent-parent", modelSettings: { effort: "high" }, blocks: [
    { id: "agent-token-fixer-task", role: "user", text: envelope([task]), agentMessages: [task], turn: { runId: "run-agent-token-fixer", state: "settled" }, startedAt: T + 2000, durationMs: 16000 },
    { id: "agent-token-fixer-read", role: "tool", title: "Read src/auth/refresh.ts", kind: "read", callId: "call-token-fixer-read", status: "completed" },
    { id: "agent-token-fixer-answer", role: "assistant", text: "Token refresh now retries once on a 401; the race is fixed." },
  ] }),
  session("agent-fixture-builder", atlas, T + 5000, T + 9000, { agentMode: "off", status: "running", runId: "run-agent-fixture-builder" }, { harness: "pi", model: "pi:default", title: "Fixture builder", mascot: "robot", parentSessionId: "agent-token-fixer", busy: true, blocks: [
    { id: "agent-fixture-builder-ask", role: "user", text: "Build expired-token fixtures for the refresh tests.", turn: { runId: "run-agent-fixture-builder", state: "running" }, startedAt: T + 5000 },
  ], pendingQuestion: { requestId: "agent-fixture-builder/question", title: "Fixture format", questions: [{ id: "format", prompt: "Which fixture format?", multiSelect: false, allowCustom: true, options: [{ id: "json", label: "JSON files" }, { id: "inline", label: "Inline objects" }] }] } }),
  session("agent-docs-updater", atlas, T + 3000, T + 12000, { agentMode: "off", status: "running", runId: "run-agent-docs-updater" }, { harness: "pi", model: "pi:default", title: "Docs updater", mascot: "cat", parentSessionId: "agent-parent", busy: true, blocks: [
    { id: "agent-docs-updater-ask", role: "user", text: "Update the README's token refresh section.", turn: { runId: "run-agent-docs-updater", state: "running" }, startedAt: T + 3000 },
    { id: "agent-docs-updater-edit", role: "tool", title: "Update README.md", kind: "edit", callId: "call-docs-updater-edit", status: "running", approval: { requestId: "agent-docs-updater/approval" }, preview: { kind: "write", path: `${atlas.cwd}/README.md`, additions: 2, deletions: 1, lines: [{ kind: "del", text: "Tokens refresh on expiry." }, { kind: "add", text: "Tokens refresh on expiry and retry once on a 401." }] } },
  ] }),
  session("agent-test-writer", atlas, T + 31000, T + 34000, { agentMode: "off", status: "running", runId: "run-agent-test-writer" }, { harness: "pi", model: "pi:default", title: "Test writer", mascot: "rocket", parentSessionId: "agent-parent", busy: true, blocks: [
    { id: "agent-test-writer-ask", role: "user", text: "Add a regression test for the expired-token path.", turn: { runId: "run-agent-test-writer", state: "running" }, startedAt: T + 31000 },
    { id: "agent-test-writer-reason", role: "reasoning", text: "Find the refresh tests first." },
    { id: "agent-test-writer-search", role: "tool", title: "Find refresh tests", kind: "search", callId: "call-test-writer-search", status: "completed", preview: { kind: "search", query: "refreshToken", output: "src/auth/refresh.test.ts:4: refreshToken" } },
  ] }),
  session("agent-wake", atlas, T + 40000, T + 58000, {}, { title: "Run the auth tests", backgroundTasks: ["pnpm dev"], blocks: [
    { id: "agent-wake-ask", role: "user", text: "Run the auth tests in the background and fix what fails.", turn: { runId: "run-agent-wake-1", state: "settled" }, startedAt: T + 40000, durationMs: 3000 },
    { id: "agent-wake-run", role: "tool", title: "pnpm vitest run src/auth", kind: "execute", callId: "call-agent-wake-run", status: "completed", background: true, preview: { kind: "shell" } },
    { id: "agent-wake-wait", role: "assistant", text: "The auth tests run in the background; I'll pick them up when they finish." },
    { id: "agent-wake-woke", role: "user", text: "", wake: { reason: "background", summary: "Background command \"pnpm vitest run src/auth\" failed (exit code 1)\nFAIL src/auth/refresh.test.ts" }, turn: { runId: "run-agent-wake-2", state: "settled" }, startedAt: T + 50000, durationMs: 8000 },
    { id: "agent-wake-read", role: "tool", title: "Read src/auth/refresh.test.ts", kind: "read", callId: "call-agent-wake-read", status: "completed" },
    { id: "agent-wake-fix", role: "tool", title: "Update src/auth/refresh.ts", kind: "edit", callId: "call-agent-wake-fix", status: "completed" },
    { id: "agent-wake-dev", role: "tool", title: "pnpm dev", kind: "execute", callId: "call-agent-wake-dev", status: "in_progress", background: true, preview: { kind: "shell" } },
    { id: "agent-wake-answer", role: "assistant", text: "One test failed on an expired token; refresh now retries once. The dev server runs in the background so you can try the login page." },
  ] }),
  session("agent-operator", notes, T + 100, T + 600, { agentMode: "operator" }, { title: "Watch the sidebar work", blocks: [
    { id: "agent-operator-ask", role: "user", text: "Watch the sidebar session and tell me when it needs me.", turn: { runId: "run-agent-operator", state: "settled" }, startedAt: T + 100, durationMs: 400 },
    { id: "agent-operator-answer", role: "assistant", text: "I'm watching Polish the session sidebar." },
  ] }),
].map((value) => wire("HostSession", value));

/** What each session watches beyond its children, by the watching session's id. */
export const watched = new Map([
  ["agent-operator", wire("WatchedSessions", { sessions: [{ sessionId: "session-rich", relation: "watched", reports: true }] }).sessions],
  ["agent-intervention-parent", wire("WatchedSessions", { sessions: [{ sessionId: "agent-intervention-deleted", relation: "child", reports: true, tombstone: { title: "Deleted check", createdAt: T + 60014, mascot: "cat", harness: "pi", deletedAt: T + 63000, deletedBy: { kind: "user" }, affected: 0 } }] }).sessions],
]);

export const changes = new Map<string, LastUserChange>([["agent-intervention-settings", { at: T + 62500, changes: [{ kind: "modelSetting", key: "effort", from: "low", to: "high" }] }]]);
