import type { HostSession } from "@minicode/protocol";
import { checkLimit } from "../../errors";
import type { MockContext, MockDomain } from "../state";
import { getSession, saveSession } from "../turns";

export function objectiveTexts(ctx: MockContext, texts: readonly string[]): string[] {
  const normalized = texts.map((text) => text.replace(/\r\n?/g, "\n").replace(/^\p{White_Space}+|\p{White_Space}+$/gu, ""));
  if (normalized.some((text) => !text)) ctx.fail("bad_request", "invalid_params", "objective text is empty");
  // Backend sessions/src/command.rs OBJECTIVES_COUNT and OBJECTIVES_CHARS.
  checkLimit("objectives_count", 20, normalized.length);
  checkLimit("objectives_chars", 8000, normalized.reduce((sum, text) => sum + Array.from(text).length, 0));
  return normalized;
}

function editable(ctx: MockContext, sessionId: string): HostSession {
  const session = getSession(ctx, sessionId);
  if (session.session.inboxAsk) ctx.fail("bad_request", "ask_session", "Ask sessions cannot have objectives");
  return session;
}

export const objectivesDomain = {
  createSlice: () => ({}),
  methods: {
    "sessions.addObjective": (ctx, { sessionId, text }, { commandId }) => {
      const session = editable(ctx, sessionId);
      const texts = objectiveTexts(ctx, [...(session.objectives ?? []).map((item) => item.text), text]);
      const now = ctx.scheduler.now();
      session.objectives = [...(session.objectives ?? []), { id: `obj-${commandId}`, text: texts[texts.length - 1], createdAt: now, updatedAt: now }];
      saveSession(ctx, session);
      return { commandId: commandId!, sessionId, revision: session.revision };
    },
    "sessions.updateObjective": (ctx, { sessionId, objectiveId, text }, { commandId }) => {
      const session = editable(ctx, sessionId);
      const objective = session.objectives?.find((item) => item.id === objectiveId);
      if (!objective) return ctx.fail("not_found", "objective_not_found", `Unknown objective ${objectiveId}`);
      const [normalized] = objectiveTexts(ctx, [text]);
      objectiveTexts(ctx, session.objectives!.map((item) => item.id === objectiveId ? normalized : item.text));
      objective.text = normalized;
      objective.updatedAt = ctx.scheduler.now();
      saveSession(ctx, session);
      return { commandId: commandId!, sessionId, revision: session.revision };
    },
    "sessions.removeObjective": (ctx, { sessionId, objectiveId }, { commandId }) => {
      const session = editable(ctx, sessionId);
      if (!session.objectives?.some((item) => item.id === objectiveId)) return ctx.fail("not_found", "objective_not_found", `Unknown objective ${objectiveId}`);
      session.objectives = session.objectives.filter((item) => item.id !== objectiveId);
      if (!session.objectives.length) delete session.objectives;
      saveSession(ctx, session);
      return { commandId: commandId!, sessionId, revision: session.revision };
    },
  },
  topics: {},
} satisfies MockDomain;
