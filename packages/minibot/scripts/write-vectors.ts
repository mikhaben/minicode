import { agentRowStatus, groupTurns, isAgentSteer, harnessTitle, type AgentStatusFields, stoppedBeforeSending, type AgentTurnView, type Turn } from "@minicode/core";
import type { AgentStep, HostSessionSummary, NativeExecutionState, WatchedRow, WatchedSession, WatchedSessions } from "@minicode/protocol";
import type { AgentMessage, Block, HostSession, McpServers, NativeAgent, PermissionsReport, QueuedMessage, Session, SkillList } from "@minicode/protocol";
import { turnActivity, type TurnEntry } from "../src/activity";
import { homeState, keepInMindChars, minibotNameProblem, resolveMachine } from "../src/home";
import { routineScheduleLabel, routineUpsert, withRoutineSchedule, type NewRoutine } from "../src/routines";
import type { AutomationDraft } from "@minicode/core";
import { agentReceipts, queuedAutomation } from "../src/agentReports";
import { accountMenuActions, accountPlaces, accountPrimaryAction, accountUseConfirmation } from "../src/accounts";
import { accountLabelKey, providerLoginsView, saveAccountLabel, type LoginProvider } from "@minicode/core";
import type { AccountPlace, AccountsSnapshot, AccountView, UsageReport } from "@minicode/protocol";
import { queuedMessageCopy } from "../src/copy";
import { agentOptions, effortChoice, effortSetting, pickedAgent, rowModel, sideChatAgent, switchQuestion } from "../src/agentOptions";
import type { AgentModel, HostModelCatalog, Settings } from "@minicode/protocol";
import { archivedSideChats, sessionMascot, sessionTone, subagentPanel, subagentRunView, subagentSummary, type MainFace, type SubagentRow } from "../src/subagents";
import { backgroundCommandRows, backgroundOutput } from "../src/backgroundTasks";
import { conversationStatus, sessionAgentStatus, type AgentStatusView } from "../src/agentStatus";
import { firstUnreadTurn } from "../src/lastRead";
import { connectorRows, connectorsHealthNote, fullDiskAccessGuide, fullDiskAccessUnread, skillRows, skillsCutShort } from "../src/machineTools";
import { canRenameDevice, cpuBars, deviceCountLabel, deviceGroups, machineControls, machineIsland, machineMeters, machineNotice, machineNoticeLine, machineService, machineState, machineUpdatePlan, type LocalServiceInfo } from "../src/machines";
import { BACKGROUND_STOP_STEPS, backgroundStopTrace } from "./background-stop-trace";
import { deviceGlyph, MACHINE_ICON_GLYPHS, machineGlyph, machineIconId } from "../src/machineGlyphs";
import type { DeviceKind } from "@minicode/protocol";
import { canRetryTurn, distinctErrorDetail, retryableTurnId } from "../src/turnErrors";

function vectorFile(cases: { input: unknown; output: unknown }[]): string {
  return `${JSON.stringify(cases, null, 2)}\n`;
}

type IslandRead = Parameters<typeof machineIsland>[0];
const STOPPED = { reason: "stopped", message: "" };
const ISLAND_INPUTS: IslandRead[] = [
  { offline: false, waiting: false },
  { offline: false, waiting: true, local: { running: true } },
  { offline: true, waiting: false },
  { offline: true, waiting: true },
  { offline: false, waiting: false, failure: STOPPED },
  { offline: false, waiting: false, failure: STOPPED, local: { busy: "stopping", running: false } },
  { offline: false, waiting: false, failure: STOPPED, local: { busy: "starting", running: false } },
  { offline: false, waiting: false, failure: STOPPED, local: { busy: "restarting", running: false } },
  { offline: false, waiting: false, failure: STOPPED, local: { busy: "updating", running: false } },
  { offline: false, waiting: false, failure: STOPPED, local: { busy: "", running: false } },
  { offline: false, waiting: false, failure: STOPPED, local: { running: true } },
  { offline: false, waiting: false, failure: STOPPED, local: { error: "launchctl refused", running: false } },
  { offline: false, waiting: false, failure: STOPPED, local: { error: "", running: false } },
  { offline: false, waiting: false, failure: { reason: "not_installed", message: "" } },
  { offline: false, waiting: false, failure: { reason: "not_installed", message: "" }, local: { busy: "installing", running: false } },
  { offline: false, waiting: false, failure: { reason: "start_failed", message: "Exited with code 1 during startup." } },
  { offline: false, waiting: false, failure: { reason: "app_outdated", message: "" } },
  { offline: false, waiting: false, failure: { reason: "app_outdated", message: "" }, local: { error: "boom", running: false } },
  { offline: false, waiting: false, failure: { reason: "revoked", message: "Atlas revoked this device" }, local: { busy: "starting", running: true } },
  { offline: true, waiting: true, failure: { reason: "protocol_mismatch", message: "" } },
];


const HOME: Session = { id: "home", cwd: "/synthetic", title: "Mini", harness: "claude", model: "claude:sonnet-5", modelSettings: {}, runtimeMode: "supervised" };
const host = (blocks: Block[], patch: Partial<HostSession> = {}, session: Partial<Session> = {}): HostSession =>
  ({ app: "minibot", projectId: "p", revision: 1, status: "idle", createdAt: 1, updatedAt: 1, session: { ...HOME, blocks, ...session }, ...patch });
const failed = (id: string, error: string, extra: Partial<Extract<Block, { role: "user" }>> = {}): Block =>
  ({ id, role: "user", text: `Ask ${id}`, turn: { runId: `run-${id}`, state: "failed", error }, startedAt: 10, ...extra });
const ERROR_SESSIONS: { name: string; value: HostSession; ready: boolean }[] = [
  { name: "a failed latest turn", ready: true, value: host([failed("u", "Claude exited with code 1"), { id: "e", role: "system", text: "Claude exited with code 1", notice: "error" }]) },
  { name: "a distinct detail and a start timeout", ready: true, value: host([failed("u", "The harness did not start"), { id: "e", role: "system", text: "Waited 60 s for Claude", notice: "error", startTimedOut: true }]) },
  { name: "an older failure under a newer turn", ready: true, value: host([failed("u", "Boom"), { id: "u2", role: "user", text: "Again", turn: { runId: "r2", state: "settled" } }, { id: "a", role: "assistant", text: "Done." }]) },
  { name: "a failure while the session works", ready: true, value: host([failed("u", "Boom")], {}, { busy: true }) },
  { name: "a failure while the status runs", ready: true, value: host([failed("u", "Boom")], { status: "running" }) },
  { name: "a failure read before the machine answers", ready: false, value: host([failed("u", "Boom")]) },
  { name: "a failed wake", ready: true, value: host([failed("w", "Boom", { text: "", wake: { reason: "background" } })]) },
  { name: "stopped before sending", ready: true, value: host([{ id: "u", role: "user", text: "Hi", turn: { runId: "r", state: "stopped" } }]) },
  { name: "a codex failure without words", ready: true, value: host([failed("u", "", { turnModel: { harness: "codex", id: "gpt-5", name: "GPT-5" } })]) },
  { name: "a harness with no title", ready: true, value: host([failed("u", "Boom")], {}, { harness: "future" as never }) },
  { name: "a settled turn", ready: true, value: host([{ id: "u", role: "user", text: "Hi", turn: { runId: "r", state: "settled" } }, { id: "a", role: "assistant", text: "Hello." }]) },
];

function errorCard(turn: AgentTurnView, retryableId: string | undefined) {
  const notSent = stoppedBeforeSending(turn.user?.turn);
  if (!turn.error && !notSent) return null;
  const detail = turn.error && distinctErrorDetail(turn.error);
  return {
    notSent,
    title: notSent ? "Stopped before sending" : `${harnessTitle(turn.harness)} couldn't finish`,
    message: notSent ? "The model did not receive this message." : turn.error?.message ?? "",
    detail: detail ?? null,
    startTimedOut: !!turn.error?.startTimedOut,
    retry: canRetryTurn(turn, retryableId) ? (notSent ? "Resend" : "Retry") : null,
  };
}

const reply = (id: string, startedAt?: number, durationMs?: number): Block[] =>
  [{ id, role: "user", text: id, turn: { runId: `r-${id}`, state: "settled" }, ...(startedAt === undefined ? {} : { startedAt }), ...(durationMs === undefined ? {} : { durationMs }) }, { id: `${id}-a`, role: "assistant", text: "Reply." }];
const AGENT_MESSAGE = { version: 1, kind: "message" as const, from: "child", to: "home", body: "Can you check?" };
const AGENT_REPORT = { version: 1, kind: "outcome" as const, status: "settled" as const, from: "child", to: "home", body: "Done." };
const UNREAD_CASES: { name: string; blocks: Block[]; seenAt?: number | null }[] = [
  { name: "the first reply finished after the mark", blocks: [...reply("a", 10, 5), ...reply("b", 40, 10), ...reply("c", 60, 10)], seenAt: 30 },
  { name: "a turn counts by when it ended", blocks: reply("a", 10, 50), seenAt: 30 },
  { name: "a running turn seen starting", blocks: [{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" }, startedAt: 10 }], seenAt: 30 },
  { name: "a running turn started after the mark", blocks: [{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" }, startedAt: 40 }], seenAt: 30 },
  { name: "own messages and reports are skipped", blocks: [
    { id: "me", role: "user", text: "Mine", startedAt: 40 },
    { id: "report", role: "user", text: "<minicode/>", agentMessages: [AGENT_REPORT], turn: { runId: "r1", state: "settled" }, startedAt: 41 },
    { id: "asked", role: "user", text: "<minicode/>", agentMessages: [AGENT_MESSAGE], acceptedAt: 42 },
    ...reply("b", 43, 1),
  ], seenAt: 30 },
  { name: "everything was shown", blocks: reply("a", 10, 5), seenAt: 30 },
  { name: "a session never shown", blocks: [...reply("a", 10, 5), ...reply("b", 21, 5)], seenAt: null },
  { name: "a never-shown session with only a message", blocks: [{ id: "me", role: "user", text: "Mine", startedAt: 20 }] },
];

const DISK_REPORTS: { report: PermissionsReport; machine: string }[] = [
  { report: { platform: "darwin", executable: "/Synthetic/Helper Apps/Minicode Host.app/Contents/MacOS/minicode-host", listedAs: "Minicode Host", fullDiskAccess: "off" }, machine: "Synthetic Mac" },
  { report: { platform: "darwin", executable: "/Synthetic/Helper Apps/Minicode Host.app/Contents/MacOS/minicode-host", listedAs: "Minicode Host", fullDiskAccess: "unknown" }, machine: "Synthetic Mac" },
  { report: { platform: "darwin", executable: "/Synthetic/Helper Apps/Minicode Host.app/Contents/MacOS/minicode-host", listedAs: "Minicode Host" }, machine: "Synthetic Mac" },
  { report: { platform: "darwin", executable: "/Synthetic/bin/minicode-host", fullDiskAccess: "off" }, machine: "Studio" },
  { report: { platform: "darwin", executable: "/A.app/Contents/MacOS/x/B.app/Contents/MacOS/host", fullDiskAccess: "off" }, machine: "Studio" },
  { report: { platform: "darwin", executable: "/Synthetic/bin/minicode-host", fullDiskAccess: "on" }, machine: "Studio" },
  { report: { platform: "linux", executable: "/opt/minicode-host" }, machine: "Synthetic Linux" },
];


const tool = (id: string, extra: Partial<Extract<Block, { role: "tool" }>> = {}): Block => ({ id, role: "tool", title: "Bash", kind: "execute", status: "completed", ...extra });
const ACTIVITY_SESSIONS: { name: string; session: Session; nativeAgents?: NativeAgent[] }[] = [
  { name: "settled work between prose", session: { ...HOME, blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "settled" } },
    tool("t1", { title: "Read", kind: "read", preview: { kind: "read", path: "/w/a.ts" } }), { id: "a1", role: "assistant", text: "Read it." },
    tool("t2"), tool("t3", { status: "failed" }), { id: "a2", role: "assistant", text: "Done." },
  ] } },
  { name: "a running turn with trailing work", session: { ...HOME, busy: true, blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } },
    { id: "a1", role: "assistant", text: "Starting." }, tool("t1", { status: "in_progress" }), { id: "r1", role: "reasoning", text: "Hmm", streaming: true },
  ] } },
  { name: "a running turn streaming its reply", session: { ...HOME, busy: true, blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } }, tool("t1"), { id: "a1", role: "assistant", text: "Writing", streaming: true },
  ] } },
  { name: "a running turn waiting on approval", session: { ...HOME, busy: true, blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } }, tool("t1", { approval: { requestId: "q" }, status: "pending" }),
  ] } },
  { name: "background commands split batches", session: { ...HOME, backgroundTasks: ["pnpm dev"], blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "settled" } },
    tool("t1", { title: "Read", kind: "read" }), tool("bg", { title: "pnpm dev", background: true, status: "running" }), tool("t2"),
    tool("nat", { title: "Bash", background: true, status: "running", callId: "call-1" }), tool("helper", { title: "Task", kind: "task", background: true }),
  ] }, nativeAgents: [{ id: "n1", sourceCallIds: ["call-1"], name: "Explore", profile: "read_only", availability: "addressable" } as never] },
  { name: "a steered running turn", session: { ...HOME, busy: true, blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } }, tool("t1"), { id: "s", role: "user", text: "Smaller" }, tool("t2", { status: "in_progress" }),
  ] } },
  { name: "an empty running turn", session: { ...HOME, busy: true, blocks: [{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } }] } },
  { name: "a failed turn", session: { ...HOME, blocks: [{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "failed", error: "x" } }, tool("t1", { status: "failed" })] } },
];

const viewShape = (view: AgentStatusView) => ({ ...view, outcome: view.outcome ?? null, tag: view.tag ?? null });
const entryShape = (entry: TurnEntry) => entry.kind === "part"
  ? { kind: "part", id: entry.part.id }
  : entry.kind === "batch" ? { kind: "batch", batch: entry.batch } : { kind: "background", row: { ...entry.row, view: viewShape(entry.row.view) } };

const STATUS_CASES: { name: string; row: AgentStatusFields; session: Session }[] = [
  { name: "running with a followed turn", row: { status: "running" }, session: ACTIVITY_SESSIONS[1]!.session },
  { name: "running before any turn", row: { status: "running", latestTurn: { runId: "r", state: "running", lastUserInputAt: 1 } }, session: { ...HOME, busy: true, blocks: [] } },
  { name: "a settled feed with a running row", row: { status: "running" }, session: ACTIVITY_SESSIONS[0]!.session },
  { name: "background from the session", row: { backgroundTasks: 1 }, session: { ...HOME, backgroundTasks: ["pnpm dev"], backgroundAgents: 0, blocks: [] } },
  { name: "a compaction is skipped", row: { status: "running" }, session: { ...HOME, busy: true, blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "settled" } }, tool("t1"),
    { id: "c", role: "user", text: "/compact", turn: { runId: "rc", state: "running" }, compaction: { origin: "automatic" } },
  ] } },
  { name: "done", row: { latestTurn: { runId: "r", state: "settled" } }, session: ACTIVITY_SESSIONS[0]!.session },
  { name: "idle", row: {}, session: { ...HOME, blocks: [] } },
];

const hosted = (session: Session, patch: Partial<HostSession> = {}): HostSession => ({ projectId: "p", app: "minibot", revision: 1, status: "idle", createdAt: 0, updatedAt: 0, session, ...patch });
const WAITING: Session = { ...HOME, busy: true, blocks: [
  { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } },
  { id: "ap", role: "approval", text: "Run pnpm check", requestId: "q1" },
] };
const CONVERSATION_CASES: { name: string; row?: AgentStatusFields; value?: HostSession }[] = [
  { name: "a waiting approval reads from the open turn, not the idle row", row: { status: "idle" }, value: hosted(WAITING, { status: "running" }) },
  { name: "a running turn's live step", row: { status: "running" }, value: hosted(ACTIVITY_SESSIONS[1]!.session, { status: "running" }) },
  { name: "a settled feed reads the row's words", row: { latestTurn: { runId: "r", state: "settled" } }, value: hosted(ACTIVITY_SESSIONS[0]!.session) },
  { name: "the open copy's status wins over the row", row: { status: "running" }, value: hosted({ ...HOME, blocks: [] }) },
  { name: "background work after the turn", value: hosted({ ...HOME, backgroundTasks: ["pnpm dev"], blocks: [
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "settled" } },
    tool("bg", { title: "pnpm dev", background: true, status: "in_progress" }),
  ] }) },
  { name: "an archived conversation never reads its turn", row: { status: "running" }, value: hosted(WAITING, { status: "running", archived: true, archivedBy: { kind: "user" } as HostSession["archivedBy"] }) },
  { name: "a held send reads as sending", value: hosted({ ...HOME, sending: [{ id: "s1", method: "send", text: "Hi", until: 10 } as NonNullable<Session["sending"]>[number]], blocks: [] }) },
  { name: "only the row before the feed arrives", row: { status: "running", latestTurn: { runId: "r", state: "running", lastUserInputAt: 1 } } },
  { name: "nothing known", },
];

const background = (id: string, extra: Partial<Extract<Block, { role: "tool" }>> = {}): Block =>
  tool(id, { title: "cat /synthetic/out.json", background: true, status: "in_progress", ...extra });
const RAW = '  {"planted":"one"}\n';
const OUTPUT_BLOCKS: Block[] = [
  background("one", { preview: { kind: "shell", path: "/synthetic/out.json", fileName: "out.json", output: RAW }, detail: RAW }),
  background("two", { detail: '{"planted":"two"}' }),
  background("empty", { preview: { kind: "shell", path: "/synthetic/out.json", output: "" } }),
  background("bare"),
  background("wrapped", { title: "/bin/zsh -lc \"tail -f /synthetic/dev.log\"", detail: "ready" }),
  background("helper", { kind: "agent" }),
  background("native", { callId: "native-call" }),
  tool("foreground", { detail: "done" }),
  { id: "said", role: "assistant", text: "Left it running." },
];
const OUTPUT_NATIVE: NativeAgent[] = [{ id: "n", name: "Native", profile: "read_only", availability: "addressable", sourceCallIds: ["native-call"] }];
const OUTPUT_IDS = ["one", "two", "empty", "bare", "wrapped", "helper", "native", "foreground", "said", "missing"];
const ROW_CASES: { name: string; blocks: Block[]; nativeAgents?: NativeAgent[] }[] = [
  { name: "linked native agents and helpers are not commands", blocks: OUTPUT_BLOCKS, nativeAgents: OUTPUT_NATIVE },
  { name: "without native linkage a linked call still lists", blocks: OUTPUT_BLOCKS },
  { name: "finished and failed commands", blocks: [
    background("done", { status: "completed", detail: "ok" }),
    background("broke", { status: "failed" }),
  ] },
];

const report = (patch: Partial<AgentMessage>): AgentMessage => ({ version: 1, kind: "outcome", status: "settled", from: "child-1", to: "home", body: "The check passed.", ...patch });
const automated = (patch: Partial<AgentMessage>): AgentMessage => ({ version: 1, kind: "task", from: "home", to: "home", body: "Check the build.", automation: { id: "nightly", name: "Nightly build" }, ...patch });
type QueueCase = { name: string; message: QueuedMessage; busy: boolean; queueStatus?: "active" | "paused"; uncertainQueueIds?: string[] };
const queued = (patch: Partial<QueuedMessage>): QueuedMessage => ({ id: "q1", text: "Ship it", ...patch });
const QUEUE_CASES: QueueCase[] = [
  { name: "yours, active", message: queued({}), busy: true, queueStatus: "active" },
  { name: "yours, paused and steered", message: queued({ followUp: "steer" }), busy: false, queueStatus: "paused" },
  { name: "another session's task shows its body", message: queued({ text: '<minicode kind="task" from="child-1">Look again</minicode>', agentMessages: [report({ kind: "task", status: undefined, body: "Look again" })] }), busy: false, queueStatus: "active" },
  { name: "automation, active", message: queued({ agentMessages: [automated({})] }), busy: true, queueStatus: "active" },
  { name: "automation, paused", message: queued({ agentMessages: [automated({})] }), busy: false, queueStatus: "paused" },
  { name: "automation steering a running turn", message: queued({ followUp: "steer", agentMessages: [automated({})] }), busy: true, queueStatus: "paused" },
  { name: "automation steering, delivery uncertain", message: queued({ followUp: "steer", agentMessages: [automated({})] }), busy: true, queueStatus: "active", uncertainQueueIds: ["q1"] },
  { name: "automation steer with nothing running", message: queued({ followUp: "steer", agentMessages: [automated({})] }), busy: false, queueStatus: "paused" },
  { name: "report", message: queued({ agentMessages: [report({})] }), busy: false, queueStatus: "paused" },
];
const TONE_IDS = ["", "child-1", "sample-licenses", "é", "👾-agent"];
const RECEIPT_CASES: { name: string; agentMessages?: AgentMessage[] }[] = [
  { name: "none" },
  { name: "done", agentMessages: [report({})] },
  { name: "failed", agentMessages: [report({ status: "failed", body: "The build broke." })] },
  { name: "stopped by you", agentMessages: [report({ status: "stopped", stoppedBy: { kind: "user" }, body: "" })] },
  { name: "interrupted", agentMessages: [report({ status: "interrupted", body: "partial" })] },
  { name: "answered you", agentMessages: [report({ origin: { kind: "user" }, body: "Here it is." })] },
  { name: "approval", agentMessages: [report({ kind: "attention", status: "approval", body: "Run rm?" })] },
  { name: "question", agentMessages: [report({ kind: "attention", status: "question", body: "Which repo?" })] },
  { name: "unknown status", agentMessages: [report({ status: "later" as AgentMessage["status"] })] },
  { name: "messaged", agentMessages: [report({ kind: "notice", status: undefined, action: "message", origin: { kind: "user" }, body: "Look again" })] },
  { name: "configured", agentMessages: [report({ kind: "notice", status: undefined, action: "configure", change: { kind: "model", from: "a", to: "b" } as AgentMessage["change"], body: "" })] },
  { name: "reset notice", agentMessages: [report({ kind: "notice", status: undefined, action: "reset", body: "" })] },
  { name: "stopped notice", agentMessages: [report({ kind: "notice", status: "stopped", body: "" })] },
  { name: "interim truncated historical", agentMessages: [report({ interim: true, body: "a" }), report({ truncated: true, body: "b" }), report({ historical: true, body: "c" })] },
  { name: "one sender twice", agentMessages: [report({ body: "First." }), report({ kind: "attention", status: "question", body: "Then?" })] },
  { name: "two senders", agentMessages: [report({ from: "child-1" }), report({ from: "child-2", status: "failed", body: "No." })] },
  { name: "automation", agentMessages: [report({ from: "home", automation: { id: "auto-1", name: "Nightly build" }, body: "Built." })] },
  { name: "wide session id", agentMessages: [report({ from: "kid-\u00fc\u{1F600}-9" })] },
  { name: "task is not a report", agentMessages: [report({ kind: "task", status: undefined, body: "Do it" })] },
];
const receiptShape = (receipt: ReturnType<typeof agentReceipts> extends readonly (infer R)[] | undefined ? R : never) => ({
  sessionId: receipt.sessionId, title: receipt.title, mascot: receipt.mascot, view: viewShape(receipt.view), body: receipt.body ?? null, copyText: receipt.copyText,
});

const GIB = 1024 ** 3;
const MACHINE_STATS = [
  { cpu: { model: "M5", cores: 12, usagePercent: 40 }, memory: { usedBytes: 22 * GIB, totalBytes: 24 * GIB }, disk: { usedBytes: 900_000_000_000, totalBytes: 994_610_155_520 }, gpus: [{ name: "Apple M5 Pro", usagePercent: 83 }, { name: "Idle GPU" }] },
  { cpu: { model: "x86", cores: 4, usagePercent: 5 }, memory: { usedBytes: 512, totalBytes: 0 }, gpus: [] },
];
const BUILD = (protocol: number) => ({ protocol });
const SERVICE_INFOS: { info?: LocalServiceInfo; busy?: string; refusal?: string; local: boolean; online: boolean }[] = [
  { local: false, online: true }, { local: false, online: false }, { local: true, online: false },
  { local: true, online: true, busy: "starting", info: { installed: true, state: { state: "stopped" }, candidate: "same" } },
  { local: true, online: false, info: { installed: false, state: { state: "stopped" }, candidate: "same" } },
  { local: true, online: false, info: { installed: true, state: { state: "starting" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: false, info: { installed: true, state: { state: "starting_overdue" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: true, info: { installed: true, state: { state: "running" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: true, info: { installed: true, state: { state: "running" }, candidate: "same", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: true, info: { installed: true, state: { state: "running", detail: "kept" }, candidate: "unordered", detail: "kept", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: true, info: { installed: true, state: { state: "running", detail: "schema_changed: refused" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(2) } },
  { local: true, online: true, info: { installed: true, state: { state: "update_pending", detail: "running work holds the update: 2 sessions" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: true, info: { installed: true, state: { state: "update_pending", detail: "disk full" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: false, info: { installed: true, state: { state: "failed", detail: "exited 5 times" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: false, info: { installed: true, state: { state: "stopped" }, candidate: "newer", installedBuild: BUILD(1), candidateBuild: BUILD(1) } },
  { local: true, online: true, info: { installed: true, state: { state: "running" }, candidate: "older", installedBuild: BUILD(2), candidateBuild: BUILD(1) } },
  { local: true, online: true, refusal: "app_outdated", info: { installed: true, state: { state: "running" }, candidate: "same" } },
];
const RUNNING = [null, { total: 0 }, { total: 3, kinds: { session: 2, terminal: 1 } }, { total: 1, kinds: { mystery: 1 } }];
const DEVICE = (deviceId: string, app: string) => ({ deviceId, name: deviceId, kind: "desktop" as const, app, createdAt: 1, lastSeenAt: 2 });
const GLYPH_ICONS: (string | null)[] = [null, "", "laptop", "home", "game", "atom", "phone", "toaster"];
const GLYPH_KINDS: DeviceKind[] = ["desktop", "mobile", "web", "unknown"];
const DEVICE_LISTS = [[], [DEVICE("phone", "minibot"), DEVICE("mac", "minicode"), DEVICE("this", "minibot"), DEVICE("cli", "other")]];

const PROFILE = { name: "Mini", shape: "round", color: "mint", tone: "warm", keepInMind: "", onboarded: true, updatedAt: 1 } as const;
const PROFILE_HOME = { sessionId: "home-1", projectId: "p-home", cwd: "/Users/synthetic" };
const PROFILES = [{ ...PROFILE, onboarded: false }, { ...PROFILE, onboarded: false, home: PROFILE_HOME }, PROFILE, { ...PROFILE, home: PROFILE_HOME }];
const MACHINE_CHOICES: { chosen: string | null; listed: string[] }[] = [
  { chosen: null, listed: [] }, { chosen: "atlas", listed: [] }, { chosen: null, listed: ["this-mac", "atlas"] },
  { chosen: "atlas", listed: ["this-mac", "atlas"] }, { chosen: "gone", listed: ["this-mac", "atlas"] },
];
const KEEP_IN_MIND_TEXTS = ["", "Plain", "Trailing  \n\t", "  Leading", "👩‍💻 café", "a\u0301"];

const TIME_TRIGGER = { id: "t1", kind: "time", event: "daily", scheduleKind: "daily" as const, minute: 0, time: "08:30", dayOfWeek: 1, repos: [], repo: "", branch: "", actor: "anyone", labels: [], ignoreBots: false, ignoreDrafts: false };
const PR_TRIGGER = { ...TIME_TRIGGER, id: "t2", kind: "github", event: "pull_request_opened", repos: ["acme/app", "acme/app"], repo: "acme/web", branch: " main ", actor: "octo", labels: ["bug", "p1"], ignoreBots: true };
const ROUTINE: AutomationDraft = { id: "morning-brief", name: "Morning brief", prompt: "Summarize my day", harness: "claude", model: "claude:opus", modelSettings: { effort: "high" }, cwd: "/Users/synthetic",
  workspaceMode: "current", worktreeCwd: "", sessionFolderId: "", reuseSession: true, triggerKind: "time", triggerEvent: "daily", scheduleKind: "daily", minute: 0, time: "08:30", dayOfWeek: 1,
  triggers: [TIME_TRIGGER], missedRunGraceMinutes: 720, enabled: true, fallbackModels: [], targetSessionId: "home-1", worktreeBase: "main", title: "Brief", agentMode: "operator", mascot: "owl", creatorSessionId: "agent-session" };
const NEW_ROUTINE: NewRoutine = { home: { sessionId: "home-1", cwd: "/Users/home" }, agent: { harness: "codex", model: "codex:gpt", modelSettings: { effort: "low" } } };
const ROUTINE_DRAFTS: { name: string; draft: AutomationDraft; created?: NewRoutine }[] = [
  { name: "an agent's routine, rescheduled", draft: { ...ROUTINE, scheduleKind: "weekly", time: "18:05", dayOfWeek: 5 } },
  { name: "a custom schedule keeps its triggers", draft: { ...ROUTINE, triggers: [TIME_TRIGGER, PR_TRIGGER] } },
  { name: "a cron trigger is custom", draft: { ...ROUTINE, triggers: [{ ...TIME_TRIGGER, scheduleKind: "cron", cron: "0 9 * * 1" }] } },
  { name: "a new routine sends into the home", draft: { ...ROUTINE, id: "", triggers: [], targetSessionId: undefined, creatorSessionId: undefined }, created: NEW_ROUTINE },
  { name: "a new routine without a home", draft: { ...ROUTINE, id: "", triggers: [] } },
];
const ROUTINE_LABELS: AutomationDraft[] = [
  ROUTINE, { ...ROUTINE, scheduleKind: "hourly", minute: 5 }, { ...ROUTINE, scheduleKind: "weekdays", time: "7:05" }, { ...ROUTINE, scheduleKind: "weekly", dayOfWeek: 0 },
  { ...ROUTINE, scheduleKind: "weekly", dayOfWeek: 9 }, { ...ROUTINE, scheduleKind: "cron", cron: "*/5 * * * *", triggers: [] },
  { ...ROUTINE, triggers: [TIME_TRIGGER, PR_TRIGGER] }, { ...ROUTINE, triggers: [{ ...PR_TRIGGER, kind: "gitlab", event: "pipeline_failed", actor: "anyone", labels: [], ignoreBots: false, ignoreDrafts: true }] },
  { ...ROUTINE, triggers: [{ ...PR_TRIGGER, kind: "unknown" }] },
];
function withIds<T>(run: () => T): T {
  const original = crypto.randomUUID.bind(crypto);
  let next = 0;
  crypto.randomUUID = (() => `new-${++next}`) as typeof crypto.randomUUID;
  try { return run(); } finally { crypto.randomUUID = original; }
}

const MCP_SERVER = { provider: "claude", name: "github", scope: "user", configPath: "/synthetic/.mcp.json", transport: "stdio", enabled: true };
const MCP_SERVERS: McpServers[] = [
  { servers: [
    MCP_SERVER,
    { ...MCP_SERVER, name: "off", enabled: false },
    { ...MCP_SERVER, name: "project-one", scope: "project" },
    { ...MCP_SERVER, name: "local-one", scope: "local" },
    { ...MCP_SERVER, provider: "codex", name: "linear", transport: "http" },
    { ...MCP_SERVER, provider: "gemini", name: "other-cli" },
  ] },
  { checkedAt: 5, servers: [
    MCP_SERVER,
    { ...MCP_SERVER, name: "ok", health: { state: "connected", status: "✓ Connected" } },
    { ...MCP_SERVER, name: "ok-warn", health: { state: "connected", status: "! Connected · tools fetch failed" } },
    { ...MCP_SERVER, name: "auth", health: { state: "needsAuth", status: "⚠ Needs authentication" } },
    { ...MCP_SERVER, name: "fail", health: { state: "failed", status: "✘ Failed to connect — HTTP 404" } },
    { ...MCP_SERVER, name: "wait", health: { state: "pending", status: "⏸ Pending approval (run claude to approve)" } },
    { ...MCP_SERVER, name: "off-here", health: { state: "disabled", status: "⊘ Disabled for this project (re-enable via /mcp)" } },
    { ...MCP_SERVER, name: "unset", health: { state: "notConfigured", status: "Not configured" } },
    { ...MCP_SERVER, name: "odd", health: { state: "unknown", status: "?? something new" } },
    { ...MCP_SERVER, name: "odd-empty", health: { state: "unknown", status: "" } },
  ] },
  { healthError: "claude mcp list timed out", servers: [MCP_SERVER] },
];
const SKILL = { name: "review", description: "Review a change", path: "/synthetic/skills/review/SKILL.md", scope: "user", harnesses: ["claude"] };
const SKILL_LISTS: SkillList[] = [
  { truncated: false, skills: [] },
  { truncated: false, skills: [
    SKILL, { ...SKILL, path: "/synthetic/codex/review/SKILL.md", harnesses: ["codex", "pi"] }, { ...SKILL, name: "Alpha", harnesses: ["pi", "claude"] },
    { ...SKILL, name: "beta", harnesses: ["opencode", "gemini"] }, { ...SKILL, name: "aardvark", scope: "project" }, { ...SKILL, name: "", harnesses: ["claude"] },
  ] },
  { truncated: true, maxSkills: 200, skills: [SKILL] },
  { truncated: true, skills: [SKILL, { ...SKILL, name: "two" }] },
] as SkillList[];

const ACCOUNT = (id: string, placeIds: string[], extra: Partial<AccountView> = {}): AccountView => ({ id, provider: "claude", kind: "oauth", identityKey: `k:${id}`, placeIds, createdAt: 1, pooled: true, status: "ok", ...extra });
const PLACE = (id: string, harness: AccountPlace["harness"], liveSessions: number, login?: AccountPlace["login"], extra: Partial<AccountPlace> = {}): AccountPlace => ({
  id, provider: "claude", path: `/synthetic/.${id}`, native: id === "default", liveSessions, harness, label: id, spawnable: harness !== "pi", ...(login ? { login } : {}), ...extra });
const ACCOUNT_CASES: { provider: LoginProvider; snapshot?: AccountsSnapshot; usage: Record<string, UsageReport>; labels: Record<string, string> }[] = [
  { provider: "claude", labels: { [accountLabelKey("fresh")]: "Fresh" }, snapshot: { manager: { status: "managing" },
    places: [PLACE("default", "claude", 0, { kind: "token", accountId: "tok" }), PLACE("work", "claude", 3, { kind: "oauth", accountId: "work" }), PLACE("full", "claude", 1, { kind: "oauth", accountId: "full" }),
      PLACE("broken", "claude", 0, { kind: "oauth", accountId: "tok" }, { unavailable: { reason: "not_installed", message: "Missing" } }), PLACE("@pi", "pi", 2, { kind: "oauth", accountId: "pi" })],
    accounts: [ACCOUNT("own", ["default"], { identity: { email: "own@x.test" } }), ACCOUNT("hidden", ["broken"]), ACCOUNT("tok", ["default", "broken"], { kind: "token" }),
      ACCOUNT("work", ["work"], { status: "reconnect" }), ACCOUNT("full", ["full"]), ACCOUNT("fresh", [], { parkedAt: 4 }), ACCOUNT("tired", [], { parkedAt: 3 }), ACCOUNT("pi", ["@pi"])] },
    usage: { "claude:full": { windows: [{ kind: "session", label: "session", usedPercent: 100, windowMinutes: 300 }], resets: [] },
      "claude:pool:fresh": { windows: [{ kind: "session", label: "session", usedPercent: 20, windowMinutes: 300 }], resets: [] },
      "claude:pool:tired": { windows: [{ kind: "session", label: "session", usedPercent: 95, windowMinutes: 300 }], resets: [] } } },
  { provider: "opencode", labels: {}, usage: {}, snapshot: { manager: { status: "managing" }, places: [PLACE("oc", "opencode", 1, { kind: "key", accountId: "key1" }, { provider: "opencode" })],
    accounts: [ACCOUNT("key1", ["oc"], { provider: "opencode", kind: "key", keyHint: "a1b2" }), ACCOUNT("key2", [], { provider: "opencode", kind: "key" }), ACCOUNT("ocauth", [], { provider: "opencode", status: "reconnect" })] } },
  { provider: "codex", labels: {}, snapshot: { manager: { status: "managing" }, places: [PLACE("default", "codex", 0, { kind: "oauth", accountId: "cx" }, { provider: "codex" })],
    accounts: [ACCOUNT("cx", ["default"], { provider: "codex" }), ACCOUNT("cx2", [], { provider: "codex" })] },
    usage: { "codex:default": { windows: [{ kind: "session", label: "session", usedPercent: 5, windowMinutes: 300 }], resets: [{ id: "r1", title: "Soon" }] } } },
  { provider: "codex", labels: {}, snapshot: { manager: { status: "managing" }, places: [PLACE("default", "codex", 0, { kind: "oauth", accountId: "cx" }, { provider: "codex" })],
    accounts: [ACCOUNT("cx", ["default"], { provider: "codex" }), ACCOUNT("cx2", [], { provider: "codex" })] },
    usage: { "codex:default": { windows: [], resets: [], identityKey: "k:cx", failure: { reason: "creditsExhausted", message: "Out of workspace credits" } },
      "codex:pool:cx2": { windows: [{ kind: "session", label: "session", usedPercent: 10, windowMinutes: 300 }], resets: [] } } },
];
function eachLogin(run: (view: ReturnType<typeof providerLoginsView>, login: ReturnType<typeof providerLoginsView>["logins"][number], snapshot?: AccountsSnapshot) => unknown): string {
  return vectorFile(ACCOUNT_CASES.map(input => {
    const view = providerLoginsView(input.provider, input.snapshot, input.usage, input.labels);
    return { input, output: view.logins.map(login => ({ id: login.id, value: JSON.parse(JSON.stringify(run(view, login, input.snapshot) ?? null)) })) };
  }));
}
const ACCOUNT_LABELS = [
  { current: {}, loginId: "a", name: "  Work  " }, { current: { "account:a": "Old", "account:b": "Keep" }, loginId: "a", name: "" },
  { current: { "account:a": "Old" }, loginId: "a", name: "\u00a0\t" }, { current: { "account:a": "Old" }, loginId: "a", name: "New" },
];

const SUB_ASK = (id: string, startedAt: number): Block => ({ id, role: "user", text: id, turn: { runId: id, state: "settled" }, startedAt });
const SUB_STEP = (id: string, kind: AgentStep["kind"], text: string, status?: string): AgentStep => ({ id, kind, text, ...(kind === "tool" ? { toolKind: "read", status: status ?? "completed" } : {}) });
const SUB_SPAWN = (id: string, steps: AgentStep[], status = "completed", extra: object = {}): Block => ({
  id, role: "tool", title: `Task: ${id} brief`, kind: "task", status, callId: `call-${id}`, agentRun: { name: `Task: ${id} brief`, model: "claude-haiku-4-5", steps }, ...extra });
const SUB_NATIVE = (id: string, state: NativeExecutionState | undefined, extra: Partial<NativeAgent> = {}): NativeAgent => ({
  id, name: `Run ${id}`, profile: "stop_only", availability: "addressable", sourceCallIds: [`call-${id}`], model: "claude-opus-5-5", effort: "high",
  ...(state ? { execution: { id: `exec-${id}`, state, startedAt: 0 } } : {}), ...extra });
const SUB_HOME = (blocks: Block[], agents: NativeAgent[] = [], running = false, parentSessionId?: string): HostSession => ({
  projectId: "p", app: "minibot", revision: 1, status: running ? "running" : "idle", createdAt: 0, updatedAt: 0,
  session: { id: "home", cwd: "/w", harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: "Mini", busy: running, blocks, nativeAgents: agents, ...(parentSessionId ? { parentSessionId } : {}) } } as HostSession);
const SUB_CHILD = (id: string, createdAt: number, extra: Partial<WatchedRow> = {}, relation: WatchedSession["relation"] = "child"): WatchedSession => ({ sessionId: id, relation, reports: true,
  row: { title: `Child ${id}`, projectId: "p", status: "idle", needsInput: false, createdAt, harness: "codex", modelSettings: { effort: "high" }, latestTurn: { runId: `r-${id}`, state: "settled", startedAt: createdAt, endedAt: createdAt + 10 }, ...extra } as WatchedRow });
const SUB_SUMMARY = (id: string, extra: Partial<HostSessionSummary> = {}): HostSessionSummary => ({ id, projectId: "p", app: "minibot", revision: 1, status: "idle", createdAt: 5, updatedAt: 5, archived: true,
  title: `Chat ${id}`, cwd: "/w", harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", needsInput: false, ...extra } as HostSessionSummary);
type PanelCase = { name: string; home: HostSession; watching?: WatchedSessions; followed: HostSession[]; listed: HostSessionSummary[]; main?: MainFace };
const FOLLOWED: HostSession = { ...SUB_HOME([SUB_ASK("c2-ask", 250), { id: "c2-think", role: "reasoning", text: "Looking at the repos" } as Block], [], true), session: { ...SUB_HOME([], [], true).session, id: "c2", model: "codex:gpt-6", blocks: [SUB_ASK("c2-ask", 250), { id: "c2-think", role: "reasoning", text: "Looking at the repos" } as Block] } } as HostSession;
const PANEL_CASES: PanelCase[] = [
  { name: "every kind of row across two turns", main: { sessionId: "home", shape: "star", color: "#5AC8FF" }, followed: [FOLLOWED],
    home: SUB_HOME([
      SUB_ASK("a1", 100), SUB_SPAWN("t1", [SUB_STEP("t1-1", "tool", "Read MAP.md"), SUB_STEP("t1-2", "message", "All 160 repos are listed.")]),
      SUB_SPAWN("rejected", [SUB_STEP("r-1", "tool", "Read x")], "failed"),
      SUB_ASK("a2", 200), SUB_SPAWN("t2", [SUB_STEP("t2-1", "reasoning", "Thinking about it"), SUB_STEP("t2-2", "tool", "Read README.md", "in_progress")], "in_progress"),
      SUB_SPAWN("n1", [SUB_STEP("n1-1", "tool", "Run git fetch")], "in_progress"), SUB_SPAWN("n2", [SUB_STEP("n2-1", "message", "Done reading.")], "completed", { detail: "  The report.  " }),
      SUB_SPAWN("waiting", [], "pending", { approval: { requestId: "req-1" } }),
    ], [
      SUB_NATIVE("n1", "running", { profile: "running_steer", lastOperation: { operationId: "op1", action: "steer", actor: { kind: "user" }, at: 1, admission: "accepted", reportedBy: "daemon" } }),
      SUB_NATIVE("n2", "settled", { profile: "direct_conversation" }),
      SUB_NATIVE("d1", "running", { sourceCallIds: [], interactions: [{ requestId: "q1", kind: "approval", title: "Run rm", command: "rm -rf build", executionId: "exec-d1" } as NativeAgent["interactions"][number]] }),
      SUB_NATIVE("u1", "running", { sourceCallIds: [], availability: "process_gone", lastOperation: { operationId: "op2", action: "stop", actor: { kind: "user" }, at: 1, admission: "refused", reportedBy: "daemon", reason: "gone" } }),
      SUB_NATIVE("p1", "running", { sourceCallIds: [], lastOperation: { operationId: "op3", action: "stop", actor: { kind: "user" }, at: 1, admission: "requested", reportedBy: "daemon" } }),
      SUB_NATIVE("x1", undefined, { sourceCallIds: [] }),
      SUB_NATIVE("f1", "failed", { sourceCallIds: [], lastOperation: { operationId: "op4", action: "steer", actor: { kind: "user" }, at: 1, admission: "refused", reportedBy: "daemon", reason: "The account is out of credits\nAdd credits to continue" } }),
    ], true),
    watching: { sessions: [SUB_CHILD("c1", 150), SUB_CHILD("c2", 250, { status: "running", latestTurn: { runId: "r-c2", state: "running", startedAt: 250 } }),
      { sessionId: "c3", relation: "child", reports: true, tombstone: { title: "Gone child", createdAt: 120, harness: "claude", deletedAt: 300, deletedBy: { kind: "user" }, affected: 1 } },
      SUB_CHILD("w1", 260, {}, "watch"), SUB_CHILD("c5", 140, { latestTurn: { runId: "r-c5", state: "failed", startedAt: 140, endedAt: 150, error: "Codex exited with code 1\nusage limit reached" } }), SUB_CHILD("c4", 90, { needsInput: true, attention: { kind: "question", title: "Which one?" }, modelSettings: { reasoningEffort: "low" }, title: "codex · Sorted" })] },
    listed: [SUB_SUMMARY("arch", { parentSessionId: "home", createdAt: 210 }), SUB_SUMMARY("side", { updatedAt: 9 }), SUB_SUMMARY("side2", { updatedAt: 12 }), SUB_SUMMARY("live", { archived: false })] },
  { name: "a home that is itself an agent of another session", followed: [], home: SUB_HOME([SUB_ASK("b1", 10), SUB_SPAWN("only", [], "completed")], [], false, "boss"),
    watching: { sessions: [SUB_CHILD("k1", 20)] }, listed: [SUB_SUMMARY("boss", { archived: false })] },
  { name: "nothing yet", followed: [], home: SUB_HOME([]), listed: [] },
];
const panelOf = (input: PanelCase) => subagentPanel(input.home, input.watching, new Map(input.followed.map(session => [session.session.id, session])), input.listed, input.main);
const subRowJson = (row: SubagentRow) => JSON.parse(JSON.stringify({ ...row, ...(row.kind === "agent" ? { fields: undefined } : {}), ...(row.kind === "builtin" ? { run: { ...row.run, native: row.run.native?.id } } : {}) }));
const SESSION_MASCOTS: { sessionId: string; parents: Record<string, string>; main?: MainFace }[] = [
  { sessionId: "home", parents: {}, main: { sessionId: "home", shape: "star", color: "#5AC8FF" } },
  { sessionId: "home", parents: {}, main: { sessionId: "home" } },
  { sessionId: "side", parents: {} },
  { sessionId: "grandchild", parents: { grandchild: "child", child: "home" }, main: { sessionId: "home", shape: "star", color: "#5AC8FF" } },
  ...["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"].map(id => ({ sessionId: `agent-${id}`, parents: { [`agent-${id}`]: "home" }, main: { sessionId: "home", shape: "circle", color: "#3EF0B1" } })),
];

const EFFORT = { id: "effort", label: "Effort", kind: "select", value: "medium", options: [{ value: "low", label: "Low" }, { value: "medium", label: "Medium" }, { value: "high", label: "High" }] };
const MODEL = (harness: string, id: string, settings: object[] = []): AgentModel => ({ id, harness, name: id, settings } as AgentModel);
const CATALOG: HostModelCatalog = { errors: { opencode: "not installed" }, models: {
  claude: [MODEL("claude", "claude:opus", [EFFORT, { id: "thinking", label: "Thinking", kind: "toggle", value: "on", options: [{ value: "on", label: "On" }, { value: "off", label: "Off" }] }]), MODEL("claude", "claude:sonnet", [EFFORT])],
  codex: [MODEL("codex", "codex:gpt", [{ ...EFFORT, id: "reasoningEffort", value: "high" }]), MODEL("codex", "codex:mini")],
  opencode: [MODEL("opencode", "opencode:x", [{ ...EFFORT, id: "agent" }, EFFORT])], pi: [] } } as HostModelCatalog;
const AGENT_SETTINGS = [
  {},
  { "models.defaults": { defaultHarness: "codex", defaultModels: { codex: "codex:mini" }, defaultModelSettings: {}, runtimeMode: "full-access" }, "models.favorites": [{ harness: "claude", model: "claude:opus" }] },
  { "models.lastUsed": { harness: "claude", model: "claude:sonnet", settingsByHarness: { claude: { effort: "high", stray: "x" } }, runtimeMode: "auto" }, "models.pickerHidden": ["codex", "gemini"] },
  { "models.defaults": { defaultHarness: "opencode", defaultModels: {}, defaultModelSettings: { claude: { effort: "nope" } } }, "models.lastUsed": { harness: "pi", settingsByHarness: {}, runtimeMode: "unknown" },
    "models.fallbacks": [{ harness: "codex", model: "codex:gpt" }] },
  { "models.pickerHidden": ["claude", "codex"] },
] as unknown as Settings[];
const PICKS = [
  { settings: 0, row: { harness: "claude", modelSettings: { effort: "low", gone: "1" } }, model: { harness: "claude", id: "claude:sonnet" } },
  { settings: 0, row: { harness: "claude", modelSettings: { effort: "low" } }, model: { harness: "codex", id: "codex:gpt" } },
  { settings: 2, row: { harness: "codex", modelSettings: null }, model: { harness: "claude", id: "claude:sonnet" } },
  { settings: 0, row: { harness: "claude", modelSettings: {} }, model: { harness: "claude", id: "claude:retired" } },
];

export const MINIBOT_VECTORS: Record<string, () => string | Promise<string>> = {
  "minibot-home/name-problem": () => vectorFile(["Mini", "a".repeat(64), "a".repeat(65), "😀".repeat(64), "😀".repeat(65), ` \uFEFF${"😀".repeat(64)}\uFEFF `, "a\u0301".repeat(33)].map(name => ({ input: name, output: minibotNameProblem(name) ?? null }))),
  "minibot-agent-options/options": () => vectorFile(AGENT_SETTINGS.map(settings => { const { harnesses, favorites, fallbacks, choice } = agentOptions(settings, CATALOG);
    return { input: { settings, catalog: CATALOG }, output: JSON.parse(JSON.stringify({ harnesses, favorites, fallbacks, choice })) }; })),
  "minibot-agent-options/picked-agent": () => vectorFile(PICKS.map(pick => ({ input: { settings: AGENT_SETTINGS[pick.settings], catalog: CATALOG, row: pick.row, model: pick.model },
    output: pickedAgent(agentOptions(AGENT_SETTINGS[pick.settings]!, CATALOG), pick.row, pick.model) ?? null }))),
  "minibot-agent-options/row-model": () => vectorFile([{ harness: "claude", model: "claude:opus" }, { harness: "claude", model: "claude:gone" }, { harness: "pi", model: "pi:x" }].map(row => ({ input: { catalog: CATALOG, row },
    output: rowModel(agentOptions({} as Settings, CATALOG), row)?.id ?? null }))),
  "minibot-agent-options/switch-question": () => vectorFile([{ harness: "codex", name: "Mini" }, { harness: "claude" }, { harness: "gemini", name: "" }].map(input => ({ input, output: switchQuestion(input.harness, input.name) }))),
  "minibot-agent-options/side-chat-agent": () => vectorFile([
    { profile: { sideChatAgent: { harness: "codex", model: "codex:gpt", modelSettings: { reasoningEffort: "low" } } }, home: { harness: "claude", model: "claude:opus", modelSettings: { effort: "high" } } },
    { profile: {}, home: { harness: "claude", model: "claude:opus", modelSettings: null } }, { home: { harness: "pi", model: "pi:x", modelSettings: { a: "b" } } },
  ].map(input => ({ input, output: sideChatAgent(input.profile as never, input.home) }))),
  "minibot-agent-options/effort": () => vectorFile(Object.values(CATALOG.models).flat().map(model => ({ input: { model, settings: { effort: "high", reasoningEffort: "unlisted" } }, output: (() => {
    const effort = effortSetting(model); if (!effort) return null;
    const choice = effortChoice(effort, { effort: "high", reasoningEffort: "unlisted" });
    return { id: effort.id, value: choice.value, shown: choice.shown, labels: choice.labels, valueOfHigh: choice.valueOf("High") ?? null, valueOfNone: choice.valueOf("Nope") ?? null };
  })() }))),
  "minibot-subagents/panel": () => vectorFile(PANEL_CASES.map(input => { const panel = panelOf(input);
    return { input, output: { agents: panel.agents.map(subRowJson), builtin: panel.builtin.map(subRowJson), earlier: panel.earlier.map(subRowJson), count: panel.count, children: panel.children.map(row => row.id) } }; })),
  "minibot-subagents/summary": () => vectorFile(PANEL_CASES.map(input => { const panel = panelOf(input);
    return { input, output: [panel.agents, panel.builtin, [...panel.agents, ...panel.builtin, ...panel.earlier]].map(rows => { const summary = subagentSummary(rows);
      return { ...summary, faces: summary.faces.map(row => row.id), lead: summary.lead?.id ?? null }; }) }; })),
  "minibot-subagents/run-view": () => vectorFile(PANEL_CASES.map(input => { const panel = panelOf(input);
    return { input, output: [...panel.builtin, ...panel.earlier].flatMap(row => row.kind === "builtin" ? [{ id: row.id, view: JSON.parse(JSON.stringify(subagentRunView(input.home, row))) }] : []) }; })),
  "minibot-subagents/session-mascot": () => vectorFile(SESSION_MASCOTS.map(input => ({ input, output: sessionMascot(input.sessionId, id => input.parents[id], input.main) ?? null }))),
  "minibot-subagents/archived-side-chats": () => vectorFile(PANEL_CASES.map(input => ({ input: input.listed, output: archivedSideChats(input.listed).map(row => row.id) }))),
  "minibot-accounts/primary-action": () => eachLogin((view, login, snapshot) => [false, true].map(failed => accountPrimaryAction(view, login, failed, snapshot))),
  "minibot-accounts/menu-actions": () => eachLogin((view, login, snapshot) => accountMenuActions(view, login, false, snapshot)),
  "minibot-accounts/places": () => eachLogin((view, login) => accountPlaces(view, login).map(item => ({ id: item.place.id, behindToken: item.behindToken }))),
  "minibot-accounts/use-confirmation": () => eachLogin((view, login) => view.places.map(place => accountUseConfirmation(view, login, place.id))),
  "minibot-accounts/save-label": async () => vectorFile(await Promise.all(ACCOUNT_LABELS.map(async input => {
    let saved: unknown;
    const call = (async (method: string, params: { value?: unknown }) => {
      if (method === "settings.get") return { values: [{ key: "accounts.labels", value: input.current }] };
      saved = params.value;
      return {};
    }) as unknown as Parameters<typeof saveAccountLabel>[0];
    await saveAccountLabel(call, undefined, input.loginId, input.name);
    return { input, output: saved };
  }))),
  "minibot-machine-tools/connector-rows": () => vectorFile(MCP_SERVERS.map(input => ({ input, output: connectorRows(input) }))),
  "minibot-machine-tools/connectors-health-note": () => vectorFile(MCP_SERVERS.map(input => ({ input, output: connectorsHealthNote(input) ?? null }))),
  "minibot-machine-tools/skill-rows": () => vectorFile(SKILL_LISTS.map(input => ({ input, output: skillRows(input) }))),
  "minibot-machine-tools/skills-cut-short": () => vectorFile(SKILL_LISTS.map(input => ({ input, output: skillsCutShort(input) ?? null }))),
  "minibot-background-stops/trace": async () => vectorFile([{ input: { steps: BACKGROUND_STOP_STEPS }, output: await backgroundStopTrace(BACKGROUND_STOP_STEPS) }]),
  "minibot-routines/upsert": () =>
    vectorFile(ROUTINE_DRAFTS.map(input => ({ input, output: JSON.parse(JSON.stringify(withIds(() => routineUpsert(input.draft, input.created)))) }))),
  "minibot-routines/schedule-label": () =>
    vectorFile(ROUTINE_LABELS.map(input => ({ input, output: routineScheduleLabel(input, "24h") }))),
  "minibot-routines/with-schedule": () =>
    vectorFile([ROUTINE, { ...ROUTINE, triggers: [TIME_TRIGGER, PR_TRIGGER] }].map(input => ({ input, output: JSON.parse(JSON.stringify(withRoutineSchedule(input, { scheduleKind: "hourly", minute: 15 }))) }))),
  "minibot-home/state": () =>
    vectorFile(PROFILES.map(input => { const state = homeState(input); return { input, output: { kind: state.kind, home: "home" in state && state.home ? state.home.sessionId : null } }; })),
  "minibot-home/resolve-machine": () =>
    vectorFile(MACHINE_CHOICES.map(input => ({ input, output: resolveMachine(input.chosen, input.listed) }))),
  "minibot-home/keep-in-mind": () =>
    vectorFile(KEEP_IN_MIND_TEXTS.map(input => ({ input, output: keepInMindChars(input) }))),
  "minibot-machines/cpu-bars": () =>
    vectorFile([[], [12, 140, -3], Array.from({ length: 40 }, (_, index) => index * 2.5)].map(values => ({ input: values, output: cpuBars(values.map(value => ({ value, at: 0 }))).map(bar => bar ?? null) }))),
  "minibot-machines/meters": () =>
    vectorFile(MACHINE_STATS.map(input => ({ input, output: machineMeters(input).map(meter => ({ ...meter, percent: meter.percent ?? null })) }))),
  "minibot-machines/service": () =>
    vectorFile(SERVICE_INFOS.map(input => {
      const service = input.local ? machineService(input.info, input.busy) : undefined;
      const notice = machineNotice(service, input.refusal);
      return { input, output: {
        state: machineState(input.local, input.online, service), controls: machineControls(input.local, service),
        notice: notice ?? null, line: notice ? machineNoticeLine(notice, service) : null,
        plans: RUNNING.map(running => { const plan = machineUpdatePlan(service, running); return { ...plan, stops: plan.stops ?? null }; }),
      } };
    })),
  "minibot-machines/devices": () =>
    vectorFile(DEVICE_LISTS.map(input => ({ input, output: {
      groups: deviceGroups(input).map(group => ({ app: group.app, label: group.label, devices: group.devices.map(device => device.deviceId) })),
      count: deviceCountLabel(input.length || undefined),
      renamable: input.map(device => canRenameDevice(false, "this", device)),
    } }))),
  "minibot-machines/glyphs": () =>
    vectorFile([
      { input: { table: true }, output: MACHINE_ICON_GLYPHS },
      ...GLYPH_ICONS.map(icon => ({ input: { icon }, output: { id: machineIconId(icon), glyph: machineGlyph(icon) } })),
      ...GLYPH_KINDS.flatMap(kind => GLYPH_ICONS.map(icon => ({ input: { kind, icon }, output: deviceGlyph(kind, icon) }))),
    ]),
  "minibot-machines/island": () =>
    vectorFile(ISLAND_INPUTS.map((input) => ({ input, output: machineIsland(input) ?? null }))),
  "minibot-turns/turn-errors": () =>
    vectorFile(ERROR_SESSIONS.map(({ name, value, ready }) => {
      const retryableId = retryableTurnId(value, ready);
      const turns = groupTurns(value.session.blocks ?? [], value.session);
      return {
        input: { name, value, ready },
        output: { retryableId: retryableId ?? null, cards: turns.filter((turn): turn is AgentTurnView => turn.kind === "agent").map((turn) => ({ id: turn.id, card: errorCard(turn, retryableId) })) },
      };
    })),
  "minibot-turns/activity": () =>
    vectorFile(ACTIVITY_SESSIONS.map((input) => {
      const turns = groupTurns(input.session.blocks ?? [], input.session).filter((turn): turn is AgentTurnView => turn.kind === "agent");
      return {
        input,
        output: turns.map((turn) => {
          const activity = turnActivity(turn, input.nativeAgents);
          return { id: turn.id, entries: activity.entries.map(entryShape), status: viewShape(activity.status), live: activity.live?.steps ?? null };
        }),
      };
    })),
  "minibot-turns/session-agent-status": () =>
    vectorFile(STATUS_CASES.map((input) => ({ input, output: { row: agentRowStatus(input.row).kind, view: viewShape(sessionAgentStatus(input.row, input.session)) } }))),
  "minibot-turns/conversation-status": () =>
    vectorFile(CONVERSATION_CASES.map((input) => ({ input, output: viewShape(conversationStatus(input.row as HostSessionSummary | undefined, input.value)) }))),
  "minibot-background-tasks/rows": () =>
    vectorFile(ROW_CASES.map((input) => ({
      input,
      output: backgroundCommandRows(input.blocks, input.nativeAgents).map((row) => ({ id: row.id, title: row.title, state: row.state, view: viewShape(row.view) })),
    }))),
  "minibot-turns/background-output": () =>
    vectorFile(OUTPUT_IDS.map((blockId) => {
      const output = backgroundOutput({ projectId: "p", revision: 1, createdAt: 0, updatedAt: 0, status: "idle", session: { ...HOME, blocks: OUTPUT_BLOCKS, nativeAgents: OUTPUT_NATIVE } }, blockId);
      return {
        input: { blocks: OUTPUT_BLOCKS, nativeAgents: OUTPUT_NATIVE, blockId },
        output: output ? { id: output.id, title: output.title, detail: output.detail ?? null, context: output.context, hasOutput: output.hasOutput, output: output.output ?? null } : null,
      };
    })),
  "minibot-turns/agent-receipts": () =>
    vectorFile(RECEIPT_CASES.map((input) => ({ input, output: agentReceipts({ agentMessages: input.agentMessages })?.map(receiptShape) ?? null }))),
  "minibot-turns/queued": () =>
    vectorFile(QUEUE_CASES.map((input) => {
      const session = { busy: input.busy, queueStatus: input.queueStatus, uncertainQueueIds: input.uncertainQueueIds };
      return { input, output: {
        copy: queuedMessageCopy(input.message, input.queueStatus === "paused"),
        automation: queuedAutomation(input.message, session) ?? null,
        steer: isAgentSteer(input.message, input.busy),
        report: !!agentReceipts(input.message),
      } };
    })),
  "minibot-turns/session-tone": () =>
    vectorFile(TONE_IDS.map((input) => ({ input, output: sessionTone(input) }))),
  "minibot-turns/first-unread": () =>
    vectorFile(UNREAD_CASES.map((input) => {
      const turns: readonly Turn[] = groupTurns(input.blocks, { ...HOME, blocks: input.blocks });
      return { input, output: firstUnreadTurn(turns, input.seenAt)?.id ?? null };
    })),
  "minibot-turns/full-disk-access": () =>
    vectorFile(DISK_REPORTS.map((input) => ({ input, output: { guide: fullDiskAccessGuide(input.report, input.machine) ?? null, unread: fullDiskAccessUnread(input.machine, "timed out") } }))),
};
