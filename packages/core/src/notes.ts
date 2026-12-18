import type { HostDataSource } from "@minicode/host";
import type { HostProject, Note, NoteScope, NoteUpsert } from "@minicode/protocol";
import { unwrapMarkdown } from "./previews";

/** Client-side shaping before a note is saved: title length. */
export const NOTE_LIMITS = { titleChars: 200 } as const;

/** First markdown heading, or the first non-empty prose line. */
export function noteTitle(text: string): string {
  const heading = text.match(/^\s{0,3}#{1,6}\s+(.+)$/m);
  if (heading) {
    const title = unwrapMarkdown(heading[1]).slice(0, NOTE_LIMITS.titleChars);
    if (title) return title;
  }
  let inFence = false;
  for (const line of text.split(/\r?\n/)) {
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const trimmed = line.trim();
    if (!trimmed || trimmed === "---") continue;
    const title = unwrapMarkdown(trimmed).slice(0, NOTE_LIMITS.titleChars);
    if (title) return title;
  }
  return "Untitled";
}

/** The composer's note snapshot, excluding persistence metadata and absent source directories. */
export function noteComposerCard(
  note: Readonly<Pick<Note, "id" | "slug" | "title" | "body" | "sourceCwd">>,
): { id: string; slug: string; title: string; body: string; sourceCwd?: string } {
  return {
    id: note.id,
    slug: note.slug,
    title: note.title,
    body: note.body,
    ...(note.sourceCwd ? { sourceCwd: note.sourceCwd } : {}),
  };
}

type Host = Pick<HostDataSource, "call">;

/** Notes, most recently updated first; `projectId` lists machine notes plus that project's. */
export function listNotes(
  host: Host,
  options: { env?: string; sourceSessionId?: string; projectId?: string; signal?: AbortSignal } = {},
): Promise<Note[]> {
  const { env, signal, sourceSessionId, projectId } = options;
  return host.call(
    "notes.list",
    { ...(sourceSessionId ? { sourceSessionId } : {}), ...(projectId ? { projectId } : {}) },
    { env, signal },
  );
}

export function upsertNote(host: Host, note: NoteUpsert, options: { env?: string } = {}): Promise<Note> {
  return host.call("notes.upsert", { note }, { env: options.env });
}

export async function deleteNote(host: Host, id: string, options: { env?: string } = {}): Promise<void> {
  await host.call("notes.delete", { id }, { env: options.env });
}

/** Saved notes by the message block they came from, so a message can show its note. */
export function noteSourceMap(notes: readonly Pick<Note, "id" | "sourceBlockId">[]): Map<string, string> {
  const map = new Map<string, string>();
  for (const note of notes) if (note.sourceBlockId) map.set(note.sourceBlockId, note.id);
  return map;
}

/** "All projects" for a machine note, else the project's name. */
export function noteScopeLabel(scope: NoteScope | null | undefined, projects: readonly HostProject[]): string {
  if (!scope || scope.kind === "machine") return "All projects";
  if (scope.kind === "project") return projects.find((project) => project.id === scope.projectId)?.name ?? "Unknown project";
  return "Unknown scope";
}

const NOTE_IMAGE_REF = /^blob:([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/;
/** The blob a note's image reference names: the `ref` `notes.saveImage` returns, `blob:<uuid>`. */
export function noteImageBlobId(reference: string): string | undefined {
  return NOTE_IMAGE_REF.exec(reference)?.[1];
}
export function isNoteImagePath(value: string): boolean {
  return noteImageBlobId(value) !== undefined;
}
