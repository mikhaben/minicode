import type { SessionNote, SessionNotesView } from "@minicode/protocol";
import type { MockContext, MockDomain } from "../state";
import { checkLimit } from "../../errors";

declare module "../state" {
  interface MockSlices { sessionNotes: Map<string, SessionNote[]> }
}

const TEXT_CHARS = 1000;
const ATTACHMENTS = 20;

function view(ctx: MockContext, sessionId: string): SessionNotesView {
  const notes = ctx.slice("sessionNotes").get(sessionId) ?? [];
  return { sessionId, notes: structuredClone(notes) };
}

function publish(ctx: MockContext, sessionId: string) {
  const data = view(ctx, sessionId);
  ctx.publish("sessionNotes.changed", (params) => params.sessionId === sessionId, { kind: "event", data, cursor: String(ctx.scheduler.now()) });
}

function find(ctx: MockContext, noteId: string): SessionNote {
  for (const notes of ctx.slice("sessionNotes").values()) {
    const note = notes.find((item) => item.id === noteId);
    if (note) return note;
  }
  return ctx.fail("not_found", "session_note_not_found", `no sticky note ${noteId}`);
}

function closed(note: SessionNote) {
  return note.state !== "open";
}

export const sessionNotesDomain = {
  createSlice: () => ({ sessionNotes: new Map<string, SessionNote[]>() }),
  methods: {
    "sessionNotes.list": (ctx, { sessionId }) => view(ctx, sessionId),
    "sessionNotes.respond": (ctx, { noteId, action, text, choices = [], files = [] }) => {
      const note = find(ctx, noteId);
      const typed = text?.trim() || undefined;
      if (typed) checkLimit("session_note_text_chars", TEXT_CHARS, Array.from(typed).length);
      const picks = [...new Set(choices.map((choice) => choice.trim()))];
      if (picks.length && action !== "answer") ctx.fail("bad_request", "session_note_action", "only an answer takes choices");
      const stranger = picks.find((pick) => !(note.choices ?? []).includes(pick));
      if (stranger !== undefined) ctx.fail("bad_request", "session_note_action", `"${stranger}" isn't one of the question's choices`);
      if (picks.length > 1 && !note.multiSelect) ctx.fail("bad_request", "session_note_action", "this question takes one choice");
      checkLimit("attachments", ATTACHMENTS, files.length);
      if (files.length && action === "approve") ctx.fail("bad_request", "session_note_action", "only an answer or a change takes files");
      const words = [...picks, ...(typed ? [typed] : []), ...files.map((file) => file.name)].join("\n") || undefined;
      const state = action === "answer" ? "answered" : action === "approve" ? "approved" : "changed";
      const fits = note.kind === "question" ? action === "answer" && !!words : note.kind === "decision" && (action === "approve" || !!words) && action !== "answer";
      if (!fits) ctx.fail("bad_request", "session_note_action", `a ${note.kind} cannot take ${action}${words ? "" : " without text"}`);
      if (closed(note)) {
        if (note.state === state && (note.response ?? undefined) === words) return structuredClone(note);
        ctx.fail("conflict", "session_note_resolved", `sticky note ${noteId} is already ${note.state}`);
      }
      Object.assign(note, { state, resolvedAt: ctx.scheduler.now(), resolvedBy: "user" }, words ? { response: words } : {});
      publish(ctx, note.sessionId);
      return structuredClone(note);
    },
    "sessionNotes.dismiss": (ctx, { noteId }) => {
      const note = find(ctx, noteId);
      if (note.state === "dismissed") return structuredClone(note);
      if (closed(note)) ctx.fail("conflict", "session_note_resolved", `sticky note ${noteId} is already ${note.state}`);
      Object.assign(note, { state: "dismissed", resolvedAt: ctx.scheduler.now(), resolvedBy: "user" });
      publish(ctx, note.sessionId);
      return structuredClone(note);
    },
  },
  topics: {
    "sessionNotes.changed": (ctx, { sessionId }, sink) => {
      sink.snapshot(view(ctx, sessionId), String(ctx.scheduler.now()));
      return { close() {} };
    },
  },
} satisfies MockDomain;
