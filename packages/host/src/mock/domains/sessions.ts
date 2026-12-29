import { isKnownBlock, type Block, type HostSession, type HostSessionSummary, type KnownBlock, type SessionAttention, type SessionSync, type SessionSearchHit, type SessionView } from "@minicode/protocol";
import { cursorRevision, sessionCursor } from "../base64";
import { sessionFixtures } from "../sessionFixtures";
import type { MockContext, MockDomain, TopicSink } from "../state";
import { adoptFixtureTurn, trackUsageResume, turnMethods } from "../turns";
import { refreshWatching } from "./agents";
import { limitError } from "../../errors";
import { nativeMethods } from "../nativeAgents";

const KEPT_REVISIONS = 64;
/** A `session` subscription: its view, and for the chat view the session as it last sent it. */
type SessionSubscriber = { sink: TopicSink<"session">; view: SessionView; sent: HostSession };
declare module "../state" { interface MockSlices { sessions: Map<string, HostSession>; sessionHistory: Map<string, Map<number, HostSession>>; sessionSinks: Map<string, Set<SessionSubscriber>>; sessionListRevisions: Map<string, number> } }
export function advanceSessionList(ctx: MockContext, projectId: string): string {
  const revisions = ctx.slice("sessionListRevisions");
  const revision = (revisions.get(projectId) ?? 0) + 1;
  revisions.set(projectId, revision);
  return `${projectId}:${revision}`;
}
// BE transcript/session.rs: MAX_ATTENTION_TITLE_CHARS, the longest title of a list row's attention.
const MAX_ATTENTION_TITLE_CHARS = 200;
function preview(text: string): string {
  const chars = Array.from(text);
  return chars.length > MAX_ATTENTION_TITLE_CHARS ? `${chars.slice(0, MAX_ATTENTION_TITLE_CHARS - 1).join("")}…` : text;
}
// BE transcript/session.rs session_attention: the first waiting permission request, else the question.
function sessionAttention(session: HostSession["session"], blocks: KnownBlock[]): SessionAttention | undefined {
  let approval: string | undefined;
  for (const block of blocks) {
    if (block.role === "tool" && block.approval && !block.approval.decided) { approval = block.title; break; }
    if (block.role === "approval" && !block.decided) { approval = block.text; break; }
  }
  if (approval !== undefined) return { kind: "approval", title: preview(approval.trim()) };
  const question = session.pendingQuestion;
  if (!question) return undefined;
  const first = question.questions[0];
  const title = [question.title, first?.header, first?.prompt].find((text) => text != null && text.trim());
  return { kind: "question", title: preview((title ?? "").trim()) };
}
const OPEN_TOOL = new Set(["pending", "in_progress", "running"]);
function runningSubagents(value: HostSession, blocks: KnownBlock[]): number {
  const seenNative = new Set<string>();
  const claimedCalls = new Set<string>();
  let count = 0;
  for (const agent of value.session.nativeAgents ?? []) {
    for (const callId of agent.sourceCallIds ?? []) claimedCalls.add(callId);
    if (seenNative.has(agent.id)) continue;
    seenNative.add(agent.id);
    const waiting = (agent.interactions ?? []).some(interaction => interaction.kind === "approval" || interaction.kind === "question");
    const running = agent.availability === "addressable" && !waiting && (agent.execution?.state === "starting" || agent.execution?.state === "running");
    if (running) count++;
  }
  const working = value.status === "running" || !!value.session.backgroundTasks?.length;
  let start = 0;
  blocks.forEach((block, index) => { if (block.role === "user" && !block.draft && block.startedAt != null) start = index; });
  for (let index = 0; index < blocks.length; index++) {
    const block = blocks[index]!;
    if (block.role !== "tool" || (block.approval && !block.approval.decided)) continue;
    if (block.callId && claimedCalls.has(block.callId)) continue;
    const inScope = (working && index >= start) || !!value.session.backgroundTasks?.includes(block.title);
    if (!inScope) continue;
    const kind = block.kind?.trim().toLowerCase() ?? "";
    const delegates = !!block.agentRun || ["agent", "task", "subagent"].includes(kind) ||
      ((kind === "" || kind === "other") && /^(agent|task|subagent)\b/i.test(block.title.trim()));
    if (delegates && (block.streaming || OPEN_TOOL.has(block.status?.toLowerCase() ?? ""))) count++;
  }
  return count;
}
/** BE protocol: the app's own `mascot` attribute, else the agents module's. */
export function sessionMascot(value: Pick<HostSession, "attributes">): string | undefined {
  const own = value.attributes?.["app:minicode"]?.mascot, agents = value.attributes?.["module:agents"]?.mascot;
  return typeof own === "string" ? own : typeof agents === "string" ? agents : undefined;
}
export function sessionSummary(value: HostSession, ctx?: MockContext): HostSessionSummary {
  const { projectId, revision, status, createdAt, updatedAt, archived, archivedAt, archivedBy, runId, seenAt, agentMode, attributes, session } = value;
  const { id, cwd, harness, model, modelSettings, runtimeMode, title, providerSessionId, linkedWorkItem, context, branch, automationId, parentSessionId } = session;
  const knownBlocks = (session.blocks ?? []).filter(isKnownBlock);
  const users = knownBlocks.filter((block) => block.role === "user");
  const attention = sessionAttention(session, knownBlocks);
  const subagents = runningSubagents(value, knownBlocks);
  // BE store.rs `summary`: the leading subagents among the background tasks, absent when none.
  const backgroundAgents = Math.min(session.backgroundAgents ?? 0, session.backgroundTasks?.length ?? 0);
  return { projectId, revision, status, createdAt, updatedAt, archived, archivedAt, ...(archivedBy ? { archivedBy } : {}), runId, seenAt, id, cwd, harness, model, runtimeMode, title, providerSessionId, linkedWorkItem, context, branch, attention,
    ...(ctx?.slice("agents").changes.has(id) ? { lastUserChange: ctx.slice("agents").changes.get(id) } : {}),
    // BE ee3858bf: the session's settings, omitted when it has none.
    ...(Object.keys(modelSettings ?? {}).length ? { modelSettings } : {}),
    ...(automationId ? { automationId } : {}), ...(session.backgroundTasks?.length ? { backgroundTasks: session.backgroundTasks.length } : {}),
    ...(backgroundAgents ? { backgroundAgents } : {}),
    ...(subagents ? { runningSubagents: subagents } : {}),
    ...(agentMode ? { agentMode } : {}), ...(attributes && Object.keys(attributes).length ? { attributes } : {}), ...(parentSessionId ? { parentSessionId } : {}),
    needsInput: !!session.pendingQuestion || knownBlocks.some((block) => (block.role === "approval" && !block.decided) || (block.role === "tool" && !!block.approval && !block.approval.decided)),
    ...(session.sending?.some(item => !item.refused) ? { sending: true } : {}),
    draft: users.some((block) => block.draft === true), latestTurn: users.filter((block) => block.turn).pop()?.turn };
}
export function sessionSync(known: HostSession | undefined, next: HostSession): SessionSync {
  if (!known) return { kind: "snapshot", value: next };
  if (known.revision === next.revision) return { kind: "unchanged", revision: next.revision };
  const prior = new Map((known.session.blocks ?? []).map((block) => [block.id, block]));
  const blocks = next.session.blocks ?? [];
  const oldOrder = (known.session.blocks ?? []).map((block) => block.id);
  const order = blocks.map((block) => block.id);
  return { kind: "delta", base: known.revision, value: { ...next, session: { ...next.session, blocks: undefined } }, blocks: blocks.filter((block) => JSON.stringify(prior.get(block.id)) !== JSON.stringify(block)),
    ...(JSON.stringify(oldOrder) === JSON.stringify(order) ? {} : { blockIds: order }) };
}
/**
 * BE sessions/src/sync.rs `chat_form` (7dbc4352): a tool call without its `detail`, unless it holds
 * an approval, and without its preview's `lines` and `output`; every other block and field as is.
 */
export function chatForm(value: HostSession): HostSession {
  if (!value.session.blocks) return value;
  return { ...value, session: { ...value.session, blocks: value.session.blocks.map((block): Block => {
    if (!isKnownBlock(block) || block.role !== "tool") return block;
    const { detail, preview, ...rest } = block;
    const kept: Partial<typeof block> = block.approval && detail != null ? { detail } : {};
    if (!preview) return { ...rest, ...kept };
    const { lines: _lines, output: _output, ...shown } = preview;
    return { ...rest, ...kept, preview: shown };
  }) } };
}
/** Whether a chat-view subscriber would see a change: anything but `revision` and `updatedAt`. */
function visibleChange(sent: HostSession, next: HostSession): boolean {
  const fields = (value: HostSession) => JSON.stringify({ ...value, revision: 0, updatedAt: 0, session: { ...value.session, blocks: undefined } });
  const before = sent.session.blocks ?? [], after = next.session.blocks ?? [];
  return fields(sent) !== fields(next) || before.length !== after.length || after.some((block, index) => JSON.stringify(block) !== JSON.stringify(before[index]));
}
/**
 * Saves a session and tells its subscribers. A full-view one gets the delta from the previous
 * revision; a chat-view one, like the daemon's (BE topics.rs, 7dbc4352), gets nothing for a save
 * that changes only what its view leaves out, else a delta from what it last received.
 */
export function publishSession(ctx: MockContext, next: HostSession): void {
  const history = ctx.slice("sessionHistory");
  const revisions = history.get(next.session.id) ?? new Map<number, HostSession>();
  const previous = revisions.get(next.revision - 1);
  revisions.set(next.revision, structuredClone(next)); revisions.delete(next.revision - KEPT_REVISIONS); history.set(next.session.id, revisions);
  ctx.slice("sessions").set(next.session.id, next);
  const cursor = sessionCursor(next.session.id, next.revision);
  for (const subscriber of [...ctx.slice("sessionSinks").get(next.session.id) ?? []]) {
    if (subscriber.view === "full") { subscriber.sink.event(sessionSync(previous, next), cursor); continue; }
    const shown = structuredClone(chatForm(next));
    if (!visibleChange(subscriber.sent, shown)) continue;
    subscriber.sink.event(sessionSync(subscriber.sent, shown), cursor);
    subscriber.sent = shown;
  }
  if (!next.session.inboxAsk) ctx.publish("sessions.list", (params) => params.projectId === next.projectId, { kind: "event", data: { kind: "upsert", session: sessionSummary(next, ctx) }, cursor: advanceSessionList(ctx, next.projectId) });
  refreshWatching(ctx);
}
export const sessionsDomain = {
  createSlice: (scenario, workspace, world) => {
    const sessions = sessionFixtures(scenario, world, workspace);
    return { turns: new Map(), turnListeners: new Set(), usageResumes: new Map(), usageLookups: new Map(), usageSpent: new Map(), sessionSinks: new Map(), sessionListRevisions: new Map(), sessions: new Map(sessions.map((session) => [session.session.id, session])), sessionHistory: new Map(sessions.map((session) => [session.session.id, new Map([[session.revision, structuredClone(session)]])])) };
  },
  initialize(ctx) {
    for (const session of ctx.slice("sessions").values()) {
      adoptFixtureTurn(ctx, session);
      if (session.session.usageLimit?.resumeAtReset) trackUsageResume(ctx, session);
    }
  },
  methods: {
    ...turnMethods,
    ...nativeMethods,
    "sessions.search": (ctx, { query, projectId, includeArchived, perSession = false, limit = 80 }) => {
      if (projectId && !ctx.slice("projects").some((project) => project.id === projectId)) ctx.fail("not_found", "project_not_found", `Unknown project ${projectId}`);
      if (limit < 1) ctx.fail("bad_request", "invalid_params", "Search limit must be at least 1");
      if (limit > 80) throw limitError("search_hits", 80, limit, "Too many hits;");
      const needle = query.trim().toLowerCase();
      if (!needle) return { hits: [], truncated: false };
      const words = needle.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
      const sessions = [...ctx.slice("sessions").values()].filter((value) => (!projectId || value.projectId === projectId) && (!value.archived || includeArchived) && !value.session.inboxAsk && (value.session.blocks ?? []).filter(isKnownBlock).some((block) => block.role === "user" && block.text.trim())).sort((a, b) => b.updatedAt - a.updatedAt || a.session.id.localeCompare(b.session.id));
      const titles: SessionSearchHit[] = [], messages: SessionSearchHit[] = [];
      let truncated = sessions.length > 400;
      const slicePreview = (text: string, at: number, len: number) => {
        const encoder = new TextEncoder();
        let start = at, end = at + len, bytes = 0;
        for (const character of Array.from(text.slice(0, at)).reverse()) {
          bytes += encoder.encode(character).length;
          if (bytes > 42) break;
          start -= character.length;
        }
        bytes = 0;
        for (const character of text.slice(end)) {
          bytes += encoder.encode(character).length;
          if (bytes > 42) break;
          end += character.length;
        }
        return `${start ? "…" : ""}${text.slice(start, end)}${end < text.length ? "…" : ""}`;
      };
      for (const value of sessions.slice(0, 400)) {
        const project = ctx.slice("projects").find((item) => item.id === value.projectId)!;
        const base = { sessionId: value.session.id, cwd: project.cwd, harness: value.session.harness, title: value.session.title, updatedAt: value.updatedAt, ...(value.archived ? { archived: true } : {}) };
        const titleLower = value.session.title.toLowerCase();
        const titlePhrase = titleLower.includes(needle);
        const titleAllWords = perSession && words.length > 0 && words.every((word) => titleLower.includes(word));
        if (titlePhrase || titleAllWords) {
          titles.push({ ...base, kind: "conversation", preview: "", ...(perSession ? { matchTier: titlePhrase ? 0 : 3 } : {}) });
        }
        let bestSessionHit: { tier: number; roleRank: number; hit: SessionSearchHit } | undefined;
        let crossBlockHit: { roleRank: number; hit: SessionSearchHit } | undefined;
        const sessionWords = new Set<string>(words.filter((word) => titleLower.includes(word)));
        for (const block of (value.session.blocks ?? []).filter(isKnownBlock)) {
          if (!["user", "assistant", "tool", "tasks", "image"].includes(block.role)) continue;
          const text = ("text" in block ? block.text : block.role === "tool" ? block.title : "").replace(/\s+/g, " ").trim();
          const lower = text.toLowerCase();
          const exactIdx = lower.indexOf(needle);
          if (!perSession) {
            if (exactIdx < 0) continue;
            if (messages.length >= 40) { truncated = true; continue; }
            messages.push({ ...base, kind: "message", blockId: block.id, role: block.role, preview: slicePreview(text, exactIdx, needle.length) });
            continue;
          }
          if (block.role === "tool") continue;
          const roleRank = block.role === "user" ? 0 : 1;
          for (const word of words) if (lower.includes(word)) sessionWords.add(word);
          const matchedAll = words.length > 0 && words.every((word) => lower.includes(word));
          if (exactIdx >= 0 || matchedAll) {
            const tier = exactIdx >= 0 ? 1 : 3;
            const anchorWord = exactIdx >= 0 ? needle : [...words].sort((a, b) => b.length - a.length).find((word) => lower.includes(word)) ?? needle;
            const anchorIdx = exactIdx >= 0 ? exactIdx : Math.max(0, lower.indexOf(anchorWord));
            const candidate: SessionSearchHit = { ...base, kind: "message", blockId: block.id, role: block.role, preview: slicePreview(text, anchorIdx, anchorWord.length), matchTier: tier };
            if (!bestSessionHit || tier < bestSessionHit.tier || (tier === bestSessionHit.tier && roleRank <= bestSessionHit.roleRank)) {
              bestSessionHit = { tier, roleRank, hit: candidate };
            }
          } else if (words.length > 1) {
            const anchorWord = [...words].sort((a, b) => b.length - a.length).find((word) => lower.includes(word));
            if (anchorWord) {
              const candidate: SessionSearchHit = { ...base, kind: "message", blockId: block.id, role: block.role, preview: slicePreview(text, lower.indexOf(anchorWord), anchorWord.length), matchTier: 4 };
              if (!crossBlockHit || roleRank <= crossBlockHit.roleRank) crossBlockHit = { roleRank, hit: candidate };
            }
          }
        }
        if (perSession) {
          if (bestSessionHit) messages.push(bestSessionHit.hit);
          else if (crossBlockHit && words.length > 1 && words.every((word) => sessionWords.has(word))) messages.push(crossBlockHit.hit);
        }
      }
      if (perSession) {
        titles.sort((a, b) => (a.matchTier ?? 9) - (b.matchTier ?? 9) || b.updatedAt - a.updatedAt);
        messages.sort((a, b) => (a.matchTier ?? 9) - (b.matchTier ?? 9) || b.updatedAt - a.updatedAt);
      }
      if (titles.length > 40) { truncated = true; titles.length = 40; }
      if (messages.length > 40) { truncated = true; messages.length = 40; }
      const hits = [...titles, ...messages]; return { hits: hits.slice(0, limit), truncated: truncated || hits.length > limit };
    },
    "sessions.archive": (ctx, { offset = 0, limit }) => {
      if (limit === 0) ctx.fail("bad_request", "invalid_params", "limit must be at least 1, asked for 0");
      if (limit > 500) throw limitError("archive_sessions", 500, limit, "An archive page holds at most 500 sessions.");
      const all = [...ctx.slice("sessions").values()];
      const listed = all.filter(value => value.archived && !value.session.inboxAsk && (!!value.session.sending?.length || (value.session.blocks ?? []).filter(isKnownBlock).some(block => block.role === "user" && block.text.trim())));
      const shown = new Set(listed.map(value => value.session.id));
      const byId = new Map(all.map(value => [value.session.id, value.session]));
      const sessions = listed.filter(value => {
        const seen = new Set([value.session.id]);
        for (let parent = value.session.parentSessionId; parent && !seen.has(parent); parent = byId.get(parent)?.parentSessionId) {
          if (shown.has(parent)) return false;
          seen.add(parent);
        }
        return true;
      }).map(value => sessionSummary(value, ctx)).sort((a, b) => b.updatedAt - a.updatedAt || a.id.localeCompare(b.id));
      return { sessions: sessions.slice(offset, offset + limit), total: sessions.length };
    },
    "sessions.list": (ctx, { projectId }) => {
      if (!ctx.slice("projects").some((project) => project.id === projectId)) ctx.fail("not_found", "project_not_found", `Unknown project ${projectId}`);
      return [...ctx.slice("sessions").values()].filter((session) => session.projectId === projectId && !session.session.inboxAsk && (!!session.session.sending?.length || (session.session.blocks ?? []).filter(isKnownBlock).some((block) => block.role === "user" && block.text.trim()))).map(value => sessionSummary(value, ctx)).sort((a, b) => b.updatedAt - a.updatedAt);
    },
    "sessions.listLinked": (ctx, { workItem }) => [...ctx.slice("sessions").values()].filter((value) => value.session.linkedWorkItem && !value.session.inboxAsk && (!workItem || JSON.stringify(value.session.linkedWorkItem) === JSON.stringify(workItem))).map(value => sessionSummary(value, ctx)),
    "history.claudeShellCommands": (_ctx, { toolIds }) => Object.fromEntries(toolIds.filter((id) => id === "call-shell").map((id) => [id, "pnpm check"])),
  },
  topics: {
    "sessions.list": (ctx, { projectId, acceptUnchanged }, sink, { cursor }) => {
      if (!ctx.slice("projects").some((project) => project.id === projectId)) { sink.end("not_found"); return { close() {} }; }
      const current = `${projectId}:${ctx.slice("sessionListRevisions").get(projectId) ?? 0}`;
      sink.snapshot(acceptUnchanged && cursor === current ? { kind: "unchanged" } : [...ctx.slice("sessions").values()].filter((session) => session.projectId === projectId && !session.session.inboxAsk).map(value => sessionSummary(value, ctx)), current);
      return { close() {} };
    },
    session: (ctx, { sessionId, view = "full" }, sink, { cursor }) => {
      const session = ctx.slice("sessions").get(sessionId);
      // A view the daemon does not know fails to decode: the topic ends `not_found`.
      if (!session || (view !== "full" && view !== "chat")) { sink.end("not_found"); return { close() {} }; }
      const form = view === "chat" ? chatForm : (value: HostSession) => value;
      const revision = cursorRevision(cursor, sessionId);
      const known = revision === undefined ? undefined : ctx.slice("sessionHistory").get(sessionId)?.get(revision);
      sink.snapshot(sessionSync(known && form(known), form(session)), sessionCursor(sessionId, session.revision));
      const subscribers = ctx.slice("sessionSinks").get(sessionId) ?? new Set<SessionSubscriber>();
      const subscriber: SessionSubscriber = { sink, view, sent: structuredClone(form(session)) };
      subscribers.add(subscriber); ctx.slice("sessionSinks").set(sessionId, subscribers);
      return { close() { subscribers.delete(subscriber); if (!subscribers.size) ctx.slice("sessionSinks").delete(sessionId); } };
    },
  },
} satisfies MockDomain;
