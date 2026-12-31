import { describe, expect, it, vi } from "vitest";
import { HostError, type HostDataSource } from "@minicode/host";
import type { SessionNote } from "@minicode/protocol";
import {
  dismissSessionPin,
  pinAlreadyResolved,
  listSessionPins,
  pinAnswer,
  pinnedPillLabel,
  pinnedSummary,
  pinOutcome,
  pinQuestion,
  pinResponse,
  pinWaitsOnUser,
  respondSessionPin,
  sessionPinGroups,
} from "./sessionPins";

function pin(id: string, kind: SessionNote["kind"], state: SessionNote["state"] = "open", extra: Partial<SessionNote> = {}): SessionNote {
  return { id, sessionId: "s1", kind, text: `${kind} ${id}`, state, createdAt: Number(id.replace(/\D/g, "")) || 1, ...extra } as SessionNote;
}

describe("which pin waits on the user", () => {
  it("counts open questions and skips resolved questions", () => {
    expect(pinWaitsOnUser(pin("1", "question"))).toBe(true);
    expect(pinWaitsOnUser(pin("4", "question", "answered"))).toBe(false);
  });
});

describe("pin groups", () => {
  it("leads open pins with those waiting on the user, oldest first, and folds the rest newest first", () => {
    const groups = sessionPinGroups([
      pin("2", "question"),
      pin("3", "question", "answered", { resolvedAt: 10 }),
      pin("4", "question"),
      pin("5", "question", "dismissed", { resolvedAt: 20 }),
    ]);
    expect(groups.open.map((note) => note.id)).toEqual(["2", "4"]);
    expect(groups.resolved.map((note) => note.id)).toEqual(["5", "3"]);
  });
});

describe("pinned summary", () => {
  const tasks = {
    items: [
      { text: "a", status: "completed" as const },
      { text: "b", status: "in_progress" as const },
      { text: "c", status: "cancelled" as const },
      { text: "d", status: "pending" as const },
    ],
  };

  it("is absent with neither a task list nor pins, so the pill hides", () => {
    expect(pinnedSummary(undefined, [])).toBeUndefined();
    expect(pinnedSummary({ items: [] }, [])).toBeUndefined();
  });

  it("counts tasks by state and open, waiting and resolved pins", () => {
    expect(pinnedSummary(tasks, [pin("1", "question"), pin("2", "question"), pin("3", "question", "answered")])).toEqual({
      tasks: { completed: 1, in_progress: 1, cancelled: 1, pending: 1, total: 4 },
      open: 2,
      waiting: 2,
      resolved: 1,
    });
  });

  it("reads the pill's counts for VoiceOver", () => {
    const summary = pinnedSummary(tasks, [pin("1", "question"), pin("2", "question")])!;
    expect(pinnedPillLabel(summary)).toBe("Tasks, 4 total, 1 in progress, 1 done, 1 canceled, 1 to do. Questions, 2 open, 2 waiting for you");
    expect(pinnedPillLabel(pinnedSummary({ items: [{ text: "a", status: "pending" }] }, [pin("1", "question", "dismissed")])!))
      .toBe("Tasks, 1 total, 1 to do. Questions, 1 resolved");
  });
});

describe("pin responses", () => {
  it("answers a question with trimmed text and refuses an empty answer", () => {
    expect(pinResponse(pin("1", "question"), "answer", "  yes ")).toEqual({ noteId: "1", action: "answer", text: "yes" });
    expect(pinResponse(pin("1", "question"), "answer", "   ")).toBeUndefined();
    expect(pinResponse(pin("1", "question"), "answer", undefined, ["CSV", "JSON"])).toEqual({ noteId: "1", action: "answer", choices: ["CSV", "JSON"] });
    expect(pinResponse(pin("1", "question"), "answer", " later ", ["CSV"])).toEqual({ noteId: "1", action: "answer", text: "later", choices: ["CSV"] });
    expect(pinResponse(pin("1", "question"), "answer", "", [])).toBeUndefined();
  });

  it("refuses a response to a resolved question", () => {
    expect(pinResponse(pin("1", "question", "dismissed"), "answer", "x")).toBeUndefined();
  });

  it("words a resolved pin's outcome", () => {
    expect(pinOutcome(pin("1", "question", "answered", { response: "Fall back" }))).toBe("Answered: Fall back");
    expect(pinOutcome(pin("1", "question", "answered", { response: "CSV\nJSON\nLater" }))).toBe("Answered: CSV, JSON, Later");
    expect(pinOutcome(pin("3", "question", "dismissed"))).toBe("Dismissed");
    expect(pinOutcome(pin("3", "question", "resolved"))).toBe("Resolved");
  });
});

describe("pin wire calls", () => {
  it("lists, responds and dismisses through the session pin methods on the given machine", async () => {
    const call = vi.fn(async (method: string) => (method === "sessionNotes.list" ? { notes: [pin("1", "question")] } : null));
    const host = { call } as unknown as Pick<HostDataSource, "call">;
    await expect(listSessionPins(host, "s1", { env: "m1" })).resolves.toEqual([pin("1", "question")]);
    await respondSessionPin(host, { noteId: "1", action: "answer", text: "yes" }, { env: "m1" });
    await dismissSessionPin(host, "1", { env: "m1" });
    expect(call.mock.calls).toEqual([
      ["sessionNotes.list", { sessionId: "s1" }, { env: "m1", signal: undefined }],
      ["sessionNotes.respond", { noteId: "1", action: "answer", text: "yes" }, { env: "m1" }],
      ["sessionNotes.dismiss", { noteId: "1" }, { env: "m1" }],
    ]);
  });
});

describe("a pin the agent resolved first", () => {
  it("is told apart from other refusals by its wire reason", () => {
    const wire = (code: string, reason?: string) => ({ code, message: "x", retryable: false, uncertain: false, ...(reason ? { reason } : {}) });
    expect(pinAlreadyResolved(new HostError("x", { wire: wire("conflict", "session_note_resolved") as never }))).toBe(true);
    expect(pinAlreadyResolved(new HostError("x", { wire: wire("conflict") as never }))).toBe(false);
    expect(pinAlreadyResolved(new HostError("x", { wire: wire("not_found", "session_note_not_found") as never }))).toBe(false);
    expect(pinAlreadyResolved(new Error("x"))).toBe(false);
  });

  it("words a state this client does not know as resolved, and keeps it out of the open pins", () => {
    const odd = pin("9", "unknown", "unknown");
    expect(pinOutcome(odd)).toBe("Resolved");
    expect(sessionPinGroups([odd]).open).toEqual([]);
    expect(pinWaitsOnUser(odd)).toBe(false);
  });
});

describe("a pin answered on a question card", () => {
  const note = pin("1", "question", "open", { choices: ["CSV", "PDF"], multiSelect: true });
  const file = { type: "file" as const, blobId: "blob", name: "notes.txt", mimeType: "text/plain", sizeBytes: 3 };

  it("sends the picked labels, the written words and the files", () => {
    const ids = pinQuestion(note).questions[0].options.map((option) => option.id);
    expect(pinAnswer(note, { kind: "answered", answers: { [note.id]: [ids[1]] }, custom: { [note.id]: " Later " }, files: { [note.id]: [file] } }))
      .toEqual({ noteId: "1", action: "answer", text: "Later", choices: ["PDF"], files: [file] });
    expect(pinAnswer(note, { kind: "answered", answers: { [note.id]: [] }, files: { [note.id]: [file] } }))
      .toEqual({ noteId: "1", action: "answer", files: [file] });
  });

  it("sends nothing for an empty answer or a question that is no longer open", () => {
    expect(pinAnswer(note, { kind: "answered", answers: {} })).toBeUndefined();
    expect(pinAnswer({ ...note, state: "answered" }, { kind: "answered", answers: { [note.id]: ["choice-0"] }, files: { [note.id]: [file] } })).toBeUndefined();
  });
});
