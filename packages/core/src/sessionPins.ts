import { HostError, type HostDataSource } from "@minicode/host";
import type { Attachment, PendingQuestion, QuestionReply, SessionNote } from "@minicode/protocol";
import { taskListCounts, type TaskList, type TaskListCounts } from "./taskList";

type Host = Pick<HostDataSource, "call">;

export type PinAction = "answer";
export type PinResponse = { noteId: string; action: PinAction; text?: string; choices?: string[]; files?: Attachment[] };
export type PinGroups = { open: SessionNote[]; resolved: SessionNote[] };
export type PinnedSummary = { tasks?: TaskListCounts & { total: number }; open: number; waiting: number; resolved: number };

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

export async function dismissSessionPin(host: Host, noteId: string, options: { env?: string } = {}): Promise<void> {
  await host.call("sessionNotes.dismiss", { noteId }, { env: options.env });
}

export function pinAlreadyResolved(error: unknown): boolean {
  return error instanceof HostError && error.wire?.code === "conflict" && error.wire.reason === "session_note_resolved";
}

export function pinWaitsOnUser(note: Pick<SessionNote, "kind" | "state">): boolean {
  return note.state === "open" && note.kind === "question";
}

export function sessionPinGroups(notes: readonly SessionNote[]): PinGroups {
  const open = notes
    .filter(pinWaitsOnUser)
    .sort((a, b) => a.createdAt - b.createdAt);
  const resolved = notes
    .filter((note) => note.state !== "open")
    .sort((a, b) => (b.resolvedAt ?? b.createdAt) - (a.resolvedAt ?? a.createdAt));
  return { open, resolved };
}

export function pinnedSummary(tasks: TaskList | undefined, notes: readonly SessionNote[]): PinnedSummary | undefined {
  const hasTasks = !!tasks && tasks.items.length > 0;
  if (!hasTasks && notes.length === 0) return undefined;
  const open = notes.filter((note) => note.state === "open");
  return {
    ...(hasTasks ? { tasks: { ...taskListCounts(tasks.items), total: tasks.items.length } } : {}),
    open: open.length,
    waiting: open.filter(pinWaitsOnUser).length,
    resolved: notes.length - open.length,
  };
}

export function pinnedPillLabel(summary: PinnedSummary): string {
  const parts: string[] = [];
  if (summary.tasks) {
    const { in_progress, completed, cancelled, pending, total } = summary.tasks;
    const counted = [
      `${total} total`,
      in_progress ? `${in_progress} in progress` : "",
      completed ? `${completed} done` : "",
      cancelled ? `${cancelled} canceled` : "",
      pending ? `${pending} to do` : "",
    ].filter(Boolean);
    parts.push(`Tasks, ${counted.join(", ")}`);
  }
  if (summary.open) {
    parts.push(`Questions, ${summary.open} open${summary.waiting ? `, ${summary.waiting} waiting for you` : ""}`);
  } else if (summary.resolved) {
    parts.push(`Questions, ${summary.resolved} resolved`);
  }
  return parts.join(". ");
}

export function pinOutcome(note: Pick<SessionNote, "state" | "response">): string {
  const response = note.response?.trim();
  switch (note.state) {
    case "answered": return response ? `Answered: ${response.split("\n").join(", ")}` : "Answered";
    case "dismissed": return "Dismissed";
    case "resolved": return response ? `Resolved: ${response}` : "Resolved";
    case "open": return "Open";
    default: return "Resolved";
  }
}

export function resolvedPinsLabel(count: number): string {
  return `${count} resolved`;
}

export function pinResponse(
  note: Pick<SessionNote, "id" | "kind" | "state">,
  action: PinAction,
  text?: string,
  choices: readonly string[] = [],
): PinResponse | undefined {
  if (note.state !== "open") return undefined;
  const trimmed = text?.trim() ?? "";
  if (note.kind !== "question" || (!trimmed && !choices.length)) return undefined;
  return { noteId: note.id, action, ...(trimmed ? { text: trimmed } : {}), ...(choices.length ? { choices: [...choices] } : {}) };
}

const CHOICE_ID = "choice-";

export function pinQuestion(note: SessionNote): PendingQuestion {
  return {
    requestId: `sticky-note:${note.id}`,
    title: "Question",
    questions: [{
      id: note.id,
      header: "Question",
      prompt: note.text,
      multiSelect: note.multiSelect === true,
      allowCustom: true,
      options: (note.choices ?? []).map((label, index) => ({ id: `${CHOICE_ID}${index}`, label })),
    }],
  };
}

export function pinAnswer(note: SessionNote, reply: Extract<QuestionReply, { kind: "answered" }>): PinResponse | undefined {
  const picked = (reply.answers[note.id] ?? []).flatMap((id) => note.choices?.[Number(id.slice(CHOICE_ID.length))] ?? []);
  const files = reply.files?.[note.id] ?? [];
  const response = pinResponse(note, "answer", reply.custom?.[note.id], picked);
  if (!files.length || note.state !== "open") return response;
  return { ...(response ?? { noteId: note.id, action: "answer" }), files };
}
