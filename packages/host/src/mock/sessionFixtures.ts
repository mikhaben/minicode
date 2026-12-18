import type { HostSession, KnownBlock } from "@minicode/protocol";
import { localWorld, type FixtureWorld } from "./worldDescriptor";
import type { ScenarioName } from "./scenario";
import { mediaBytes } from "./inboxFixtures";
import { review } from "./fixtures/demo/checkpoints";
import { sessions as agentSessions } from "./fixtures/agents/sessions";
import { sessions as automationSessions } from "./fixtures/agents/automations";
import { visualSessions } from "./visualFixtures";

export const imageBytes = mediaBytes;
export const storedGitlabUrl = "https://gitlab.example.invalid/minicode/design/-/issues/7";
export function richBlocks(cwd = localWorld("demo").projects[0].cwd): KnownBlock[] {
  return [
    { id: "prompt", role: "user", text: "Polish the session sidebar and explain the changes.", attachments: [{ blobId: "00000000-0000-4000-8000-000000000001", kind: "image", mimeType: "image/png", name: "sidebar.png", size: imageBytes.length }], noteCard: { id: "note-sidebar", slug: "sidebar", title: "Sidebar polish", sourceCwd: cwd }, turn: { runId: "run-settled", state: "settled" }, durationMs: 8400 },
    { id: "reasoning", role: "reasoning", text: "First inspect the sidebar, then make a small, focused change." },
    { id: "read", role: "tool", title: "Read src/main.ts", kind: "read", callId: "call-read", status: "completed", preview: { kind: "read", path: `${cwd}/src/main.ts`, lines: [{ kind: "context", number: 1, text: "export const app = createApp();" }] } },
    { id: "search", role: "tool", title: "Find session rows", kind: "search", callId: "call-search", status: "completed", preview: { kind: "search", query: "SessionRow", output: "src/main.ts:12: SessionRow" } },
    { id: "execute", role: "tool", title: "Shell", kind: "execute", callId: "call-shell", status: "completed", preview: { kind: "shell", output: "All checks passed." } },
    { id: "edit", role: "tool", title: "Update src/main.ts", kind: "edit", callId: "call-edit", status: "completed", approval: { requestId: "approval-edit", decided: "allow" }, preview: { kind: "write", path: `${cwd}/src/main.ts`, additions: 1, deletions: 1, lines: [{ kind: "del", text: "const compact = false;" }, { kind: "add", text: "const compact = true;" }] } },
    { id: "agent", role: "tool", title: "Review sidebar", kind: "agent", status: "completed", agentRun: { name: "Correctness review", agentType: "reviewer", model: "claude-haiku-4-5", steps: [{ id: "step-read", kind: "tool", text: "Read sidebar", toolKind: "read", status: "completed" }, { id: "step-result", kind: "message", text: "The project and worktree rows remain distinct." }] } },
    { id: "approval-decided", role: "approval", text: "Run the focused checks", requestId: "approval-checks", decided: "allow" },
    { id: "tasks", role: "tasks", text: "Sidebar tasks", items: [{ id: "inspect", text: "Inspect existing rows", status: "completed" }, { id: "polish", text: "Polish session spacing", status: "in_progress" }, { id: "verify", text: "Verify keyboard navigation", status: "pending" }] },
    { id: "answer", role: "assistant", text: "The sidebar keeps every worktree’s sessions together. Pinned work stays at the top, and folders preserve your organization." },
    { id: "image", role: "image", image: { blobId: "00000000-0000-4000-8000-000000000001", mimeType: "image/png", name: "sidebar.png", size: imageBytes.length, alt: "Sidebar layout" } },
    { id: "failed", role: "user", text: "Check the failing build", turn: { runId: "run-failed", state: "failed", error: "Build failed" } },
    { id: "error", role: "system", text: "The build failed: a required export is missing.", notice: "error" },
    { id: "stopped", role: "user", text: "Try another approach", turn: { runId: "run-stopped", state: "stopped" } },
    { id: "interrupt", role: "system", text: "Stopped by you.", notice: "interrupt" },
    { id: "interrupted", role: "user", text: "Resume the review", turn: { runId: "run-interrupted", state: "interrupted" } },
    { id: "approval-pending", role: "approval", text: "Run pnpm check", requestId: "approval-pending" },
  ];
}

/** The fixture sessions the app pinned: the first, which every scenario but `empty` has. */
export function pinnedFixtureIds(scenario: ScenarioName): string[] {
  return scenario === "empty" ? [] : ["session-rich"];
}

export function sessionFixtures(scenario: ScenarioName, world: FixtureWorld = localWorld(scenario), workspace?: string): HostSession[] {
  if (scenario === "empty") return [];
  const projects = world.projects;
  const count = scenario === "stress" ? 200 : 12;
  const demo = scenario === "demo" || scenario === "agents";
  const sessions = Array.from({ length: count }, (_, index): HostSession => {
    const project = scenario === "stress" ? projects[0] : projects[index % projects.length];
    const id = index === 0 ? "session-rich" : `session-${index}`;
    // Every sent message carries its turn, as the daemon records it, so summaries have a `latestTurn`.
    const blocks: KnownBlock[] = index === 0 ? (scenario === "stress" ? Array.from({ length: 400 }, (_, n) => ({ id: `long-${n}`, role: n % 2 ? "assistant" : "user", text: `Section ${n + 1}: ${"A detailed transcript line covering project structure, worktree context, and careful verification. ".repeat(8)}`, ...(n % 2 ? {} : { turn: { runId: `run-long-${n}`, state: "settled" } }) })) : richBlocks(project.cwd)) : [{ id: `${id}-prompt`, role: "user", text: `Review ${project.name} change ${index}`, turn: { runId: `run-${id}`, state: "settled" } }, { id: `${id}-answer`, role: "assistant", text: "The focused review is complete." }];
    if (demo && index === 1 && blocks[0].role === "user") blocks[0].text += " " + storedGitlabUrl;
    return {
      app: "minicode", projectId: project.id, revision: 1, status: "idle", createdAt: 1791460800000 - index, updatedAt: 1791460900000 - index,
      // Opened since their last turn, so only new turns mark a fixture session finished and unseen.
      ...(index === 0 ? {} : { seenAt: 1791460900000 - index }),
      archived: index === 9,
      ...(demo && index === 0 ? { objectives: [
        { id: "obj-sidebar", text: "Keep worktree context visible.", createdAt: 1791460800000, updatedAt: 1791460800000 },
        { id: "obj-checks", text: "Verify keyboard navigation before finishing.", createdAt: 1791460800000, updatedAt: 1791460800000 },
      ] } : {}),
      ...(index === 0 ? { checkpoint: { files: review.files.map(file => ({ ...file, path: `${project.cwd}/${file.relative}` })) } } : {}),
      session: { id, cwd: index === 3 ? project.worktrees?.[1]?.path ?? project.cwd : project.cwd, harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: index === 0 ? (scenario === "stress" ? `${(projects[3] ?? project).name}: ${"reviewing a very long session title ".repeat(5)}` : "Polish the session sidebar") : `Review ${project.name} · ${index}`, blocks,
        ...(demo && index === 1 ? { inboxAsk: { key: "gitlab:gitlab.example.invalid:/minicode/design/-/issues/7", title: "Sidebar review", url: storedGitlabUrl, provider: "gitlab" } } : {}),
        ...(index === 0 ? { context: { used: 42000, window: 200000 }, queuedMessages: [{ id: "queued-demo", text: "Then check keyboard navigation.", attachments: [] }], queueStatus: "paused", pendingQuestion: { requestId: "question-demo", title: "Sidebar behavior", questions: [{ id: "spacing", prompt: "Which spacing should we use?", multiSelect: false, allowCustom: true, options: [{ id: "compact", label: "Compact" }, { id: "comfortable", label: "Comfortable" }] }] }, usageLimit: { resetsAt: 1791464400000, resumeAtReset: false }, providerRetry: "Waiting for the provider to recover.", providerSessionId: "provider-demo" } : {}),
      },
    };
  }).concat(stressProjectSessions(scenario, world), scenario === "agents" && !world.remote ? structuredClone([...agentSessions, ...automationSessions]) : [], world.visuals ? visualSessions(world) : []);
  if (workspace !== "sign-in-refusal") return sessions;
  const project = projects[0], at = 1791460900000;
  const refusal = "The provider refused this request.";
  const signedOut: HostSession = {
    app: "minicode", projectId: project.id, revision: 1, status: "idle", createdAt: at, updatedAt: at, seenAt: at,
    session: {
      id: "session-sign-in-refusal", cwd: project.cwd, harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: "Review after signing in",
      blocks: [
        { id: "refused-prompt", role: "user", text: "Review the changes", turn: { runId: "run-refused", state: "failed", error: refusal, endedAt: at } },
        { id: "refusal", role: "system", text: refusal, notice: "error", authRequired: true },
      ],
    },
  };
  return [signedOut, ...sessions];
}

function stressProjectSessions(scenario: ScenarioName, world: FixtureWorld): HostSession[] {
  const project = scenario === "stress" ? world.projects.find(project => project.id === "project-long") : undefined;
  if (!project) return [];
  return [project.cwd, project.worktrees![1].path].map((cwd, index) => ({
    app: "minicode", projectId: project.id, revision: 1, status: "idle", createdAt: 1791460800200 + index, updatedAt: 1791460900200 + index,
    session: { id: index ? "session-long-worktree" : "session-long-project", cwd, harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised",
      title: `Review ${project.name}${index ? ` on ${project.worktrees![1].branch}` : ""}`, blocks: [{ id: `long-project-${index}`, role: "assistant", text: "Review the project and its long-branch worktree without losing their full paths." }] },
  }));
}

export function longProjectWorkspace(world: FixtureWorld = localWorld("stress")): unknown {
  const session = stressProjectSessions("stress", world)[1];
  if (!session) return null;
  const project = world.projects.find(project => project.id === session.projectId)!;
  return { tabs: [{ kind: "session", id: "deck-long-project", layout: { type: "leaf", id: session.session.id }, focusedId: session.session.id, editorPanes: [] }], activeTabId: "deck-long-project", projectCwd: project.cwd, projectTerminals: [],
    sessions: [{ ...session.session, backend: { sessionId: session.session.id, projectId: project.id } }] };
}

export function workspaceFixture(scenario: ScenarioName, name = "default", world: FixtureWorld = localWorld(scenario)): unknown {
  const sessions = sessionFixtures(scenario, world, name);
  const project = world.projects[0];
  if (!project) return null;
  const session = sessions[0];
  const tab = { kind: "session", id: "deck-session", layout: { type: "leaf", id: session.session.id }, focusedId: session.session.id, editorPanes: [] };
  const stub = { id: session.session.id, cwd: project.cwd, harness: session.session.harness, model: session.session.model, modelSettings: {}, runtimeMode: "supervised", title: session.session.title, backend: { sessionId: session.session.id, projectId: project.id } };
  if (name === "home-draft") return {
    tabs: [tab, { kind: "session", id: "deck-home-draft", layout: { type: "leaf", id: "home-draft" }, focusedId: "home-draft", editorPanes: [] }],
    activeTabId: "deck-home-draft", projectCwd: "~", projectTerminals: [],
    sessions: [stub, { id: "home-draft", cwd: "~", harness: session.session.harness, model: session.session.model, modelSettings: {}, runtimeMode: "supervised", title: "New session" }],
  };
  const fileTab = { kind: "session", id: "deck-file", layout: { type: "leaf", id: "editor-main" }, focusedId: "editor-main", editorPanes: [{ id: "editor-main", files: [{ id: "file-main", path: `${project.cwd}/src/main.ts`, cwd: project.cwd }], activeFileId: "file-main" }] };
  const documentTab = (id: string, file: Record<string, unknown>) => ({ kind: "session", id: `deck-${id}`, layout: { type: "leaf", id: `editor-${id}` }, focusedId: `editor-${id}`, editorPanes: [{ id: `editor-${id}`, files: [{ id: `file-${id}`, cwd: project.cwd, ...file }], activeFileId: `file-${id}` }] });
  const readmeTab = documentTab("readme", { path: `${project.cwd}/README.md` });
  const diffTab = documentTab("diff", { path: project.cwd, review: true, changes: true });
  const reviewTab = documentTab("review", { path: project.cwd, review: true, sessionChanges: { sessionId: session.session.id } });
  const historyTab = documentTab("history", { path: `commit:${"a".repeat(40)}`, commit: { sha: "a".repeat(40), shortSha: "aaaaaaa", subject: `Merge ${project.name} updates` } });
  const terminalDock = { projectPath: project.cwd, pane: { id: "terminal-pane", files: [{ id: "terminal-file", path: "Terminal", cwd: project.cwd, terminal: true, backendTerminal: { terminalId: "terminal-demo" } }], activeFileId: "terminal-file" }, side: "bottom", size: 220, open: true };
  const tabs = name === "review" ? [tab, reviewTab] : name === "session-with-files" ? [tab, fileTab, readmeTab] : name === "files-editor" ? [tab, fileTab] : name === "git-diff" || name === "diff-tab" ? [tab, diffTab] : name === "git-history" ? [tab, historyTab] : [tab];
  const activeTabId = name === "review" ? reviewTab.id : name === "files-editor" ? fileTab.id : name === "git-diff" || name === "diff-tab" ? diffTab.id : name === "git-history" ? historyTab.id : tab.id;
  return { tabs, activeTabId, projectCwd: project.cwd, projectTerminals: name === "terminal" ? [terminalDock] : [], sessions: [stub] };
}
