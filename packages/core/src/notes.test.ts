import { describe, expect, it, test, vi } from "vitest";
import type { HostDataSource } from "@minicode/host";
import type { Note } from "@minicode/protocol";
import {
  deleteNote,
  isNoteImagePath,
  listNotes,
  noteComposerCard,
  noteImageBlobId,
  noteScopeLabel,
  noteSourceMap,
  noteTitle,
  upsertNote,
} from "./notes";

describe("noteTitle", () => {
  it("uses the first heading", () => {
    expect(noteTitle("intro\n# Auth approach\n\nbody")).toBe("Auth approach");
  });

  it("falls back to the first prose line", () => {
    expect(noteTitle("Ship the notes overlay first.")).toBe(
      "Ship the notes overlay first.",
    );
  });

  it("returns Untitled when empty", () => {
    expect(noteTitle("   \n```\ncode\n```\n")).toBe("Untitled");
  });
});

function note(id: string, patch: Partial<Note> = {}): Note {
  return { id, slug: id, title: id, body: "", createdAt: 1, updatedAt: 1, ...patch };
}

describe("noteComposerCard", () => {
  it.each([
    { sourceCwd: undefined, directory: {} },
    { sourceCwd: null, directory: {} },
    { sourceCwd: "", directory: {} },
    { sourceCwd: "/repo", directory: { sourceCwd: "/repo" } },
    { sourceCwd: " ", directory: { sourceCwd: " " } },
  ])("copies only snapshot fields for sourceCwd $sourceCwd", ({ sourceCwd, directory }) => {
    const saved = note("n1", {
      slug: "plan", title: "Plan", body: "One\r\nTwo", sourceCwd,
      sourceSessionId: "session", sourceBlockId: "block", scope: { kind: "project", projectId: "p1" },
    });
    const card: { id: string; slug: string; title: string; body: string; sourceCwd?: string } = noteComposerCard(saved);
    expect(card).toStrictEqual({ id: "n1", slug: "plan", title: "Plan", body: "One\r\nTwo", ...directory });
  });
});

describe("noteSourceMap", () => {
  it("maps each source message block to the note saved from it", () => {
    const map = noteSourceMap([
      note("n1", { sourceSessionId: "s1", sourceBlockId: "b1" }),
      note("n2", { sourceSessionId: "s1" }),
      note("n3", { sourceSessionId: "s2", sourceBlockId: "b9", sourceCwd: null }),
    ]);
    expect([...map]).toEqual([["b1", "n1"], ["b9", "n3"]]);
    expect(map.has("n1")).toBe(false);
  });
});

describe("noteScopeLabel", () => {
  const projects = [{ id: "p1", cwd: "/repo", name: "repo" }];
  it("names the machine, a project or an unknown scope", () => {
    expect(noteScopeLabel(undefined, projects)).toBe("All projects");
    expect(noteScopeLabel({ kind: "machine" }, projects)).toBe("All projects");
    expect(noteScopeLabel({ kind: "project", projectId: "p1" }, projects)).toBe("repo");
    expect(noteScopeLabel({ kind: "project", projectId: "gone" }, projects)).toBe("Unknown project");
    expect(noteScopeLabel({ kind: "unknown" }, projects)).toBe("Unknown scope");
  });
});

describe("note calls", () => {
  it("sends only the filters given, with the route and abort signal", async () => {
    const call = vi.fn(async (method: string) => (method === "notes.list" ? [note("n1")] : method === "notes.upsert" ? note("n2") : {}));
    const host = { call: call as unknown as HostDataSource["call"] };
    const signal = new AbortController().signal;
    expect(await listNotes(host, { env: "atlas", projectId: "p1", signal })).toEqual([note("n1")]);
    await listNotes(host);
    await upsertNote(host, { id: "n2", title: "n2", body: "", sourceSessionId: "s1", sourceBlockId: "b1" }, { env: "atlas" });
    await deleteNote(host, "n2");
    expect(call.mock.calls).toEqual([
      ["notes.list", { projectId: "p1" }, { env: "atlas", signal }],
      ["notes.list", {}, { env: undefined, signal: undefined }],
      ["notes.upsert", { note: { id: "n2", title: "n2", body: "", sourceSessionId: "s1", sourceBlockId: "b1" } }, { env: "atlas" }],
      ["notes.delete", { id: "n2" }, { env: undefined }],
    ]);
  });
});

// Note images (`notes.saveImage` refs). Defects: a workspace path or URL read as a note blob, or the
// prefix left on the blob id.
test("a note image reference names its blob; nothing else does", () => {
  expect(noteImageBlobId("blob:00000000-0000-4000-8000-00000000a11b")).toBe("00000000-0000-4000-8000-00000000a11b");
  for (const other of ["docs/shot.png", "https://example.com/a.png", "blob:not-a-uuid", "blob:00000000-0000-4000-8000-00000000A11B"]) expect(noteImageBlobId(other)).toBeUndefined();
  expect(isNoteImagePath("blob:00000000-0000-4000-8000-00000000a11b")).toBe(true);
});
