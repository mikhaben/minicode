import type { Block, HostSession } from "@minicode/protocol";

const user: Block = { id: "background-user", role: "user", text: "Build and check", turn: { runId: "background-run", state: "settled" } };
const reply: Block = { id: "background-reply", role: "assistant", text: "The build is running." };
const command = (id: string, title = "pnpm build"): Block => ({ id, role: "tool", kind: "execute", title, background: true, status: "in_progress", preview: { kind: "shell", output: '  {"phase":"build"}\n' } });
const base: HostSession = { app: "minibot", projectId: "synthetic-project", revision: 1, status: "idle", createdAt: 0, updatedAt: 0,
  session: { id: "synthetic-home", title: "Mini", cwd: "/synthetic/minibot", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", blocks: [user, reply, command("build")], backgroundTasks: ["pnpm build"] } };
const withSession = (session: Partial<HostSession["session"]>): HostSession => ({ ...base, session: { ...base.session, ...session } });

/** Synthetic live-reader/Stop inputs only; no process, command or daemon is started. */
export const BACKGROUND_TASK_SAMPLES: readonly { id: string; value: HostSession; delivery?: "refused" | "pending" | "accepted" }[] = [
  { id: "command-only", value: base },
  { id: "mixed", value: withSession({ backgroundTasks: ["Review", "pnpm build"], backgroundAgents: 1, blocks: [user, reply, { id: "review", role: "tool", kind: "agent", title: "Agent Review", background: true, status: "in_progress", agentRun: { name: "Review", steps: [] } }, command("build")] }) },
  { id: "equal-titles", value: withSession({ backgroundTasks: ["pnpm build", "pnpm build"], blocks: [user, reply, command("first"), command("second")] }) },
  { id: "long-title", value: withSession({ backgroundTasks: ["pnpm --filter @synthetic/long-project-name build -- --diagnostic-output=/synthetic/output/build.json"], blocks: [user, reply, command("long", "pnpm --filter @synthetic/long-project-name build -- --diagnostic-output=/synthetic/output/build.json")] }) },
  { id: "empty", value: withSession({ blocks: [user, reply], backgroundTasks: [] }) },
  { id: "completed", value: withSession({ backgroundTasks: [], blocks: [user, reply, { ...command("build"), status: "completed" }] }) },
  { id: "wake", value: withSession({ backgroundTasks: [], blocks: [user, reply, { ...command("build"), status: "completed" }, { id: "wake", role: "user", text: "Build finished", wake: { reason: "background", summary: "Build finished" }, turn: { runId: "wake-run", state: "settled" } }, { id: "wake-reply", role: "assistant", text: "The build passed." }] }) },
  { id: "foreground", value: { ...base, status: "running", runId: "next", session: { ...base.session, busy: true, blocks: [...base.session.blocks!, { id: "next", role: "user", text: "Check it", turn: { runId: "next", state: "running" } }] } } },
  { id: "kept-opencode", value: withSession({ harness: "opencode" }) },
  { id: "pi-agents", value: withSession({ harness: "pi", backgroundTasks: ["Review", "pnpm build"], backgroundAgents: 1 }) },
  { id: "refusal", value: base, delivery: "refused" },
  { id: "pending", value: base, delivery: "pending" },
  { id: "accepted-unchanged", value: base, delivery: "accepted" },
];
