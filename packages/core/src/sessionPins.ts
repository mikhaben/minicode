import { HostError, type HostDataSource } from "@minicode/host";
import type { Attachment, SessionNote } from "@minicode/protocol";
import type { TaskListCounts } from "./taskList";

type Host = Pick<HostDataSource, "call">;

export type PinAction = "answer";
export type PinResponse = { noteId: string; action: PinAction; text?: string; choices?: string[]; files?: Attachment[] };
export type PinGroups = { waiting: SessionNote[]; closed: SessionNote[] };

export const PIN_ANSWER_MAX_CHARS = 1_000;

export function listSessionPins(
  host: Host,
  sessionId: string,
  options: { env?: string; signal?: AbortSignal } = {},
): Promise<SessionNote[]> {
  return host
    .call("sessionNotes.list", { sessionId }, { env: options.env, signal: options.signal })
    .then((result) => result.notes);
}

export async function respondSessionPin(host: Host, response: PinResponse, options: { env?: string } = {}): Promise<void> {
  await host.call("sessionNotes.respond", response, { env: options.env });
}

export async function postponeSessionPin(host: Host, noteId: string, options: { env?: string } = {}): Promise<void> {
  await host.call("sessionNotes.postpone", { noteId }, { env: options.env });
}

export function pinAlreadyResolved(error: unknown): boolean {
  return error instanceof HostError && error.wire?.code === "conflict" && error.wire.reason === "session_note_resolved";
}

export function pinWaitsOnUser(note: Pick<SessionNote, "kind" | "state">): boolean {
  return note.kind === "question" && (note.state === "open" || note.state === "postponed");
}

export function sessionPinGroups(notes: readonly SessionNote[]): PinGroups {
  const later = (note: SessionNote) => Number(note.state === "postponed");
  const waiting = notes
    .filter(pinWaitsOnUser)
    .sort((a, b) => later(a) - later(b) || a.createdAt - b.createdAt);
  const closed = notes
    .filter((note) => note.state === "answered" || note.state === "resolved")
    .sort((a, b) => (b.resolvedAt ?? b.createdAt) - (a.resolvedAt ?? a.createdAt));
  return { waiting, closed };
}

export function taskPillLabel({ in_progress, completed, cancelled, pending, total }: TaskListCounts & { total: number }): string {
  const counted = [
    `${total} total`,
    in_progress ? `${in_progress} in progress` : "",
    completed ? `${completed} done` : "",
    cancelled ? `${cancelled} canceled` : "",
    pending ? `${pending} to do` : "",
  ].filter(Boolean);
  return `Tasks, ${counted.join(", ")}`;
}

export function questionPillLabel(waiting: number, total: number): string {
  return waiting ? `Questions, ${waiting} waiting for you of ${total}` : `Questions, ${total} answered`;
}

export function pinOutcome(note: Pick<SessionNote, "state" | "response">): string {
  const response = note.response?.trim().split("\n").join(", ");
  if (note.state === "resolved") return response ? `Resolved by agent: ${response}` : "Resolved by agent";
  return response || "Answered";
}

export function pinResponse(
  note: Pick<SessionNote, "id" | "kind" | "state">,
  action: PinAction,
  text?: string,
  choices: readonly string[] = [],
  files: readonly Attachment[] = [],
): PinResponse | undefined {
  const trimmed = text?.trim() ?? "";
  if (!pinWaitsOnUser(note) || (!trimmed && !choices.length && !files.length)) return undefined;
  return { noteId: note.id, action, ...(trimmed ? { text: trimmed } : {}), ...(choices.length ? { choices: [...choices] } : {}), ...(files.length ? { files: [...files] } : {}) };
}
