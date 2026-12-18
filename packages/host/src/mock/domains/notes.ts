import type { Note } from "@minicode/protocol";
import * as demo from "../fixtures/demo/notes";
import * as empty from "../fixtures/empty/notes";
import * as stress from "../fixtures/stress/notes";
import { localWorld } from "../worldDescriptor";
import { noteFixtures } from "../contextFixtures";
import type { MockContext, MockDomain } from "../state";
import { bindBlobToNote, blobMetadata, ingestNoteImagePath, noteImageType, releaseNoteBlobs } from "./blobs";
import { checkLimit } from "../../errors";

// BE context/notes.rs: SOURCE_BLOCK_CHARS, a policy of plan 2026-10-10-ios-redesign D10.
const SOURCE_BLOCK_CHARS = 128;

declare module "../state" {
  interface MockSlices { notes: { notes: Note[]; revision: number } }
}
const fixtures = { demo, empty, stress, agents: demo };
function validId(ctx: MockContext, id: string) {
  if (!/^[A-Za-z0-9_-]+$/.test(id)) ctx.fail("bad_request", undefined, "Invalid note id");
}
// A given scope replaces the stored one and a machine scope is stored as none; an absent scope keeps it.
function scopeOf(given: Note["scope"], kept: Note["scope"]): Pick<Note, "scope"> {
  const scope = given ?? kept;
  return scope?.kind === "project" ? { scope } : {};
}
function changed(ctx: MockContext) {
  const state = ctx.slice("notes");
  state.revision++;
  ctx.publish("notes.revision", () => true, { kind: "event", data: { revision: state.revision }, cursor: String(state.revision) });
}
export const notesDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ notes: { notes: noteFixtures(fixtures[scenario].notes, world), revision: fixtures[scenario].revision.revision } }),
  methods: {
    "notes.list": (ctx, filter) => structuredClone(ctx.slice("notes").notes
      .filter(note => (filter.sourceSessionId == null || note.sourceSessionId === filter.sourceSessionId)
        && (filter.projectId == null || note.scope?.kind !== "project" || note.scope.projectId === filter.projectId))
      .sort((a, b) => b.updatedAt - a.updatedAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))),
    "notes.upsert": (ctx, { note }) => {
      const scope = note.scope;
      if (scope?.kind === "project" && !ctx.slice("projects").some(project => project.id === scope.projectId)) ctx.fail("not_found", "unknown_project", `no project ${scope.projectId} on this machine`);
      validId(ctx, note.id);
      if (note.sourceSessionId && !/^[A-Za-z0-9_-]+$/.test(note.sourceSessionId)) ctx.fail("bad_request", undefined, "Invalid session id");
      if (scope?.kind === "unknown") ctx.fail("bad_request", "unknown_note_scope", "a note's scope is the machine or a project");
      // protocol/context.rs: NoteUpsert limits UTF-8 bytes before newline normalization.
      const actual = new TextEncoder().encode(note.body).length;
      checkLimit("note_body_bytes", 1_000_000, actual);
      const sourceSession = note.sourceSessionId?.trim() || undefined, sourceBlock = note.sourceBlockId ?? undefined;
      if (sourceBlock !== undefined) {
        if (!sourceBlock || !sourceSession) ctx.fail("bad_request", "note_source_incomplete", "a note's source block needs its session and an id");
        checkLimit("note_source_block_chars", SOURCE_BLOCK_CHARS, Array.from(sourceBlock).length);
      }
      const state = ctx.slice("notes"), old = state.notes.find(item => item.id === note.id);
      const taken = !old && sourceSession && sourceBlock !== undefined ? state.notes.find(item => item.sourceSessionId === sourceSession && item.sourceBlockId === sourceBlock) : undefined;
      if (taken) ctx.fail("conflict", "note_source_taken", `note ${taken.id} was already saved from this message`);
      const title = [...note.title.trim()].slice(0, 200).join("").trim() || "Untitled";
      const body = note.body.replace(/\r\n?/g, "\n");
      const base = title.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-/, "").slice(0, 48).replace(/-+$/, "") || "note";
      const freeSlug = () => {
        let slug = base;
        for (let i = 2; state.notes.some(item => item.id !== note.id && item.slug === slug); i++) {
          slug = i <= 1000 ? `${base}-${i}` : `${base}-${ctx.scheduler.now()}`;
          if (i > 1000) break;
        }
        return slug;
      };
      // context/notes.rs: a final title gives a still-untitled note its slug, once.
      const slug = !old || (note.finalizeSlug && /^untitled(?:-\d+)?$/.test(old.slug) && base !== "untitled") ? freeSlug() : old.slug;
      const now = ctx.scheduler.now();
      const saved: Note = {
        id: note.id, slug, title, body, createdAt: old?.createdAt ?? now,
        updatedAt: old && old.title === title && old.body === body ? old.updatedAt : now,
        ...((old ? old.sourceSessionId : sourceSession) ? { sourceSessionId: old ? old.sourceSessionId : sourceSession } : {}),
        ...((old ? old.sourceBlockId : sourceBlock) ? { sourceBlockId: old ? old.sourceBlockId : sourceBlock } : {}),
        ...((note.sourceCwd?.trim() || old?.sourceCwd) ? { sourceCwd: note.sourceCwd?.trim() || old?.sourceCwd } : {}),
        ...scopeOf(scope, old?.scope),
      };
      state.notes = [...state.notes.filter(item => item.id !== note.id), saved];
      changed(ctx);
      return structuredClone(saved);
    },
    "notes.delete": (ctx, { id }) => {
      validId(ctx, id);
      const state = ctx.slice("notes"), deleted = state.notes.some(note => note.id === id);
      state.notes = state.notes.filter(note => note.id !== id);
      if (releaseNoteBlobs(ctx, id) || deleted) changed(ctx);
      return { id, deleted };
    },
    "notes.saveImage": (ctx, { noteId, path, blobId }) => {
      validId(ctx, noteId);
      if ((path != null) === (blobId != null)) ctx.fail("bad_request", undefined, "Supply exactly one of path or blobId");
      const id = path != null ? ingestNoteImagePath(ctx, path) : blobId!;
      const meta = blobMetadata(ctx, id);
      noteImageType(ctx, meta.name, meta.size);
      bindBlobToNote(ctx, id, noteId);
      changed(ctx);
      return { name: meta.name, ref: "blob:" + id };
    },
  },
  topics: {
    "notes.revision": (ctx, _params, sink) => {
      const revision = ctx.slice("notes").revision;
      sink.snapshot({ revision }, String(revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
