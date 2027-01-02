import { describe, expect, it } from "vitest";
import type { AgentMessage, EndReason, HostSessionSummary, WatchedSessions } from "@minicode/protocol";
import type { HostDataSource, SubscriptionHandlers } from "@minicode/host";
import { createMockHost, createManualScheduler } from "@minicode/host/mock";
import { createWireValidator } from "@minicode/host/testing";
import { agentCountsByParent, agentEnvelope, agentSender, agentTree, aggregateRowStatus, canUseOperator, chainLabel, childrenOf, descendantsOf, firstWaiting, isAgentSteer, reportStatus, setAgentMode, stopAllMessage, stopAllWork, subAgentStatus, turnForChild, watchActiveAgents, watchAgents, type ActiveAgent } from "./agents";

function row(id: string, patch: Partial<HostSessionSummary> = {}): HostSessionSummary {
  return { id, projectId: "p1", cwd: "/tmp/p1", harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised", title: id, status: "idle", revision: 1,
    createdAt: 1, updatedAt: 100, seenAt: 100, latestTurn: { runId: `run-${id}`, state: "settled" }, ...patch };
}

// root › {docs (10), fixer (20), tests (30)}; fixer › builder › helper › deepest (one level past the limit).
const tree = [
  row("root", { title: "Harden token refresh" }),
  row("fixer", { title: "Token fixer", parentSessionId: "root", createdAt: 20 }),
  row("docs", { title: "Docs updater", parentSessionId: "root", createdAt: 10 }),
  row("tests", { title: "Test writer", parentSessionId: "root", createdAt: 30, status: "running" }),
  row("builder", { title: "Fixture builder", parentSessionId: "fixer", createdAt: 40, needsInput: true, attention: { kind: "question", title: "Fixture format" } }),
  row("helper", { title: "Helper", parentSessionId: "builder", createdAt: 50 }),
  row("deepest", { title: "Deepest", parentSessionId: "helper", createdAt: 60, needsInput: true }),
  row("elsewhere", { title: "Release build", projectId: "p2", needsInput: true, attention: { kind: "approval", title: "Run deploy" } }),
];
const ids = (rows: { id: string }[]) => rows.map((item) => item.id);

describe("the tree", () => {
  it("lists children by creation, or in the watch order with the rest after", () => {
    expect(ids(childrenOf(tree, "root"))).toEqual(["docs", "fixer", "tests"]);
    expect(ids(childrenOf(tree, "root", ["tests", "fixer"]))).toEqual(["tests", "fixer", "docs"]);
  });

  it("walks descendants level by level, three levels deep", () => {
    expect(ids(descendantsOf(tree, "root"))).toEqual(["docs", "fixer", "tests", "builder", "helper"]);
    expect(ids(descendantsOf(tree, "fixer"))).toEqual(["builder", "helper", "deepest"]);
  });

  it("ends a cycle instead of looping", () => {
    const loop = [row("a", { parentSessionId: "b" }), row("b", { parentSessionId: "a" })];
    expect(ids(descendantsOf(loop, "a"))).toEqual(["b"]);
    expect(chainLabel(loop, "root", "a")).toBe("a");
  });

  it("answers the same from an indexed tree as from the rows, in any row order", () => {
    const shuffled = [tree[5], tree[3], tree[7], tree[1], tree[0], tree[6], tree[2], tree[4]], indexed = agentTree(shuffled);
    for (const { id } of tree) for (const extra of [[], ["elsewhere", "docs", "gone"]]) {
      expect(childrenOf(indexed, id, ["tests"])).toEqual(childrenOf(shuffled, id, ["tests"]));
      expect(descendantsOf(indexed, id)).toEqual(descendantsOf(shuffled, id));
      expect(aggregateRowStatus(indexed, id, extra)).toBe(aggregateRowStatus(shuffled, id, extra));
      expect(firstWaiting(indexed, id, extra)).toEqual(firstWaiting(shuffled, id, extra));
      expect(chainLabel(indexed, "root", id)).toBe(chainLabel(shuffled, "root", id));
    }
    childrenOf(indexed, "root").reverse();
    expect(ids(childrenOf(indexed, "root"))).toEqual(["docs", "fixer", "tests"]);
  });

  it("labels a chain from the root's child down", () => {
    expect(chainLabel(tree, "root", "builder")).toBe("Token fixer › Fixture builder");
    expect(chainLabel(tree, "root", "helper")).toBe("Token fixer › Fixture builder › Helper");
    expect(chainLabel(tree, "root", "docs")).toBe("Docs updater");
    expect(chainLabel(tree, "root", "deepest")).toBe("Deepest");
    expect(chainLabel(tree, "root", "elsewhere")).toBe("Release build");
    expect(chainLabel(tree, "root", "missing")).toBe("");
  });
});

// Plan 2026-10-30-auto-archive, iPhone parity, and backend `agents.active`. Defects: a settled archived
// agent stays listed, or live work under an archive disappears from the chat that started it.
describe("aggregateRowStatus", () => {
  it("is needs when a grandchild waits, though the root is idle", () => {
    expect(aggregateRowStatus(tree, "root")).toBe("needs");
  });

  it("is working when an agent runs and none waits", () => {
    const calm = tree.map((item) => item.id === "builder" ? { ...item, needsInput: false, attention: undefined } : item);
    expect(aggregateRowStatus(calm, "root")).toBe("working");
  });

  it("falls back to the root's own status when its agents are settled", () => {
    const settled = tree.filter((item) => ["root", "docs"].includes(item.id)).map((item) => item.id === "root" ? { ...item, updatedAt: 200, seenAt: 100 } : item);
    expect(aggregateRowStatus(settled, "root")).toBe("unseen");
  });

  // Owner ruling 2026-10-23. Defects: a parent reads Finished while an agent's background commands
  // still run, or that background hides an agent at work or its own turn.
  it("is background when an idle agent's background commands are all that runs", () => {
    const settled = tree.filter((item) => ["root", "docs"].includes(item.id)).map((item) => item.id === "root" ? { ...item, updatedAt: 200, seenAt: 100 } : { ...item, backgroundTasks: 1 });
    expect(aggregateRowStatus(settled, "root")).toBe("background");
    expect(aggregateRowStatus(settled.map((item) => item.id === "docs" ? { ...item, backgroundAgents: 1 } : item), "root")).toBe("working");
    expect(aggregateRowStatus(settled.map((item) => item.id === "root" ? { ...item, status: "running" as const } : item), "root")).toBe("working");
    const own = tree.filter((item) => ["root", "docs"].includes(item.id)).map((item) => item.id === "root" ? { ...item, backgroundTasks: 1 } : item);
    expect(aggregateRowStatus(own, "root")).toBe("background");
  });

  it("keeps failed and sending on a parent whose only active child has background commands", () => {
    const failedParent = [
      row("root", { latestTurn: { runId: "r-fail", state: "failed", error: "Boom" } }),
      row("bg", { parentSessionId: "root", backgroundTasks: 1 }),
    ];
    expect(aggregateRowStatus(failedParent, "root")).toBe("failed");

    const sendingParent = [
      row("root", { sending: true }),
      row("bg", { parentSessionId: "root", backgroundTasks: 1 }),
    ];
    expect(aggregateRowStatus(sendingParent, "root")).toBe("sending");
  });

  // Backend D276. Defect: a parent reads Finished while the user's message to its idle agent waits out its Undo window.
  it("is working when an idle agent holds a message about to start its turn", () => {
    const settled = tree.filter((item) => ["root", "docs"].includes(item.id)).map((item) => item.id === "root" ? { ...item, updatedAt: 200, seenAt: 100 } : { ...item, sending: true });
    expect(aggregateRowStatus(settled, "root")).toBe("working");
    expect(subAgentStatus(settled.filter((item) => item.id === "docs"))).toMatchObject({ kind: "working" });
  });

  it("counts an Operator's extra sessions", () => {
    const operator = [row("op", { agentMode: "operator" }), tree[7]];
    expect(aggregateRowStatus(operator, "op")).toBe("idle");
    expect(aggregateRowStatus(operator, "op", ["elsewhere"])).toBe("needs");
  });
});

// Fails if a grandchild counts for the root, a waiting agent also counts as running, or a parent
// whose agents all finished keeps an entry.
describe("agentCountsByParent", () => {
  it("counts each parent's direct agents that run and that wait", () => {
    const rows = [
      { parentSessionId: undefined, status: "running" as const },
      { parentSessionId: "root", status: "running" as const },
      { parentSessionId: "root", status: "running" as const, needsInput: true },
      { parentSessionId: "root", status: "idle" as const },
      { parentSessionId: "child", status: "running" as const },
      { parentSessionId: "done", status: "idle" as const },
    ];
    const counts = agentCountsByParent(rows);
    expect(counts.get("root")).toEqual({ running: 1, waiting: 1 });
    expect(counts.get("child")).toEqual({ running: 1, waiting: 0 });
    expect(counts.has("done")).toBe(false);
  });

  // Review L1 (2026-10-23). Defects: an agent kept working by its own background subagents
  // leaves its parent's running count (the parent reads "Working..." instead of "1 working..."),
  // or one left with only background commands joins it.
  it("counts running, sending and background direct children once while excluding waiting agents", () => {
    const counts = agentCountsByParent([
      { id: "sub", parentSessionId: "root", status: "idle" as const, backgroundTasks: 2, backgroundAgents: 1 },
      { id: "sub", parentSessionId: "root", status: "idle" as const, backgroundTasks: 2, backgroundAgents: 1 },
      { id: "send", parentSessionId: "root", status: "idle" as const, sending: true, backgroundTasks: 1 },
      { id: "bg", parentSessionId: "root", status: "idle" as const, backgroundTasks: 1 },
      { id: "wait", parentSessionId: "root", status: "idle" as const, backgroundTasks: 1, needsInput: true },
    ]);
    expect(counts.get("root")).toEqual({ running: 3, waiting: 1 });
  });

  it("handles 1000 accumulated children with mixed activity and transitions without truncation or quadratic blowup", () => {
    const children: HostSessionSummary[] = Array.from({ length: 1000 }, (_, i) =>
      row(`c-${i}`, {
        parentSessionId: "root",
        createdAt: i + 2,
        ...(i === 0
          ? { status: "running" as const, latestTurn: { runId: "r0", state: "running" as const } }
          : i < 8
            ? { backgroundTasks: 1 }
            : i === 8
              ? { sending: true }
              : i === 9
                ? { status: "running" as const, needsInput: true, attention: { kind: "question" as const, title: "Pick?" } }
                : {}),
      }),
    );
    const all = [row("root"), ...children];
    expect(descendantsOf(all, "root")).toHaveLength(1000);
    expect(aggregateRowStatus(all, "root")).toBe("needs");
    expect(firstWaiting(all, "root")).toEqual({ sessionId: "c-9", label: "c-9", title: "Pick?" });
    expect(agentCountsByParent(all).get("root")).toEqual({ running: 9, waiting: 1 });

    const settled = all.map((item) => (item.id === "root" ? item : { ...item, status: "idle" as const, needsInput: false, sending: false, backgroundTasks: 0, attention: undefined }));
    expect(descendantsOf(settled, "root")).toHaveLength(1000);
    expect(aggregateRowStatus(settled, "root")).toBe("idle");
    expect(agentCountsByParent(settled).has("root")).toBe(false);
  });
});

describe("firstWaiting", () => {
  it("names the first waiting agent with its chain and what it waits on, then extra sessions", () => {
    expect(firstWaiting(tree, "root")).toEqual({ sessionId: "builder", label: "Token fixer › Fixture builder", title: "Fixture format" });
    expect(firstWaiting(tree, "docs", ["elsewhere"])).toEqual({ sessionId: "elsewhere", label: "Release build", title: "Run deploy" });
    expect(firstWaiting(tree, "docs")).toBeUndefined();
  });
});

describe("turnForChild", () => {
  it("puts a child in the turn whose window holds its creation", () => {
    const starts = [100, 200, 300];
    expect(turnForChild(starts, 150)).toBe(0);
    expect(turnForChild(starts, 200)).toBe(1);
    expect(turnForChild(starts, 299)).toBe(1);
    expect(turnForChild(starts, 5000)).toBe(2);
    expect(turnForChild(starts, 50)).toBe(0);
    expect(turnForChild([], 50)).toBe(-1);
  });
});

describe("agentEnvelope", () => {
  const message = (kind: AgentMessage["kind"], from: string, body: string): AgentMessage => ({ version: 1, kind, from, to: "root", body });
  it("reads reports, tasks and the user's own blocks", () => {
    expect(agentEnvelope({ agentMessages: [message("outcome", "fixer", "Done."), message("attention", "docs", "Waiting.")] })).toEqual({ kind: "report", from: "fixer", body: "Done.\n\nWaiting." });
    expect(agentEnvelope({ agentMessages: [message("task", "root", "Fix it.")] })).toEqual({ kind: "message", from: "root", body: "Fix it." });
    expect(agentEnvelope({ agentMessages: [message("outcome", "fixer", "Done."), message("message", "root", "Also this.")] })).toEqual({ kind: "message", from: "root", body: "Also this." });
    expect(agentEnvelope({ agentMessages: [] })).toBeUndefined();
    expect(agentEnvelope({})).toBeUndefined();
  });
});

describe("reportStatus", () => {
  const message = (kind: AgentMessage["kind"], status?: AgentMessage["status"]): AgentMessage => ({ version: 1, kind, from: "fixer", to: "root", body: "", status });
  it("names how an outcome ended and what an attention waits on, and nothing for a task or message", () => {
    expect(reportStatus(message("outcome", "settled"))).toEqual({ label: "Done", failed: false });
    expect(reportStatus(message("outcome", "failed"))).toEqual({ label: "Failed", failed: true });
    expect(reportStatus(message("outcome", "stopped"))).toEqual({ label: "Stopped", failed: false });
    expect(reportStatus(message("outcome", "interrupted"))).toEqual({ label: "Stopped", failed: false });
    expect(reportStatus(message("attention", "approval"))).toEqual({ label: "Needs approval", failed: false });
    expect(reportStatus(message("attention", "question"))).toEqual({ label: "Has a question", failed: false });
    expect(reportStatus(message("outcome", "unknown"))).toBeUndefined();
    expect(reportStatus(message("outcome"))).toBeUndefined();
    expect(reportStatus(message("task", "settled"))).toBeUndefined();
    expect(reportStatus(message("message"))).toBeUndefined();
  });
});


// Owner ruling 2026-10-23: agent messages always steer. Defects: an agent's steer on its way into
// the running turn reads as waiting in the queue; the user's own message or a report waiting for
// an idle session reads as steered.
describe("isAgentSteer", () => {
  const envelope: AgentMessage = { version: 1, kind: "message", from: "parent", to: "child", body: "Also check the docs." };
  it("is another session's steer while the session runs", () => {
    expect(isAgentSteer({ followUp: "steer", agentMessages: [envelope] }, true)).toBe(true);
    expect(isAgentSteer({ followUp: "steer", agentMessages: [envelope] }, false)).toBe(false);
    expect(isAgentSteer({ followUp: "queue", agentMessages: [envelope] }, true)).toBe(false);
    expect(isAgentSteer({ agentMessages: [envelope] }, true)).toBe(false);
    expect(isAgentSteer({ followUp: "steer" }, true)).toBe(false);
  });
});

// Defects: an automation's run reads as the session it fired into, or its name follows a later rename.
describe("an automation's message", () => {
  const automation = { id: "daily", name: "Morning brief" };
  const message: AgentMessage = { version: 1, kind: "message", from: "home", to: "home", origin: { kind: "automation", automationId: "daily" }, automation, body: "Summarize my day" };
  it("carries the stamped automation and its prompt as the body", () => {
    expect(agentEnvelope({ agentMessages: [message] })).toEqual({ kind: "message", from: "home", automation, body: "Summarize my day" });
  });
  it("reads under the automation's name, whatever the session is called", () => {
    expect(agentSender(message, { title: "Mini" }, "another session")).toEqual({ name: "Morning brief", automation: true });
    expect(agentSender({}, { title: "Token fixer" }, "another session")).toEqual({ name: "Token fixer", automation: false });
    expect(agentSender({}, undefined, "another session")).toEqual({ name: "another session", automation: false });
  });
  it("names a sending session by its shown title, without the harness the daemon stores before it", () => {
    expect(agentSender({}, { title: "claude · Mobile parity fixes", harness: "claude" }, "another session")).toEqual({ name: "Mobile parity fixes", automation: false });
    expect(agentSender({}, { title: "codex · Review", harness: "codex" }, "another session").name).toBe("Review");
  });
});

describe("canUseOperator", () => {
  it("is offered only to a session without a parent", () => {
    expect(canUseOperator({})).toBe(true);
    expect(canUseOperator({ parentSessionId: null })).toBe(true);
    expect(canUseOperator({ parentSessionId: "root" })).toBe(false);
  });
});

describe("calls", () => {
  it("sets the mode and follows the watched sessions until closed", async () => {
    const scheduler = createManualScheduler();
    const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
    await expect(setAgentMode(host, "agent-parent", "operator")).resolves.toMatchObject({ sessionId: "agent-parent", agentMode: "operator" });
    await expect(setAgentMode(host, "agent-token-fixer", "operator")).rejects.toMatchObject({ wire: { reason: "attached_session" } });
    const lists: WatchedSessions[] = [];
    const close = watchAgents(host, "agent-parent", (list) => lists.push(list));
    scheduler.advance(0);
    expect(lists.map((list) => list.sessions.map((entry) => entry.sessionId))).toEqual([["agent-token-fixer", "agent-docs-updater", "agent-test-writer"]]);
    close();
    await host.call("sessions.delete", { sessionId: "agent-test-writer", projectId: "project-atlas" });
    scheduler.advance(0);
    expect(lists).toHaveLength(1);
  });

  it("follows the machine's active agents and their ancestors, and hears its end but not its own close", async () => {
    const scheduler = createManualScheduler();
    const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
    const lists: string[][] = [], ends: EndReason[] = [];
    const close = watchActiveAgents(host, { change: (agents) => lists.push(agents.map((agent) => agent.id).sort()), end: (reason) => ends.push(reason) });
    scheduler.advance(0);
    // The fixture builder waits under the settled token fixer, which comes along as its ancestor.
    expect(lists).toEqual([["agent-docs-updater", "agent-fixture-builder", "agent-test-writer", "agent-token-fixer", "auto-run-deploy"]]);
    await host.call("sessions.delete", { sessionId: "agent-test-writer", projectId: "project-atlas" });
    scheduler.advance(0);
    expect(lists.at(-1)).toEqual(["agent-docs-updater", "agent-fixture-builder", "agent-token-fixer", "auto-run-deploy"]);
    close();
    scheduler.advance(0);
    expect(ends).toEqual([]);

    let handlers: SubscriptionHandlers<"agents.active"> | undefined;
    const ended: Pick<HostDataSource, "subscribe"> = { subscribe: ((_topic: string, _params: unknown, next: SubscriptionHandlers<"agents.active">) => {
      handlers = next;
      return { close: () => next.end?.("unsubscribed"), restart: () => undefined, input: () => undefined };
    }) as HostDataSource["subscribe"] };
    const seen: (readonly ActiveAgent[])[] = [];
    watchActiveAgents(ended, { change: (agents) => seen.push(agents), end: (reason) => ends.push(reason) }, "peer");
    handlers!.end?.("not_found");
    expect(ends).toEqual(["not_found"]);
    expect(seen).toEqual([]);
  });
});

// Owner 2026-10-22: a row whose sub-agent waits on the user goes to the top and one whose sub-agent
// runs stays working, and the row says why; a failure below lifts nothing. Defects: a failure
// below placing the row, a waiting sub-agent losing to a working one, or the words differing
// between a question and an approval.
describe("subAgentStatus", () => {
  it("names a sub-agent that waits on the user first, then one that works, and nothing for a failure", () => {
    const approval = row("approval", { status: "running", needsInput: true, attention: { kind: "approval", title: "Allow" } });
    const question = row("question", { needsInput: true, attention: { kind: "question", title: "Choose" } });
    const running = row("running", { status: "running" });
    const background = row("background", { backgroundTasks: 2 });
    const failed = row("failed", { latestTurn: { runId: "f", state: "failed" } });
    expect(subAgentStatus([running, approval])).toEqual({ kind: "needs", label: "Sub-agent waiting for approval…", question: false });
    expect(subAgentStatus([failed, question])).toEqual({ kind: "needs", label: "Sub-agent asking…", question: true });
    expect(subAgentStatus([failed, running])).toEqual({ kind: "working", label: "Sub-agent working…", question: false });
    expect(subAgentStatus([background])).toEqual({ kind: "background", label: "Sub-agent in background…", question: false });
    expect(subAgentStatus([background, running])).toEqual({ kind: "working", label: "Sub-agent working…", question: false });
    expect(subAgentStatus([{ ...background, backgroundAgents: 1 }])).toEqual({ kind: "working", label: "Sub-agent working…", question: false });
    expect(subAgentStatus([failed, row("done")])).toBeUndefined();
    expect(subAgentStatus([])).toBeUndefined();
  });
});

describe("stop all", () => {
  // Backend D283. Defects: an idle agent, or one only holding a message in its Undo window, counted
  // as work Stop ends; the agents below the tree's first level left out; the harness's own
  // background agents read as commands; OpenCode's background work promised a stop it never gets.
  it("lists the agents below that run, then the session's own background agents and commands", () => {
    const rows = [...tree, row("watcher", { title: "Watcher", parentSessionId: "builder", createdAt: 70, backgroundTasks: 1 }),
      row("sender", { title: "Sender", parentSessionId: "root", createdAt: 80, sending: true })];
    const below = descendantsOf(rows, "root");
    expect(stopAllWork({ harness: "claude", backgroundTasks: ["Reviewer", "pnpm dev"], backgroundAgents: 1 }, below))
      .toEqual({ agents: ["Test writer", "Watcher", "Reviewer"], commands: ["pnpm dev"], kept: [] });
    expect(stopAllWork({ harness: "opencode", backgroundTasks: ["Reviewer"], backgroundAgents: 1 }, below))
      .toEqual({ agents: ["Test writer", "Watcher"], commands: [], kept: ["Reviewer"] });
    expect(stopAllWork({ harness: "claude" }, descendantsOf(tree, "fixer"))).toEqual({ agents: [], commands: [], kept: [] });
  });

  // Review M1. Defect: an idle OpenCode agent's background work is promised a stop that its
  // harness never carries out, where the session's own is named as continuing.
  it("names an idle OpenCode agent's background work as continuing", () => {
    const rows = [...tree, row("watcher", { title: "Watcher", parentSessionId: "builder", createdAt: 70, backgroundTasks: 1, harness: "opencode" }),
      row("runner", { title: "Runner", parentSessionId: "root", createdAt: 80, status: "running", harness: "opencode" })];
    expect(stopAllWork({ harness: "claude" }, descendantsOf(rows, "root")))
      .toEqual({ agents: ["Test writer", "Runner"], commands: [], kept: ["Watcher's background work"] });
  });

  // Debug K3. Defects: a running OpenCode agent's background work is promised a stop with its
  // turn, which OpenCode's stop leaves running; or the note reads as if its turn runs on.
  it("names a running OpenCode agent's background work as continuing while its turn stops", () => {
    const work = stopAllWork({ harness: "claude" }, [
      row("runner", { title: "Runner", parentSessionId: "root", status: "running", harness: "opencode", backgroundTasks: 1 }),
    ]);
    expect(work).toEqual({ agents: ["Runner"], commands: [], kept: ["Runner's background work"] });
    expect(stopAllMessage(work)).toBe("This stops 1 agent (Runner). OpenCode can't stop its background work, so Runner's background work keeps running.");
  });

  it("says what stops and what keeps running", () => {
    expect(stopAllMessage({ agents: ["Test writer", "Reviewer"], commands: ["pnpm dev"], kept: [] }))
      .toBe("This stops 2 agents (Test writer and Reviewer) and 1 background command (pnpm dev).");
    expect(stopAllMessage({ agents: ["A", "B", "C", "D", "E"], commands: [], kept: [] }))
      .toBe("This stops 5 agents (A, B, C and 2 more).");
    expect(stopAllMessage({ agents: ["Docs updater"], commands: [], kept: ["Reviewer", "pnpm dev"] }))
      .toBe("This stops 1 agent (Docs updater). OpenCode can't stop its background work, so Reviewer and pnpm dev keep running.");
    expect(stopAllMessage({ agents: [], commands: [], kept: ["Reviewer"] }))
      .toBe("OpenCode can't stop its background work, so Reviewer keeps running.");
  });
});
