import { ACCOUNT_VECTORS } from "./vectors/accounts";
import { AGGREGATE_VECTORS } from "./vectors/agents";
import { LABEL_VECTORS } from "./vectors/labels";
import { MODEL_VECTORS } from "./vectors/models";
import { PREF_VECTORS } from "./vectors/prefs";
import { SESSION_SEARCH_VECTORS } from "./vectors/sessionSearch";
import { SKILL_DOCUMENT_VECTORS } from "./vectors/skillDocument";
import { REMINDER_VECTORS } from "./vectors/reminders";
import { SKILL_VECTORS } from "./vectors/skills";
import { COLLATION_VECTORS } from "./vectors/collation";
import { MCP_VECTORS } from "./vectors/mcp";
import { VISUAL_VECTORS } from "./vectors/visuals";
import { AGENT_ROW_VECTORS } from "./vectors/agentRows";
import { FOLLOW_UP_VECTORS } from "./vectors/followUp";
import { hostSession } from "./vectors/hostSession";
import { NATIVE_AGENT_VECTORS } from "./vectors/nativeAgents";
import { NOTIFICATION_VECTORS } from "./vectors/notifications";
import { SESSION_TURN_VECTORS } from "./vectors/sessionTurns";
import { SHORTCUT_VECTORS } from "./vectors/shortcuts";
import { TOOL_CALL_VECTORS } from "./vectors/toolCalls";
import { TURN_ITEM_VECTORS } from "./vectors/turnItems";
import { WORK_STATUS_VECTORS } from "./vectors/workStatus";
import { type AppSearchHit, flattenGrouped, groupHits, mergeHits, type SearchScope } from "../src/appSearch";
import type { HostStatus } from "@minicode/host";
import type { Block, Command, HostSession, HostSessionSummary, Session, SessionsListEvent, SessionSync, Skill as HostSkill, TurnMetrics, TurnState } from "@minicode/protocol";
import { formatMetricCount, turnMetricsSummary } from "../src/turnMetrics";
import { subagentBrief, subagentName } from "../src/subagents";
import { handoffLabel, type HarnessId, sessionDisplayTitle } from "../src/labels";
import { canEditLastTurn, lastUserTurnBlock } from "../src/editLastTurn";
import { noteTitle } from "../src/notes";
import { sessionBadges, sessionMascot } from "../src/sessionRow";
import { taskListProgressLabel, type TaskListItem } from "../src/taskList";
import { unwrapMarkdown } from "../src/previews";
import { applySessionListEvent, applySessionSync } from "../src/sessionSync";
import type { MachineConnection } from "../src/machineConnection";
import {
  bannerInfo,
  connectionLine,
  connectionShown,
  connectionStatusKind,
  type ConnectionState,
  connectionTone,
  connectionWord,
  daemonState,
  machineBanners,
  machineDuration,
  MACHINE_STATUS_WORD,
  machineStatusKind,
  type MachineStatusKind,
  machineStatusText,
  machineStatusTitle,
} from "../src/machineStatus";
import { STORAGE_VECTORS } from "./vectors/machineStorage";
import { composerPrimaryAction, type ComposerPrimaryInput } from "../src/composerAction";
import { prettyCwd, projectName } from "../src/paths";
import { hslToRgb } from "@minicode/theme";
import { folderAccent, PROJECT_COLORS, type ProjectFields, resolveProjectAppearance } from "../src/projectColors";
import {
  flatListRoots,
  isSessionBusy,
  isUnseen,
  sessionRowIndicator,
  sessionRowStatus,
  type SessionRowStatus,
} from "../src/sessionList";
import {
  type AppCommand,
  commandsAsSkills,
  isMarkdownBlockquotePosition,
  mergeCatalog,
  slashKinds,
  slashTextParts,
  slashTokenAt,
  type SlashKind,
} from "../src/skills";
import { activityGroups } from "../src/activitySummary";
import { readBlob } from "../src/blobs";
import { attachmentCategory, attachmentMeta, attachmentMime } from "../src/attachments";
import {
  attachQuestionFiles,
  chooseQuestionOption,
  continueQuestionPage,
  FIRST_QUESTION_PAGE,
  previousQuestionPage,
  questionPage,
  type QuestionLike,
  type QuestionPages,
  skipQuestionPage,
  writeQuestionAnswer,
} from "../src/questions";
import { qrPath } from "../src/pairingQr";
import { mintedAt } from "../src/pairingCode";
import { type ClockFormat, formatClock, formatClockText, formatDate, formatDayLabel, formatDayTime, formatElapsed, formatRelative } from "../src/time";

function vectorFile(cases: { input: unknown; output: unknown }[]): string {
  return `${JSON.stringify(cases, null, 2)}\n`;
}

const EDIT_TURN: Block = { id: "u", role: "user", text: "Go", providerTurnId: "pt", turn: { runId: "r", state: "settled" }, startedAt: 1000 };
const EDIT_REPLY: Block = { id: "a", role: "assistant", text: "Done." };
const editSession = (blocks: Block[], patch: Partial<Session> = {}): Session => ({ id: "s", cwd: "/w", harness: "pi", model: "pi:m", modelSettings: {}, runtimeMode: "supervised", title: "T", blocks, ...patch });
const EDIT_LAST_TURN_INPUTS: { name: string; session: Session }[] = [
  { name: "a settled pi turn", session: editSession([EDIT_TURN, EDIT_REPLY]) },
  { name: "a settled opencode turn", session: editSession([EDIT_TURN, EDIT_REPLY], { harness: "opencode" }) },
  { name: "claude cannot rewind", session: editSession([EDIT_TURN, EDIT_REPLY], { harness: "claude" }) },
  { name: "a running turn", session: editSession([EDIT_TURN, EDIT_REPLY], { busy: true }) },
  { name: "a question waits", session: editSession([EDIT_TURN, EDIT_REPLY], { pendingQuestion: { requestId: "q", questions: [{ id: "q1", prompt: "Which?", options: [{ id: "o", label: "A" }], allowCustom: false, multiSelect: false }] } }) },
  { name: "a queued message waits", session: editSession([EDIT_TURN, EDIT_REPLY], { queuedMessages: [{ id: "m", text: "Next" }] }) },
  { name: "a queued message is being edited", session: editSession([EDIT_TURN, EDIT_REPLY], { editingQueuedMessageId: "m" }) },
  { name: "an inbox ask", session: editSession([EDIT_TURN, EDIT_REPLY], { inboxAsk: { key: "k", provider: "github", title: "Issue", url: "https://example.test/1" } }) },
  { name: "codex with its provider turn", session: editSession([EDIT_TURN, EDIT_REPLY], { harness: "codex" }) },
  { name: "codex without its provider turn", session: editSession([{ ...EDIT_TURN, providerTurnId: null }, EDIT_REPLY], { harness: "codex" }) },
  { name: "a draft after the last turn is skipped", session: editSession([EDIT_TURN, EDIT_REPLY, { id: "d", role: "user", text: "Later", draft: true }]) },
  { name: "a note card turn", session: editSession([{ ...EDIT_TURN, noteCard: { id: "n", slug: "n", title: "Note" } }, EDIT_REPLY]) },
  { name: "a wake turn", session: editSession([EDIT_TURN, EDIT_REPLY, { id: "w", role: "user", text: "", wake: { reason: "background" }, turn: { runId: "rw", state: "settled" } }]) },
  { name: "a compaction turn", session: editSession([EDIT_TURN, EDIT_REPLY, { id: "c", role: "user", text: "/compact", turn: { runId: "rc", state: "settled" }, compaction: { origin: "user" } }]) },
  { name: "a pending handoff", session: editSession([EDIT_TURN, EDIT_REPLY], { handoff: { from: "pi", model: "pi:sonnet", reason: "fresh" } }) },
  { name: "no user turn", session: editSession([EDIT_REPLY]) },
];

const NOTE_TITLE_INPUTS: string[] = [
  "Fix the theme",
  "# Fix *the* theme\n\nBody",
  "Intro line\n## Later heading",
  "##Not a heading\nSecond line",
  "####### Seven hashes\nNext",
  "   ### Indented three",
  "    #### Indented four\nAfter",
  "```ts\nconst a = 1;\n```\nAfter the fence",
  "---\n\n  Real line  ",
  "[docs](https://example.test) and ![shot](x.png) here",
  "![only](x.png)\n**bold** _it_ `code`",
  "#\nfoo",
  "#   \n\n# Real",
  "# ![gone](x.png)\nProse wins",
  "line one\r\nline two",
  "",
  "   \n\n",
  "x".repeat(250),
  "# " + "y".repeat(230),
  "\u2028# After a line separator",
];
const UNWRAP_INPUTS: string[] = [
  "[a](b)",
  "[](b) stays",
  "[[a](b)",
  "![i](b)![j](c)",
  "![i](b",
  "[a] (b)",
  "**a**__b__``c``",
  "  \u00a0spaced\u00a0  ",
];

const SESSION_MASCOT_INPUTS: NonNullable<Session["attributes"]>[] = [
  {},
  { "app:minicode": { mascot: "frog" } },
  { "module:agents": { mascot: "owl" } },
  { "app:minicode": { mascot: "frog" }, "module:agents": { mascot: "owl" } },
  { "app:minicode": { mascot: 3 }, "module:agents": { mascot: "owl" } },
  { "app:minicode": { mascot: true } },
  { "app:minibot": { mascot: "cat" } },
];

const SESSION_BADGES_INPUTS: Parameters<typeof sessionBadges>[0][] = [
  {},
  { attributes: { "module:agents": { role: "captain" } } },
  { attributes: { "module:plugins": { role: "captain" } } },
  { attributes: { "module:plugins": { "dt-role": "captain", role: "captain" } } },
  { attributes: { "module:plugins": { boolean: true, integer: 7, empty: "" } } },
  { attributes: { "module:plugins": { zeta: "Z", alpha: "A", mid: "M" } } },
  { attributes: { "module:plugins": { zeta: "Z", alpha: "A", mid: "M", beta: "B", delta: "D" } } },
];

const taskItem = (status: TaskListItem["status"] | "unknown", text = status) => ({ text, status });
const TASK_PROGRESS_INPUTS: ReturnType<typeof taskItem>[][] = [
  [taskItem("completed"), taskItem("in_progress"), taskItem("pending")],
  [taskItem("completed"), taskItem("completed")],
  [taskItem("completed"), taskItem("cancelled")],
  [taskItem("cancelled"), taskItem("cancelled")],
  [taskItem("pending"), taskItem("unknown"), taskItem("completed")],
  [taskItem("completed"), taskItem("unknown")],
  [taskItem("unknown")],
];

const SLASH_TOKEN_INPUTS: { text: string; cursor: number; native: boolean }[] = [
  { text: "/cre", cursor: 4, native: false },
  { text: "please /rev", cursor: 11, native: false },
  { text: "/skill:arch", cursor: 11, native: false },
  { text: "/skill:", cursor: 7, native: false },
  { text: "/", cursor: 1, native: false },
  { text: "/review-pr now", cursor: 14, native: false },
  { text: "/review-pr now", cursor: 5, native: false },
  { text: "https://example.com", cursor: 12, native: false },
  { text: "/Users/me", cursor: 4, native: false },
  { text: "foo/bar", cursor: 4, native: false },
  { text: "/Review_Code", cursor: 12, native: false },
  { text: "/Review_Code", cursor: 12, native: true },
  { text: "/a.b:c-d", cursor: 8, native: true },
  { text: "/back\\slash", cursor: 11, native: false },
  { text: "/review-pr\n> /write-docs\n  > /review-pr", cursor: 14, native: false },
  { text: "/review-pr\n> /write-docs\n  > /review-pr", cursor: 33, native: false },
  { text: "    > /deep", cursor: 11, native: false },
  { text: "😀 /rev", cursor: 7, native: false },
  { text: "tab\t/rev", cursor: 8, native: false },
  { text: "nel\u0085/rev", cursor: 8, native: false },
  { text: "bom\ufeff/rev", cursor: 8, native: false },
  { text: "nbsp\u00a0/rev", cursor: 9, native: false },
  { text: "/rev", cursor: 99, native: false },
  { text: "/rev", cursor: -3, native: false },
];

const BLOCKQUOTE_INPUTS: { text: string; position: number }[] = [
  { text: "/one\n> /two\n@file", position: 0 },
  { text: "/one\n> /two\n@file", position: 7 },
  { text: "/one\n> /two\n@file", position: 12 },
  { text: "   > three spaces", position: 6 },
  { text: "    > four spaces", position: 7 },
  { text: ">", position: 1 },
  { text: "> quote", position: 0 },
  { text: "x", position: 40 },
];

const KINDS: [string, SlashKind][] = [
  ["compact", "command"],
  ["review-pr", "skill"],
  ["write-docs", "skill"],
  ["skill:architect", "skill"],
];

const SLASH_PARTS_INPUTS: { text: string; kinds: [string, SlashKind][] }[] = [
  { text: "/compact then /review-pr and /skill:architect", kinds: KINDS },
  { text: "see /not-a-skill in /usr/bin and https://x.dev/compact", kinds: KINDS },
  { text: "/compacted /compact/ /compact", kinds: KINDS },
  { text: "/review-pr\n> /write-docs\n  > /review-pr", kinds: KINDS },
  { text: "/compact /compact", kinds: KINDS },
  { text: "😀 /review-pr done", kinds: KINDS },
  { text: "/compact", kinds: [] },
  { text: "a\u0085/compact b\ufeff/compact c\u00a0/compact", kinds: KINDS },
  { text: "", kinds: KINDS },
];

const PRIMARY_ACTION_INPUTS: ComposerPrimaryInput[] = [
  { undoPending: true, disabled: true, busy: true },
  { disabled: true, busy: true },
  { sendDisabled: true },
  { sendDisabled: true, busy: true },
  { sendDisabled: true, waiting: true, hasValue: true },
  { busy: true, sendDisabled: true, hasValue: true },
  { waiting: true },
  { waiting: true, hasValue: true },
  { busy: true, hasValue: true, allowBusySubmit: true },
  { busy: true, hasValue: true, allowBusySubmit: false },
  { busy: true, waiting: true, hasValue: true },
  { hasValue: true },
  {},
];

function summary(id: string, patch: Partial<HostSessionSummary> = {}, turn?: TurnState): HostSessionSummary {
  return {
    id,
    projectId: "p1",
    cwd: "/tmp/project-a",
    harness: "codex",
    model: "gpt-5",
    runtimeMode: "supervised",
    title: `codex · ${id}`,
    status: "idle",
    revision: 1,
    createdAt: 1,
    updatedAt: 100,
    ...(turn ? { latestTurn: { runId: `run-${id}`, state: turn } } : {}),
    ...patch,
  };
}

const ROW_STATUS_INPUTS: HostSessionSummary[] = [
  summary("a"),
  summary("a", { needsInput: true, status: "running" }, "failed"),
  summary("a", { updatedAt: 200, seenAt: 100 }, "failed"),
  summary("a", { updatedAt: 200, seenAt: 300 }, "failed"),
  summary("a", { updatedAt: 200, seenAt: 100 }, "settled"),
  summary("a", { updatedAt: 200 }, "settled"),
  summary("a", { updatedAt: 200, seenAt: 100 }, "stopped"),
  summary("a", { updatedAt: 200, seenAt: 200 }, "settled"),
  summary("a", { status: "running" }, "running"),
  summary("a", { status: "running" }, "failed"),
  summary("a", { status: "running" }, "settled"),
  summary("a", { needsInput: true }, "settled"),
  summary("a", { status: "running", openAsk: { kind: "question", title: "Keep the CSV export?" } }, "running"),
  summary("a", { updatedAt: 200, seenAt: 100, openAsk: { kind: "approval", title: "Split the migration" } }, "settled"),
  summary("a", {}, "running"), summary("a", {}, "interrupted"),
  summary("a", { status: "interrupted" }, "interrupted"),
  summary("a", { backgroundTasks: 2, updatedAt: 200, seenAt: 100 }, "settled"),
  summary("a", { backgroundTasks: 1, updatedAt: 200, seenAt: 200 }, "settled"),
  summary("a", { backgroundTasks: 1, updatedAt: 200, seenAt: 100 }, "failed"),
  summary("a", { backgroundTasks: 2, backgroundAgents: 1 }, "settled"),
  summary("a", { status: "running", backgroundTasks: 1 }, "running"),
  summary("a", { backgroundTasks: 1, needsInput: true }, "settled"),
  summary("a", { backgroundTasks: 0, updatedAt: 200, seenAt: 200 }, "settled"),
  summary("a", { backgroundAgents: 0, updatedAt: 200, seenAt: 100 }, "settled"),
  summary("a", { sending: true, updatedAt: 200, seenAt: 100 }, "failed"),
  summary("a", { sending: true, updatedAt: 200, seenAt: 100 }, "settled"),
  summary("a", { sending: true }),
  summary("a", { sending: true, status: "running" }, "running"),
  summary("a", { sending: true, needsInput: true }),
  summary("a", { sending: true, backgroundTasks: 1 }, "failed"),
  summary("a", { sending: true, backgroundTasks: 1, backgroundAgents: 1 }),
];

const INDICATOR_INPUTS: { status: SessionRowStatus; agentsRunning: number; draft: boolean }[] = [
  ...(["needs", "failed", "unseen", "working", "sending", "background", "idle"] as const).flatMap((status) =>
    [0, 1, 4].flatMap((agentsRunning) => [false, true].map((draft) => ({ status, agentsRunning, draft })))),
];

const ROOTS_INPUTS: { rows: HostSessionSummary[]; sessions: HostSessionSummary[] }[] = (() => {
  const parent = summary("parent");
  const agent = summary("agent", { parentSessionId: "parent" });
  const orphan = summary("orphan", { parentSessionId: "deleted" });
  const middle = summary("middle", { parentSessionId: "parent" });
  const below = summary("below", { parentSessionId: "middle" });
  const loopA = summary("loop-a", { parentSessionId: "loop-b" });
  const loopB = summary("loop-b", { parentSessionId: "loop-a" });
  const self = summary("self", { parentSessionId: "self" });
  const empty = summary("empty", { parentSessionId: "" });
  return [
    { rows: [parent, agent, orphan], sessions: [parent, agent, orphan] },
    { rows: [parent, below], sessions: [parent, middle, below] },
    { rows: [parent, below], sessions: [parent, below] },
    { rows: [agent], sessions: [parent, agent] },
    { rows: [loopA, loopB], sessions: [loopA, loopB] },
    { rows: [loopA], sessions: [loopA, loopB] },
    { rows: [self, empty], sessions: [self, empty] },
  ];
})();

const PROJECT_NAME_INPUTS = [
  "/Users/me/app/", "/work/alpha", "remote://m2/tmp/agent-work", "/Users/me", "/home/me/", "~", "", "/", "/Users", "a/b//", "/tmp/a\\b",
  "C:/Users/me", "C:\\Users\\me\\app",
];

const PRETTY_CWD_INPUTS = [
  "/Users/me", "/Users/me/code/", "/home/me/code/app", "/Users", "/srv/app/", "~", "/", "",
  "C:\\Users\\me", "C:\\Users\\me\\app\\", "C:/Users/me/app", "D:\\work", "\\\\server\\share\\x", "//server/share", "/tmp/a\\b",
];

const APPEARANCE_INPUTS: { cwd: string; fields?: ProjectFields }[] = [
  { cwd: "/Users/me/minicode" },
  { cwd: "remote://mock-remote/home/demo/src/api-gateway" },
  { cwd: "/work/alpha", fields: { label: "  Alpha  ", mascot: "frog", colorIndex: 3 } },
  { cwd: "/work/beta", fields: { mascot: "unknown", colorIndex: 9, customColor: "#AbCdEf" } },
  { cwd: "/work/gamma", fields: { label: "   ", colorIndex: 0, customColor: "red" } },
  { cwd: "/work/delta", fields: { colorIndex: -1, mascot: null, label: null } },
  { cwd: "/work/ünïcode-π-😀" },
  { cwd: "/" },
  { cwd: "" },
  ...Array.from({ length: 24 }, (_, index) => ({ cwd: `/p/project-${index}` })),
];

const FOLDER_ACCENT_INPUTS: { colorIndex?: number | null; customColor?: string | null }[] = [
  {},
  { colorIndex: null, customColor: null },
  ...Array.from({ length: PROJECT_COLORS.length + 1 }, (_, colorIndex) => ({ colorIndex })),
  { colorIndex: -1 },
  { colorIndex: 2.5 },
  { colorIndex: 3, customColor: "#AbCdEf" },
  { customColor: "#abcdef" },
  { colorIndex: 3, customColor: "red" },
  { customColor: "#abc" },
  { customColor: "#abcdeg" },
];

const COMMAND_INPUTS: Command[][] = [
  [
    { name: "review-pr", description: "Review", invocation: "review-pr", source: "claude", kind: "file", path: "/home/.claude/skills/review-pr/SKILL.md", scope: "user" },
    { name: "notes", description: "", invocation: "notes", source: "codex", kind: "file", path: "/p/.agents/skills/notes/SKILL.md", scope: "project" },
    { name: "odd", description: "", invocation: "odd", source: "unknown-cli", kind: "file", path: "/p/odd/SKILL.md", scope: "project" },
    { name: "no-path", description: "", invocation: "no-path", source: "claude", kind: "file", scope: "user" },
    { name: "empty-path", description: "", invocation: "empty-path", source: "claude", kind: "file", path: "", scope: "user" },
    { name: "no-scope", description: "", invocation: "no-scope", source: "claude", kind: "file", path: "/x/SKILL.md" },
    { name: "other-scope", description: "", invocation: "other-scope", source: "claude", kind: "file", path: "/x/SKILL.md", scope: "workspace" as Command["scope"] },
  ],
  [
    { name: "skill:architect", description: "Architect", invocation: "skill:architect", source: "pi", kind: "native", inputHint: "<task>" },
    { name: "compact", description: "Compact", invocation: "compact", source: "claude", kind: "native", inputHint: "" },
    { name: "model", description: "", invocation: "model", source: "codex", kind: "native" },
    { name: "gem", description: "", invocation: "gem", source: "gemini", kind: "native" },
    { name: "app", description: "", invocation: "app", source: "minicode", kind: "app" },
    { name: "macro", description: "", invocation: "macro", source: "claude", kind: "macro" as Command["kind"] },
  ],
  [],
];

const CATALOG_INPUTS: { skills: HostSkill[]; truncated: boolean; maxSkills?: number | null }[] = [
  {
    skills: [
      { name: "notes", description: "home notes", path: "/home/.agents/skills/notes/SKILL.md", scope: "user", harnesses: ["codex", "opencode", "pi"] },
      { name: "review-pr", description: "project review", path: "/p/.agents/skills/review-pr/SKILL.md", scope: "project", harnesses: ["pi", "opencode"] },
      { name: "review-pr", description: "claude review", path: "/home/.claude/skills/review-pr/SKILL.md", scope: "user", harnesses: ["claude", "opencode"] },
      { name: "", description: "nameless", path: "/x/SKILL.md", scope: "user", harnesses: ["claude"] },
      { name: "odd", description: "", path: "/x/odd/SKILL.md", scope: "plugin" as HostSkill["scope"], harnesses: ["gemini", "pi", "claude"] },
    ],
    truncated: false,
  },
  { skills: [{ name: "notes", description: "", path: "/n/SKILL.md", scope: "user", harnesses: ["pi"] }], truncated: true, maxSkills: 5000 },
  { skills: [{ name: "notes", description: "", path: "/n/SKILL.md", scope: "user", harnesses: ["pi"] }], truncated: true, maxSkills: null },
  { skills: [{ name: "notes", description: "", path: "/n/SKILL.md", scope: "user", harnesses: ["pi"] }], truncated: false, maxSkills: 5000 },
];

const SLASH_KINDS_INPUTS: { app: { name: string; invocation: string }[]; commands: Command[] }[] = [
  {
    app: [{ name: "compact", invocation: "compact" }, { name: "draft", invocation: "draft" }],
    commands: [
      { name: "compact", description: "", invocation: "compact", source: "claude", kind: "native" },
      { name: "review-pr", description: "", invocation: "review-pr", source: "claude", kind: "file", path: "/r/SKILL.md", scope: "user" },
      { name: "review-pr", description: "", invocation: "review-pr", source: "pi", kind: "native" },
    ],
  },
  { app: [], commands: [{ name: "draft", description: "", invocation: "draft", source: "pi", kind: "native" }] },
];

const METRIC_LOCALE = "en-US";
const METRIC_COUNTS = [0, -5, 980, 999.4, 999.6, 1000, 1049, 1050, 160_300, 999_949, 999_950, 1_234_567, 2_500_000_000, 1_500_000_000_000];
const METRIC_TURNS: { name: string; metrics: TurnMetrics; elapsedMs: number | null }[] = [
  { name: "cache hit, output rate and every count", metrics: { inputTokens: 10, outputTokens: 1800, cacheReadTokens: 160_300, cacheWriteTokens: 4000, cacheHitPercent: 85.6 }, elapsedMs: 1800 / 87 * 1000 },
  { name: "counts only, no duration", metrics: { inputTokens: 980 }, elapsedMs: null },
  { name: "nothing reported", metrics: { inputTokens: 0, outputTokens: null, cacheReadTokens: 0 }, elapsedMs: 5000 },
  { name: "a 0% cache hit still counts", metrics: { cacheHitPercent: 0 }, elapsedMs: 5000 },
  { name: "cache writes alone count but show no detail", metrics: { cacheWriteTokens: 1200 }, elapsedMs: 5000 },
  { name: "output with a zero duration has no rate", metrics: { outputTokens: 500 }, elapsedMs: 0 },
  { name: "a rate just under a thousand rounds into the compact form", metrics: { outputTokens: 9996 }, elapsedMs: 10_000 },
];

const TIME_ZONE = "America/New_York";
const TIME_LOCALE = "en-US";
const ms = (iso: string) => Date.parse(iso);
const NOW = ms("2026-11-05T15:00:00-05:00");
const AFTER_FALLBACK = ms("2026-11-02T00:30:00-05:00");
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

function inZone<T>(cases: T[], run: (input: T) => unknown): string {
  const previous = process.env.TZ;
  process.env.TZ = TIME_ZONE;
  try {
    return vectorFile(cases.map((input) => ({ input: { zone: TIME_ZONE, locale: TIME_LOCALE, ...input }, output: run(input) })));
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
}

const RELATIVE_INPUTS: { value: number; now: number }[] = [
  0, -5, NOW, NOW - 59_400, NOW - 59_500, NOW - 5 * MINUTE, NOW - 2 * HOUR - 5 * MINUTE, NOW - 2 * HOUR, NOW - DAY + MINUTE,
  NOW - 3 * DAY, NOW - 7 * DAY + HOUR, NOW - 7 * DAY, NOW + HOUR, ms("2025-10-07T12:00:00-04:00"), ms("2026-01-01T02:00:00Z"),
].map((value) => ({ value, now: NOW }));

const DATE_INPUTS: { at: number; now: number }[] = [
  { at: ms("2026-10-07T12:00:00-04:00"), now: NOW },
  { at: ms("2025-10-07T12:00:00-04:00"), now: NOW },
  { at: ms("2026-01-01T02:00:00Z"), now: NOW },
  { at: ms("2026-12-31T23:30:00-05:00"), now: NOW },
  { at: ms("2027-01-01T05:30:00Z"), now: NOW },
];

const CLOCK_INPUTS: { at: number; clock: ClockFormat }[] = [
  "2026-11-05T09:05:00-05:00", "2026-11-05T21:40:00-05:00", "2026-11-05T00:00:00-05:00", "2026-11-05T12:00:00-05:00", "2026-11-05T12:59:59-05:00",
].flatMap((iso) => (["12h", "24h"] as const).map((clock) => ({ at: ms(iso), clock })));

const CLOCK_TEXT_INPUTS: { hhmm: string; clock: ClockFormat }[] = [
  "9:05", "09:05", "21:40", "00:00", "12:00", "24:00", "7:75", "99:99", "9:5", "123:00", " 9:05", "09:05 ", "abc", "", "٠٩:٠٥",
].flatMap((hhmm) => (["12h", "24h"] as const).map((clock) => ({ hhmm, clock })));

const DAY_INPUTS: { at: number; now: number }[] = [
  { at: NOW - 6 * HOUR, now: NOW },
  { at: ms("2026-11-04T23:59:00-05:00"), now: NOW },
  { at: ms("2026-11-06T00:01:00-05:00"), now: NOW },
  { at: NOW - 6 * DAY, now: NOW },
  { at: NOW + 6 * DAY, now: NOW },
  { at: NOW - 7 * DAY, now: NOW },
  { at: NOW + 7 * DAY, now: NOW },
  { at: ms("2025-11-05T09:00:00-05:00"), now: NOW },
  { at: ms("2026-11-01T00:30:00-04:00"), now: AFTER_FALLBACK },
  { at: ms("2026-10-31T23:30:00-04:00"), now: AFTER_FALLBACK },
  { at: ms("2026-10-26T00:10:00-04:00"), now: AFTER_FALLBACK },
  { at: ms("2026-10-25T23:50:00-04:00"), now: AFTER_FALLBACK },
];

const QR_21 = Array.from({ length: 21 * 21 }, (_, index) => ((index * 7 + Math.floor(index / 21) * 3) % 5 < 2 ? "1" : "0")).join("");
const QR_INPUTS: { size: number; modules: string }[] = [
  { size: 21, modules: QR_21 },
  { size: 1, modules: "1" },
  { size: 2, modules: "0110" },
  { size: 3, modules: "000000000" },
  { size: 21, modules: QR_21.slice(1) },
  { size: 0, modules: "" },
];
const MINTED_INPUTS = [300_000, 1_767_225_600_000, 0];

const ELAPSED_INPUTS: (number | null)[] = [null, 0, 400, 1_500, 2_500, 59_499, 59_500, 60_000, 61_000, 3_599_000, 3_600_000, -2_500];

const DISPLAY_TITLE_INPUTS: { title: string; harness: HarnessId }[] = [
  { title: "claude · Fix the rail", harness: "claude" },
  { title: "claude · ", harness: "claude" },
  { title: "claude ·  spaced", harness: "claude" },
  { title: "claude", harness: "claude" },
  { title: "Claude Code", harness: "claude" },
  { title: "codex · Port", harness: "claude" },
  { title: "Codex", harness: "codex" },
  { title: "OpenCode", harness: "opencode" },
  { title: "opencode·x", harness: "opencode" },
  { title: "pi · pi · nested", harness: "pi" },
  { title: "Pi", harness: "pi" },
  { title: "", harness: "pi" },
  { title: "My own title", harness: "codex" },
];

const USER_HI: Block = { role: "user", id: "u1", text: "hi" };
const BOT_HELLO: Block = { role: "assistant", id: "a1", text: "héllo 👋" };
const THINKING: Block = { role: "reasoning", id: "r1", text: "so" };
const KNOWN = hostSession(4, [USER_HI, THINKING, BOT_HELLO]);
const delta = (base: number, patch: Partial<Extract<SessionSync, { kind: "delta" }>> = {}): SessionSync =>
  ({ kind: "delta", base, value: hostSession(base + 1, []), blocks: [], ...patch });

const SYNC_INPUTS: { known: HostSession | null; sync: SessionSync }[] = [
  { known: null, sync: { kind: "snapshot", value: KNOWN } },
  { known: KNOWN, sync: { kind: "snapshot", value: hostSession(9, [USER_HI]) } },
  { known: KNOWN, sync: { kind: "unchanged", revision: 4 } },
  { known: KNOWN, sync: { kind: "unchanged", revision: 3 } },
  { known: null, sync: { kind: "unchanged", revision: 4 } },
  { known: KNOWN, sync: { kind: "unknown" } },
  { known: null, sync: delta(4) },
  { known: KNOWN, sync: delta(3) },
  { known: KNOWN, sync: delta(4) },
  { known: KNOWN, sync: delta(4, { value: hostSession(5, [], { title: "Renamed" }) }) },
  { known: KNOWN, sync: delta(4, { blockIds: ["u1", "a1", "u2"], blocks: [{ role: "assistant", id: "a1", text: "done" }, { role: "user", id: "u2", text: "next" }] }) },
  { known: KNOWN, sync: delta(4, { blocks: [{ role: "user", id: "u9", text: "outside the order" }] }) },
  { known: KNOWN, sync: delta(4, { blockIds: ["u1", "missing"] }) },
  { known: KNOWN, sync: delta(4, { appends: [{ blockId: "a1", from: 8, append: " there" }, { blockId: "r1", from: 2, append: " then" }] }) },
  { known: KNOWN, sync: delta(4, { appends: [{ blockId: "a1", from: 8, append: "!" }, { blockId: "a1", from: 9, append: "?" }] }) },
  { known: KNOWN, sync: delta(4, { appends: [{ blockId: "a1", from: 11, append: "!" }] }) },
  { known: KNOWN, sync: delta(4, { appends: [{ blockId: "a1", from: 7, append: "!" }] }) },
  { known: KNOWN, sync: delta(4, { appends: [{ blockId: "u1", from: 2, append: "!" }] }) },
  { known: KNOWN, sync: delta(4, { appends: [{ blockId: "zz", from: 0, append: "!" }] }) },
  { known: KNOWN, sync: delta(4, { blocks: [{ role: "assistant", id: "a1", text: "new" }], appends: [{ blockId: "a1", from: 3, append: "er" }] }) },
];

const SYNC_TRACE: SessionSync[] = [
  { kind: "snapshot", value: hostSession(1, [USER_HI]) },
  delta(1, { blockIds: ["u1", "a1"], blocks: [{ role: "assistant", id: "a1", text: "" }] }),
  delta(2, { appends: [{ blockId: "a1", from: 0, append: "hé" }] }),
  delta(3, { appends: [{ blockId: "a1", from: 2, append: "llo 👋" }] }),
  { kind: "unchanged", revision: 4 },
  delta(7, { appends: [{ blockId: "a1", from: 8, append: " lost" }] }),
  { kind: "snapshot", value: hostSession(8, [USER_HI, { role: "assistant", id: "a1", text: "héllo 👋 again" }]) },
  delta(8, { blockIds: ["a1"] }),
];

function runSyncTrace(steps: SessionSync[]) {
  let known: HostSession | undefined;
  return steps.map((sync) => {
    const result = applySessionSync(known, sync);
    if (result.kind === "apply") known = result.next;
    return result;
  });
}

const LIST_ROWS = [summary("a", { title: "A" }), summary("b", { title: "B" })];
const LIST_EVENT_INPUTS: { rows: HostSessionSummary[]; event: SessionsListEvent }[] = [
  { rows: LIST_ROWS, event: { kind: "upsert", session: summary("a", { title: "A2" }) } },
  { rows: LIST_ROWS, event: { kind: "upsert", session: summary("c", { title: "C" }) } },
  { rows: LIST_ROWS, event: { kind: "remove", sessionId: "b" } },
  { rows: LIST_ROWS, event: { kind: "remove", sessionId: "missing" } },
  { rows: [], event: { kind: "upsert", session: summary("a") } },
  { rows: LIST_ROWS, event: { kind: "unknown" } },
];

const MISMATCH = {
  app: "This app is older than this machine's backend. Install the latest app.",
  backend: "This machine's backend is older than this app. Update the backend on that machine.",
  both: "This app and this machine's backend are incompatible versions. Update both.",
};
const STATUS_NOW = ms("2026-11-05T15:00:00-05:00");
const RECONNECTING_STATUS: HostStatus = { kind: "reconnecting", attempt: 3, lastError: { reason: "closed", message: "Connection closed" }, nextRetryAt: null };
const HOST_STATUSES: HostStatus[] = [
  { kind: "connecting" },
  { kind: "open", welcome: {} } as HostStatus,
  RECONNECTING_STATUS,
  { kind: "failed", reason: "unpaired", message: "Revoked" },
  { kind: "failed", reason: "environment_mismatch", message: "Reset" },
  { kind: "failed", reason: "app_outdated", message: "Local backend is newer" },
  { kind: "failed", reason: "protocol_mismatch", message: MISMATCH.app },
  { kind: "failed", reason: "protocol_mismatch", message: MISMATCH.backend },
  { kind: "failed", reason: "protocol_mismatch", message: MISMATCH.both },
  { kind: "failed", reason: "protocol_mismatch", message: "raw" },
  { kind: "failed", reason: "forbidden", message: "Origin refused" },
];
const shownStatus = (status: HostStatus) => (status.kind === "open" ? { kind: "open" } : status);

const STATUS_KIND_INPUTS = HOST_STATUSES.flatMap((status) =>
  [undefined, true, false].map((grace) => ({ status: shownStatus(status), ...(grace === undefined ? {} : { grace }) })));

const CONNECTION_INPUTS: MachineConnection[] = HOST_STATUSES.flatMap((status) => [
  { status, grace: false, slow: false, network: true },
  { status, grace: false, slow: false, network: false, lastSeen: STATUS_NOW - 3 * MINUTE },
  { status, grace: true, slow: false, network: true },
  { status, grace: true, slow: true, network: true },
  { status, grace: true, slow: true, network: true, lastSeen: STATUS_NOW - MINUTE },
]);

const CONNECTION_STATES: ConnectionState[] = [
  { kind: "connected" },
  { kind: "disconnected" },
  { kind: "unpaired" },
  { kind: "reset" },
  { kind: "needs-sign-in" },
  { kind: "sign-in-refused" },
  { kind: "connecting" },
  { kind: "connecting", progress: "Connecting" },
  { kind: "connecting", progress: "Reconnecting" },
  { kind: "connecting", progress: "Updating" },
  { kind: "offline" },
  { kind: "offline", message: "Not answering" },
  { kind: "offline", lastSeen: STATUS_NOW - 5 * MINUTE, attempt: 4 },
  { kind: "offline", lastSeen: STATUS_NOW - 2 * HOUR - 5 * MINUTE, network: false },
  { kind: "offline", network: false },
  { kind: "offline", lastSeen: STATUS_NOW - 30_000, through: "Studio" },
  { kind: "offline", message: MISMATCH.app, update: "app" },
  { kind: "offline", message: MISMATCH.backend, update: "backend" },
  { kind: "offline", message: MISMATCH.both, update: "both" },
];

const BANNER_INFO_INPUTS = CONNECTION_STATES.flatMap((state) => [
  { name: "Studio", state, device: "iPhone" },
  { name: "Atlas", state, device: "Mac", savedAt: STATUS_NOW - 3 * DAY },
]);

const at = (machine: string, state: ConnectionState, name = machine) => ({ machine, name, state });
const OFFLINE: ConnectionState = { kind: "offline", lastSeen: STATUS_NOW - 2 * MINUTE, attempt: 4 };
const BLIP: ConnectionState = { kind: "connecting", progress: "Reconnecting" };
const QUIET: ConnectionState = { kind: "connecting" };
const WAITING: ConnectionState = { kind: "offline", lastSeen: STATUS_NOW - 2 * MINUTE, network: false };
const BANNERS_INPUTS: { machines: ReturnType<typeof at>[]; device: string; listed?: string[]; deviceCard?: false; savedAt?: number }[] = [
  { machines: [], device: "iPhone" },
  { machines: [at("A", { kind: "connected" }), at("B", QUIET)], device: "iPhone" },
  { machines: [at("A", OFFLINE), at("B", { kind: "connected" })], device: "iPhone" },
  { machines: [at("A", BLIP), at("B", BLIP), at("C", { kind: "connecting", progress: "Connecting" })], device: "iPhone" },
  { machines: [at("A", BLIP), at("B", BLIP)], device: "iPhone" },
  { machines: [at("A", OFFLINE), at("B", OFFLINE)], device: "iPhone" },
  { machines: [at("A", BLIP), at("B", OFFLINE)], device: "iPhone" },
  { machines: [at("A", OFFLINE), at("B", { kind: "unpaired" }), at("C", OFFLINE), at("D", { kind: "disconnected" })], device: "iPhone" },
  { machines: [at("A", OFFLINE), at("B", { kind: "unpaired" })], device: "iPhone" },
  { machines: [at("A", { kind: "disconnected" }), at("B", { kind: "disconnected" })], device: "iPhone" },
  { machines: [at("A", WAITING), at("B", WAITING), at("C", BLIP)], device: "iPhone" },
  { machines: [at("A", WAITING), at("B", { kind: "unpaired" })], device: "iPhone" },
  { machines: [at("A", QUIET), at("B", OFFLINE)], device: "iPhone", listed: ["A", "B"] },
  { machines: [at("A", QUIET), at("B", QUIET)], device: "iPhone", listed: ["A", "B"] },
  { machines: [at("A", QUIET), at("B", OFFLINE)], device: "iPhone", listed: ["B"] },
  { machines: [at("This Mac", OFFLINE), at("A", WAITING), at("B", WAITING)], device: "Mac", deviceCard: false },
  { machines: [at("A", WAITING)], device: "Mac", deviceCard: false },
  { machines: [at("a", OFFLINE, "example-mac-pro-with-a-very-long-host-name.local"), at("b", OFFLINE, "Atlas"), at("c", OFFLINE, "Atlas")], device: "iPhone" },
  { machines: [at("A", { kind: "needs-sign-in" }), at("B", { kind: "needs-sign-in" })], device: "Mac" },
  { machines: [at("A", { kind: "sign-in-refused" }), at("B", { kind: "sign-in-refused" })], device: "Mac" },
  { machines: [at("A", { kind: "offline", message: MISMATCH.app, update: "app" }), at("B", OFFLINE)], device: "Mac", savedAt: STATUS_NOW - HOUR },
];

const STATUS_KINDS = Object.keys(MACHINE_STATUS_WORD) as MachineStatusKind[];
const STATUS_TEXT_INPUTS = STATUS_KINDS.flatMap((kind) => [
  { kind },
  { kind, startedAt: STATUS_NOW - 3 * DAY - 2 * HOUR - 59_000, lastSeen: STATUS_NOW - 5 * MINUTE },
  { kind, startedAt: STATUS_NOW - 4 * HOUR - 12 * MINUTE, lastSeen: STATUS_NOW - 10_000 },
  { kind, startedAt: STATUS_NOW - 59_999, lastSeen: STATUS_NOW - 2 * HOUR },
]);
const DURATION_INPUTS = [-5_000, 0, 59_999, 60_000, 3_599_999, 3_600_000, 4 * HOUR + 12 * MINUTE, DAY - 1, DAY, 3 * DAY + 2 * HOUR + 59 * MINUTE];


const SUBAGENT_LABELS = [
  "Task: Review the auth flow",
  "agent · Explore the repo. Then report what you find.",
  "SUBAGENT - Check the tests",
  "Taskforce review of the queue",
  "  ",
  "Subagent:",
  "What breaks first? Start with the parser.",
  "Map every caller of the session store, then the places that write it, and their tests",
  "Investigatethewholerepositoryforanyplacethatstilltalkstotheoldapiwithoutaretry",
  "Rewrite the storage layer so every write lands,; afterwards verify",
  "Révise l’interface des réglages de façon à ce que chaque élément reste lisible",
];

type BlobPage = { name: string; mimeType: string; size: number; offset: number; data: string };
const PNG: BlobPage = { name: "shot.png", mimeType: "image/png", size: 5, offset: 3, data: "YWJj" };
const BLOB_READS: { case: string; size?: number; pages: BlobPage[] }[] = [
  { case: "two aligned pages", size: 5, pages: [PNG, { ...PNG, offset: 5, data: "ZGU=" }] },
  { case: "one page holding it all", pages: [{ ...PNG, size: 2, offset: 2, data: "/+8=" }] },
  { case: "an empty blob", pages: [{ ...PNG, size: 0, offset: 0, data: "" }] },
  { case: "a stated size the machine contradicts", size: 6, pages: [PNG] },
  { case: "a type that changes between pages", pages: [PNG, { ...PNG, mimeType: "image/jpeg", offset: 5, data: "ZGU=" }] },
  { case: "a page that does not advance", pages: [PNG, { ...PNG, offset: 3, data: "" }] },
  { case: "a page past the end", pages: [{ ...PNG, offset: 6, data: "YWJjZGVm" }] },
  { case: "data that is not base64", pages: [{ ...PNG, data: "YW*j" }] },
  { case: "data not a multiple of four", pages: [{ ...PNG, data: "YWJ" }] },
  { case: "a byte count that disagrees with the offset", pages: [{ ...PNG, offset: 4, data: "YWJj" }] },
  { case: "padding before the last page", pages: [{ ...PNG, size: 8, offset: 2, data: "YWI=" }] },
  { case: "a size past JavaScript's safe integers", pages: [{ ...PNG, size: 2 ** 53, offset: 3 }] },
];

async function readBlobCase(input: { size?: number; pages: BlobPage[] }): Promise<unknown> {
  const pages = [...input.pages];
  const host = { call: async () => { const page = pages.shift(); if (!page) throw new Error("no page left"); return page; } };
  try {
    const blob = await readBlob(host as never, { id: "shot", ...(input.size === undefined ? {} : { size: input.size }) });
    return { name: blob.name, mimeType: blob.mimeType, size: blob.size, bytes: [...Buffer.from(blob.chunks.join(""), "base64")] };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

const ATTACHMENTS: { name: string; mimeType: string; size: number }[] = [
  { name: "shot.png", mimeType: "image/png", size: 1280 },
  { name: "photo", mimeType: "image/heic", size: 0 },
  { name: "Photo.HEIC", mimeType: "application/octet-stream", size: 1023 },
  { name: "scan.pdf", mimeType: "image/png", size: 1024 },
  { name: "notes.txt", mimeType: "", size: 10189 },
  { name: "clip.mov", mimeType: "video/quicktime", size: 10240 },
  { name: "song", mimeType: "audio/mpeg", size: 1048576 },
  { name: "bundle.tar.gz", mimeType: "application/gzip", size: 26214400 },
  { name: "backup.7Z", mimeType: "application/octet-stream", size: 1073741824 },
  { name: ".zip", mimeType: "", size: 5 * 1024 ** 4 },
  { name: "archive.zip/inside", mimeType: "", size: 10188 },
  { name: "dir/", mimeType: "inode/directory", size: 10239 },
  { name: "/", mimeType: "", size: 2 },
  { name: "report.final.docx", mimeType: "", size: 1536 },
  { name: "Makefile.longextension", mimeType: "text/x-makefile", size: 512000 },
  { name: "trailing.", mimeType: "text/plain", size: 1 },
  { name: "café.SVG", mimeType: "", size: 2621 },
  { name: "notes.lua", mimeType: "application/octet-stream", size: 1025 },
];

const ACTIVITY_BLOCKS: { name: string; blocks: Block[]; running: boolean }[] = [
  { name: "reads, a search and an edit", running: false, blocks: [
    { id: "t1", role: "tool", title: "Read", kind: "read", preview: { kind: "read", path: "/w/src/a.ts" }, status: "completed" },
    { id: "t2", role: "tool", title: "Grep", kind: "search", preview: { kind: "search", query: "foo" } },
    { id: "t3", role: "tool", title: "Edit", kind: "edit", preview: { kind: "write", path: "C:\\w\\b.ts" } },
    { id: "a", role: "assistant", text: "Next." },
    { id: "t4", role: "tool", title: "Bash", kind: "execute", status: "completed", detail: "ok" },
    { id: "t5", role: "tool", title: "pnpm test --filter web", kind: "execute", status: "failed", preview: { kind: "shell", command: "pnpm test", output: "1 failed" } },
  ] },
  { name: "thinking and live work", running: true, blocks: [
    { id: "r1", role: "reasoning", text: "Looking at it", streaming: true },
    { id: "r2", role: "reasoning", text: "{\"json\":true}" },
    { id: "t1", role: "tool", title: "Reading src/x.ts", kind: "read", status: "pending" },
    { id: "t2", role: "tool", title: "edited  notes.md", kind: "edit", status: "in_progress" },
  ] },
  { name: "helpers, the web and other tools", running: false, blocks: [
    { id: "t1", role: "tool", title: "Task", kind: "task", agentRun: { name: "Review the change", steps: [] } },
    { id: "t2", role: "tool", title: "Subagent", kind: "agent" },
    { id: "t3", role: "tool", title: "fetch", kind: "WebSearch", preview: { kind: "search", query: "rust gpui" } },
    { id: "t4", role: "tool", title: "fetch", kind: "fetch" },
    { id: "t5", role: "tool", title: "mcp__x__y", kind: "other" },
    { id: "t6", role: "tool", title: "tool", kind: "other" },
    { id: "u", role: "future" } as unknown as Block,
  ] },
  { name: "background commands", running: true, blocks: [
    { id: "t1", role: "tool", title: "Bash", kind: "execute", background: true, status: "running" },
    { id: "t2", role: "tool", title: "Bash", kind: "execute", background: true, status: "pending" },
    { id: "t3", role: "tool", title: "Bash", kind: "execute", background: true, status: "completed" },
    { id: "t4", role: "tool", title: "Bash", kind: "execute", background: true, status: "failed" },
  ] },
  { name: "one helper and finished steps", running: true, blocks: [
    { id: "t1", role: "tool", title: "Agent", kind: "agent", agentRun: { name: "  ", steps: [] }, status: "completed" },
    { id: "t2", role: "tool", title: "Read", kind: "read", preview: { kind: "read", fileName: "c.md" } },
  ] },
];
type PageAction = { do: "choose"; option: string } | { do: "write"; text: string } | { do: "attach"; files: string[] } | { do: "continue" } | { do: "skip" } | { do: "back" };
const PAGE_QUESTIONS: QuestionLike[] = [
  { id: "q1", multiSelect: false, allowCustom: true, options: [{ id: "a", label: "Yes" }, { id: "b", label: "No" }, { id: "o", label: " other " }] },
  { id: "q2", multiSelect: true, allowCustom: true, options: [{ id: "x", label: "X" }, { id: "y", label: "Y" }] },
  { id: "q3", multiSelect: false, allowCustom: false, options: [{ id: "m", label: "Other" }, { id: "n", label: "None" }] },
];
const PAGE_TRACES: { questions: QuestionLike[]; actions: PageAction[] }[] = [
  { questions: PAGE_QUESTIONS, actions: [
    { do: "continue" }, { do: "choose", option: "a" }, { do: "choose", option: "b" }, { do: "continue" },
    { do: "choose", option: "x" }, { do: "write", text: "  note  " }, { do: "choose", option: "y" }, { do: "choose", option: "x" },
    { do: "back" }, { do: "back" }, { do: "continue" }, { do: "continue" }, { do: "choose", option: "m" }, { do: "continue" },
  ] },
  { questions: PAGE_QUESTIONS, actions: [{ do: "skip" }, { do: "skip" }, { do: "skip" }] },
  { questions: PAGE_QUESTIONS, actions: [
    { do: "choose", option: "o" }, { do: "continue" }, { do: "write", text: "   " }, { do: "continue" }, { do: "write", text: "é".repeat(10_001) },
    { do: "continue" }, { do: "write", text: "fine" }, { do: "choose", option: "a" }, { do: "continue" },
    { do: "attach", files: ["shot.png"] }, { do: "continue" }, { do: "skip" },
  ] },
  { questions: PAGE_QUESTIONS, actions: [{ do: "write", text: "mine" }, { do: "continue" }, { do: "write", text: "both" }, { do: "choose", option: "y" }, { do: "skip" }, { do: "back" }, { do: "continue" }, { do: "choose", option: "n" }, { do: "continue" }] },
  { questions: [], actions: [{ do: "continue" }, { do: "back" }, { do: "skip" }] },
];

function runPageTrace(questions: QuestionLike[], actions: PageAction[]) {
  let pages: QuestionPages<string> = FIRST_QUESTION_PAGE;
  const steps: unknown[] = [];
  for (const action of actions) {
    const { question } = questionPage(questions, pages);
    let reply: unknown;
    if (action.do === "back") pages = previousQuestionPage(questions, pages);
    else if (action.do === "choose") pages = chooseQuestionOption(pages, question!, action.option);
    else if (action.do === "write") pages = writeQuestionAnswer(pages, question!, action.text);
    else if (action.do === "attach") pages = attachQuestionFiles(pages, question!, action.files);
    else {
      const move = action.do === "continue" ? continueQuestionPage(questions, pages) : skipQuestionPage(questions, pages);
      if ("reply" in move) reply = move.reply;
      else pages = move.pages;
    }
    const page = questionPage(questions, pages);
    steps.push({ pages, page: { index: page.index, total: page.total, question: page.question?.id ?? null, last: page.last, ready: page.ready }, reply: reply ?? null });
    if (reply) break;
  }
  return steps;
}

const conversationHit = (id: string, score: number, updatedAt: number): AppSearchHit => ({ id, kind: "conversation", sessionId: id, cwd: "/w", harness: "claude", title: id, updatedAt, score, positions: [0] });
const messageHit = (id: string, score: number, updatedAt: number): AppSearchHit => ({ id, kind: "message", sessionId: "s", cwd: "/w", harness: "pi", title: "T", updatedAt, blockId: id, role: "user", preview: "p", score });
const fileHit = (id: string, score: number, relative = id): AppSearchHit => ({ id, kind: "file", path: `/w/${relative}`, relative, name: relative, score, positions: [] });
const contentHit = (id: string, line: number): AppSearchHit => ({ id, kind: "content", path: "/w/a.ts", relative: "a.ts", name: "a.ts", line, column: 1, preview: id });
const projectHit = (id: string, score: number, name = id): AppSearchHit => ({ id, kind: "project", path: `/p/${name}`, name, score, positions: [1, 2] });
const SEARCH_MERGE_INPUTS: { name: string; scope: SearchScope; lists: AppSearchHit[][] }[] = [
  { name: "sessions group above files on a tie", scope: "all", lists: [[fileHit("f", 50), conversationHit("c", 50, 1)]] },
  { name: "every kind keeps its group order", scope: "all", lists: [[projectHit("p", 90), contentHit("x", 3), fileHit("f", 70), messageHit("m", 80, 1), conversationHit("c", 10, 1)]] },
  { name: "a higher score replaces its duplicate", scope: "all", lists: [[fileHit("f", 10, "low.ts")], [fileHit("f", 30, "high.ts")]] },
  { name: "an equal score keeps the first duplicate", scope: "all", lists: [[conversationHit("c", 20, 1)], [conversationHit("c", 20, 9)]] },
  { name: "content duplicates keep the first", scope: "files", lists: [[contentHit("x", 1)], [contentHit("x", 2)]] },
  { name: "equal scores sort newer first", scope: "conversations", lists: [[conversationHit("old", 30, 100), conversationHit("new", 30, 200), conversationHit("top", 40, 1), messageHit("m1", 5, 1), messageHit("m2", 5, 7)]] },
  { name: "files tie on their relative path", scope: "files", lists: [[fileHit("b", 10, "beta.ts"), fileHit("a", 10, "Alpha.ts"), fileHit("c", 10, "alpha.ts"), fileHit("d", 12, "zeta.ts")]] },
  { name: "projects tie on their name", scope: "projects", lists: [[projectHit("1", 5, "web"), projectHit("2", 5, "Api"), projectHit("3", 5, "api"), projectHit("4", 9, "zed")]] },
  { name: "a scope drops the other groups", scope: "projects", lists: [[conversationHit("c", 99, 1), fileHit("f", 99), projectHit("p", 1)]] },
  { name: "all caps each group", scope: "all", lists: [Array.from({ length: 10 }, (_, index) => conversationHit(`c${index}`, index, 1)), Array.from({ length: 8 }, (_, index) => projectHit(`p${index}`, index))] },
  { name: "conversations scope widens its groups", scope: "conversations", lists: [Array.from({ length: 26 }, (_, index) => conversationHit(`c${index}`, 26 - index, 1))] },
  { name: "nothing found", scope: "all", lists: [] },
];

export const CORE_VECTORS: Record<string, () => string | Promise<string>> = {
  ...AGGREGATE_VECTORS,
  ...COLLATION_VECTORS,
  "search/merge": () => vectorFile(SEARCH_MERGE_INPUTS.map((input) => ({ input, output: flattenGrouped(groupHits(mergeHits(...input.lists), input.scope)) }))),
  ...SHORTCUT_VECTORS,
  ...ACCOUNT_VECTORS,
  ...LABEL_VECTORS,
  ...MODEL_VECTORS,
  ...PREF_VECTORS,
  ...SESSION_SEARCH_VECTORS,
  ...SKILL_DOCUMENT_VECTORS,
  ...REMINDER_VECTORS, ...SKILL_VECTORS,
  ...MCP_VECTORS, ...VISUAL_VECTORS,
  "skills/slash-token-at": () =>
    vectorFile(SLASH_TOKEN_INPUTS.map((input) => ({ input, output: slashTokenAt(input.text, input.cursor, input.native) }))),
  "skills/is-markdown-blockquote-position": () =>
    vectorFile(BLOCKQUOTE_INPUTS.map((input) => ({ input, output: isMarkdownBlockquotePosition(input.text, input.position) }))),
  "skills/slash-text-parts": () =>
    vectorFile(SLASH_PARTS_INPUTS.map((input) => ({ input, output: slashTextParts(input.text, new Map(input.kinds)) }))),
  "composer-action/primary": () =>
    vectorFile(PRIMARY_ACTION_INPUTS.map((input) => ({ input, output: composerPrimaryAction(input) }))),
  "session-list/row-status": () =>
    vectorFile(ROW_STATUS_INPUTS.map((input) => ({
      input,
      output: { status: sessionRowStatus(input), unseen: isUnseen(input), busy: isSessionBusy(input) },
    }))),
  "session-list/row-indicator": () =>
    vectorFile(INDICATOR_INPUTS.map((input) => ({
      input,
      output: sessionRowIndicator(input.status, input.agentsRunning, { draft: input.draft }),
    }))),
  "session-list/flat-list-roots": () =>
    vectorFile(ROOTS_INPUTS.map((input) => ({ input, output: flatListRoots(input.rows, input.sessions).map((row) => row.id) }))),
  "skills/commands-as-skills": () =>
    vectorFile(COMMAND_INPUTS.map((commands) => ({ input: { commands }, output: commandsAsSkills(commands) }))),
  "skills/merge-catalog": () =>
    vectorFile(CATALOG_INPUTS.map((input) => {
      const catalog = mergeCatalog(input.skills, input.truncated, input.maxSkills);
      return { input, output: { skills: [...catalog], truncated: catalog.truncated ?? false, maxSkills: catalog.maxSkills ?? null } };
    })),
  "skills/slash-kinds": () =>
    vectorFile(SLASH_KINDS_INPUTS.map((input) => {
      const app = input.app.map((command): AppCommand => ({ kind: "app", source: "monocode", description: "", ...command }));
      return { input, output: [...slashKinds([...app, ...commandsAsSkills(input.commands)])] };
    })),
  "paths/project-name": () =>
    vectorFile(PROJECT_NAME_INPUTS.map((cwd) => ({ input: { cwd }, output: projectName(cwd) }))),
  "paths/pretty-cwd": () =>
    vectorFile(PRETTY_CWD_INPUTS.map((cwd) => ({ input: { cwd }, output: prettyCwd(cwd) }))),
  "appearance/project": () =>
    vectorFile(APPEARANCE_INPUTS.map((input) => {
      const appearance = resolveProjectAppearance(input.cwd, input.fields);
      const palette = PROJECT_COLORS.indexOf(appearance.color as (typeof PROJECT_COLORS)[number]);
      const color = palette >= 0 ? { palette } : { custom: appearance.color };
      return { input, output: { mascot: appearance.mascot.name, rest: appearance.mascot.rest, talk: appearance.mascot.talk, color, label: appearance.label } };
    })),
  "appearance/folder-accent": () =>
    vectorFile(FOLDER_ACCENT_INPUTS.map((input) => {
      const accent = folderAccent(input.colorIndex, input.customColor);
      const palette = accent === undefined ? -1 : PROJECT_COLORS.indexOf(accent as (typeof PROJECT_COLORS)[number]);
      const output = accent === undefined ? null : palette >= 0 ? { palette } : { custom: accent };
      return { input, output };
    })),
  "appearance/palette": () =>
    vectorFile(PROJECT_COLORS.map((css, index) => {
      const [hue, saturation, lightness] = (css.match(/[\d.]+/g) ?? []).map(Number);
      const { r, g, b } = hslToRgb(hue!, saturation!, lightness!);
      return { input: { index, css }, output: `rgb(${r}, ${g}, ${b})` };
    })),
  "labels/handoff": () =>
    vectorFile(([
      { from: "claude", messages: 1, omitted: 0 },
      { from: "codex", messages: 12, omitted: 3 },
      { from: "opencode", messages: 0, omitted: 0 },
      { from: "aider", messages: 2, omitted: 1 },
    ] as const).map((input) => ({ input, output: handoffLabel(input) }))),
  "edit-last-turn/editable": () =>
    vectorFile(EDIT_LAST_TURN_INPUTS.map((input) => ({
      input,
      output: {
        editable: canEditLastTurn(input.session, input.session.blocks ?? []),
        block: lastUserTurnBlock(input.session.blocks ?? [])?.id ?? null,
      },
    }))),
  "notes/title": () =>
    vectorFile(NOTE_TITLE_INPUTS.map((text) => ({ input: { text }, output: noteTitle(text) }))),
  "notes/unwrap-markdown": () =>
    vectorFile(UNWRAP_INPUTS.map((text) => ({ input: { text }, output: unwrapMarkdown(text) }))),
  "appearance/session-mascot": () =>
    vectorFile(SESSION_MASCOT_INPUTS.map((attributes) => ({ input: { attributes }, output: sessionMascot({ attributes }) ?? null }))),
  "appearance/session-badges": () =>
    vectorFile(SESSION_BADGES_INPUTS.map((input) => ({ input, output: sessionBadges(input) }))),
  "task-list/progress": () =>
    vectorFile(TASK_PROGRESS_INPUTS.map((items) => ({
      input: { items },
      output: taskListProgressLabel(items.flatMap((item): TaskListItem[] => item.status === "unknown" ? [] : [{ text: item.text, status: item.status }])),
    }))),
  "labels/session-display-title": () =>
    vectorFile(DISPLAY_TITLE_INPUTS.map((input) => ({ input, output: sessionDisplayTitle(input.title, input.harness) }))),
  "session-sync/apply": () =>
    vectorFile(SYNC_INPUTS.map((input) => ({ input, output: applySessionSync(input.known ?? undefined, input.sync) }))),
  "session-sync/trace": () => vectorFile([{ input: { steps: SYNC_TRACE }, output: runSyncTrace(SYNC_TRACE) }]),
  "session-sync/list-event": () =>
    vectorFile(LIST_EVENT_INPUTS.map((input) => ({ input, output: applySessionListEvent(input.rows, input.event) }))),
  ...STORAGE_VECTORS,
  "machine-status/kind": () =>
    vectorFile(STATUS_KIND_INPUTS.map((input) => ({ input, output: machineStatusKind(input) }))),
  "machine-status/words": () =>
    vectorFile(STATUS_KINDS.map((kind) => ({ input: { kind, name: "Studio" }, output: { word: MACHINE_STATUS_WORD[kind], title: machineStatusTitle(kind, "Studio") } }))),
  "machine-status/duration": () =>
    vectorFile(DURATION_INPUTS.map((milliseconds) => ({ input: { milliseconds }, output: machineDuration(milliseconds) }))),
  "machine-status/status-text": () =>
    inZone(STATUS_TEXT_INPUTS.map((input) => ({ ...input, now: STATUS_NOW })), (input) => machineStatusText(input.kind, input)),
  "machine-status/daemon-state": () =>
    vectorFile(CONNECTION_INPUTS.map((connection) => ({ input: { ...connection, status: shownStatus(connection.status) }, output: daemonState(connection) }))),
  "machine-status/state-words": () =>
    vectorFile(CONNECTION_STATES.map((state) => ({
      input: { state },
      output: { kind: connectionStatusKind(state), word: connectionWord(state), shown: connectionShown(state), tone: connectionTone(state) },
    }))),
  "machine-status/banner-info": () =>
    inZone(BANNER_INFO_INPUTS.map((input) => ({ ...input, now: STATUS_NOW })), (input) => bannerInfo(input.name, input.state, input.now, { device: input.device, savedAt: input.savedAt }) ?? null),
  "machine-status/connection-line": () =>
    inZone(CONNECTION_STATES.map((state) => ({ state, device: "iPhone", now: STATUS_NOW })), (input) => connectionLine(input.state, input.now, { device: input.device }) ?? null),
  "machine-status/banners": () =>
    inZone(BANNERS_INPUTS.map((input) => ({ ...input, now: STATUS_NOW })), (input) => machineBanners(input.machines, input.now, {
      device: input.device,
      ...(input.listed ? { listed: new Set(input.listed) } : {}),
      ...(input.deviceCard === false ? { deviceCard: false as const } : {}),
      ...(input.savedAt === undefined ? {} : { savedAt: input.savedAt }),
    })),
  ...FOLLOW_UP_VECTORS,
  ...TOOL_CALL_VECTORS,
  ...SESSION_TURN_VECTORS,
  ...WORK_STATUS_VECTORS,
  "blobs/read": async () =>
    vectorFile(await Promise.all(BLOB_READS.map(async (input) => ({ input, output: await readBlobCase(input) })))),
  "attachments/describe": () =>
    vectorFile(ATTACHMENTS.map((input) => ({
      input,
      output: { mime: attachmentMime(input.name, input.mimeType), category: attachmentCategory(input.name, input.mimeType), meta: attachmentMeta(input.name, input.size) },
    }))),
  "activity/groups": () =>
    vectorFile(ACTIVITY_BLOCKS.map((input) => ({ input, output: activityGroups(input.blocks, input.running) }))),
  ...TURN_ITEM_VECTORS,
  ...AGENT_ROW_VECTORS,
  "questions/pages": () =>
    vectorFile(PAGE_TRACES.map((input) => ({ input, output: runPageTrace(input.questions, input.actions) }))),
  "time/relative": () => inZone(RELATIVE_INPUTS, (input) => formatRelative(input.value, input.now, TIME_LOCALE)),
  "time/date": () => inZone(DATE_INPUTS, (input) => formatDate(input.at, input.now, TIME_LOCALE)),
  "time/clock": () => inZone(CLOCK_INPUTS, (input) => formatClock(input.at, input.clock, TIME_LOCALE)),
  "time/clock-text": () => inZone(CLOCK_TEXT_INPUTS, (input) => formatClockText(input.hhmm, input.clock, TIME_LOCALE)),
  "time/day-time": () =>
    inZone(DAY_INPUTS.flatMap((input) => (["12h", "24h"] as const).map((clock) => ({ ...input, clock }))), (input) =>
      formatDayTime(input.at, input.now, input.clock, TIME_LOCALE)),
  "time/day-label": () => inZone(DAY_INPUTS, (input) => formatDayLabel(input.at, input.now, TIME_LOCALE)),
  "pairing/qr-path": () => vectorFile(QR_INPUTS.map((qr) => ({ input: { qr }, output: qrPath(qr) }))),
  "pairing/minted-at": () => vectorFile(MINTED_INPUTS.map((expiresAt) => ({ input: { expiresAt }, output: mintedAt({ expiresAt }) }))),
  "time/elapsed": () => vectorFile(ELAPSED_INPUTS.map((elapsedMs) => ({ input: { elapsedMs }, output: formatElapsed(elapsedMs) }))),
  "turn-metrics/count": () => vectorFile(METRIC_COUNTS.map((value) => ({ input: { value, locale: METRIC_LOCALE }, output: formatMetricCount(value, METRIC_LOCALE) }))),
  "turn-metrics/summary": () => vectorFile(METRIC_TURNS.map(({ name, metrics, elapsedMs }) => ({ input: { name, metrics, elapsedMs, locale: METRIC_LOCALE }, output: turnMetricsSummary(metrics, elapsedMs, METRIC_LOCALE) }))),
  ...NATIVE_AGENT_VECTORS,
  "subagents/name": () => vectorFile(SUBAGENT_LABELS.map((label) => ({ input: { label }, output: { brief: subagentBrief(label), name: subagentName(label) } }))),
  ...NOTIFICATION_VECTORS,
};
