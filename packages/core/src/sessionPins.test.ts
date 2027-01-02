import { describe, expect, it, vi } from "vitest";
import { HostError, type HostDataSource } from "@minicode/host";
import type { SessionNote } from "@minicode/protocol";
import {
  postponeSessionPin,
  pinAlreadyResolved,
  listSessionPins,
  pinOutcome,
  pinResponse,
  pinWaitsOnUser,
  questionPillLabel,
  respondSessionPin,
  sessionPinGroups,
  taskPillLabel,
} from "./sessionPins";

function pin(id: string, kind: SessionNote["kind"], state: SessionNote["state"] = "open", extra: Partial<SessionNote> = {}): SessionNote {
  return { id, sessionId: "s1", kind, text: `${kind} ${id}`, state, createdAt: Number(id.replace(/\D/g, "")) || 1, ...extra } as SessionNote;
}

describe("which pin waits on the user", () => {
  it("counts open and postponed questions and skips closed ones", () => {
    expect(pinWaitsOnUser(pin("1", "question"))).toBe(true);
    expect(pinWaitsOnUser(pin("2", "question", "postponed"))).toBe(true);
    expect(pinWaitsOnUser(pin("4", "question", "answered"))).toBe(false);
  });
});

describe("pin groups", () => {
  it("leads with new questions, oldest first, then postponed ones, and lists closed ones newest first", () => {
    const groups = sessionPinGroups([
      pin("1", "question", "postponed"),
      pin("2", "question"),
      pin("3", "question", "answered", { resolvedAt: 10 }),
      pin("4", "question"),
      pin("5", "question", "resolved", { resolvedAt: 20 }),
      pin("6", "question", "dismissed", { resolvedAt: 30 }),
    ]);
    expect(groups.waiting.map((note) => note.id)).toEqual(["2", "4", "1"]);
    expect(groups.closed.map((note) => note.id)).toEqual(["5", "3"]);
  });
});

describe("pill labels", () => {
  it("read the counts for VoiceOver", () => {
    expect(taskPillLabel({ completed: 1, in_progress: 1, cancelled: 1, pending: 1, total: 4 }))
      .toBe("Tasks, 4 total, 1 in progress, 1 done, 1 canceled, 1 to do");
    expect(questionPillLabel(2, 5)).toBe("Questions, 2 waiting for you of 5");
    expect(questionPillLabel(0, 3)).toBe("Questions, 3 answered");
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

  it("answers with files alone", () => {
    const file = { blobId: "b1", name: "plan.md", mimeType: "text/markdown", size: 6, kind: "file" as const };
    expect(pinResponse(pin("1", "question"), "answer", " ", [], [file])).toEqual({ noteId: "1", action: "answer", files: [file] });
  });

  it("refuses a response to a resolved question", () => {
    expect(pinResponse(pin("1", "question", "dismissed"), "answer", "x")).toBeUndefined();
  });

  it("answers a postponed question", () => {
    expect(pinResponse(pin("1", "question", "postponed"), "answer", "yes")).toEqual({ noteId: "1", action: "answer", text: "yes" });
  });

  it("words a closed pin's outcome", () => {
    expect(pinOutcome(pin("1", "question", "answered", { response: "CSV\nJSON\nLater" }))).toBe("CSV, JSON, Later");
    expect(pinOutcome(pin("3", "question", "resolved"))).toBe("Resolved by agent");
    expect(pinOutcome(pin("3", "question", "resolved", { response: "Found it" }))).toBe("Resolved by agent: Found it");
  });
});

describe("pin wire calls", () => {
  it("lists, responds and postpones through the session pin methods on the given machine", async () => {
    const call = vi.fn(async (method: string) => (method === "sessionNotes.list" ? { notes: [pin("1", "question")] } : null));
    const host = { call } as unknown as Pick<HostDataSource, "call">;
    await expect(listSessionPins(host, "s1", { env: "m1" })).resolves.toEqual([pin("1", "question")]);
    await respondSessionPin(host, { noteId: "1", action: "answer", text: "yes" }, { env: "m1" });
    await postponeSessionPin(host, "1", { env: "m1" });
    expect(call.mock.calls).toEqual([
      ["sessionNotes.list", { sessionId: "s1" }, { env: "m1", signal: undefined }],
      ["sessionNotes.respond", { noteId: "1", action: "answer", text: "yes" }, { env: "m1" }],
      ["sessionNotes.postpone", { noteId: "1" }, { env: "m1" }],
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

  it("keeps a state this client does not know out of both groups", () => {
    const odd = pin("9", "unknown", "unknown");
    expect(sessionPinGroups([odd])).toEqual({ waiting: [], closed: [] });
    expect(pinWaitsOnUser(odd)).toBe(false);
  });
});
