import { canQueueSend, type ListFailure, type QueuedSendView, type ReadState } from "@minicode/client";
import { agentEnvelope, connectionShown, connectionStatusKind, MACHINE_STATUS_WORD, machineStatusKind, type ConnectionState } from "@minicode/core";
import type { QueuedMessage } from "@minicode/protocol";

/** What a failed conversation feed tells the user. `reason` is the client feed's message: a router or daemon code such as `environment_offline`, or a sentence. */
export function failureCopy(reason: string, machine = "This machine"): { title: string; detail: string; retry: boolean } {
  if (reason === "environment_offline") return { title: `${machine} is offline`, detail: "This conversation loads again when it reconnects.", retry: true };
  if (reason === "forbidden") return { title: "This device can’t open it", detail: `Pair this device with ${machine} again to restore access.`, retry: false };
  if (reason === "not_found") return { title: "Conversation not found", detail: `It may have been deleted on ${machine}.`, retry: false };
  return { title: "Couldn’t load this conversation", detail: /\s/.test(reason) ? reason : `Error code: ${reason}`, retry: true };
}

/** What a machine's failed accounts feed tells the user; `reason` is the feed's end reason. */
export function accountsFailureCopy(reason: string | undefined, machine: string): { title: string; retry: boolean } {
  if (reason === "environment_offline") return { title: `${machine} is offline`, retry: true };
  if (reason === "forbidden") return { title: `This device can’t read accounts on ${machine}. Pair it again to restore access.`, retry: false };
  return { title: reason ? `Couldn’t read accounts on ${machine} (${reason})` : `Couldn’t read accounts on ${machine}`, retry: true };
}

const LIST_NAMES: Readonly<Record<ListFailure["list"], string>> = { projects: "projects", sessions: "chats", pins: "pins" };
const LIST_CAUSES: Readonly<Record<ListFailure["reason"], string>> = {
  not_found: "The machine can’t find them.",
  forbidden: "This device can’t read them. Pair it again to restore access.",
  limit_exceeded: "The machine has more than it sends at once.",
  failed: "The machine hit an error.",
  unknown: "The machine hit an error.",
  shutdown: "The machine’s backend is shutting down.",
  overflow: "This device fell too far behind.",
  gap: "The machine lost its place.",
};
export function listFailureCopy(failure: ListFailure, machine = "this machine"): { title: string; detail: string } {
  return { title: `Couldn’t load ${LIST_NAMES[failure.list]} from ${machine}`, detail: failure.message || LIST_CAUSES[failure.reason] };
}

const READ_ONLY = "Read only";
/** Connection/read-only overlays take precedence over the caller's agent status view. */
export function agentStatusOverlay(read: ReadState<unknown>, machine: ConnectionState, queueable: boolean): { label: string; mark: "run" | "offline" | "idle" } | undefined {
  const kind = connectionStatusKind(machine);
  if (!queueable && kind !== "online" && kind !== "connecting" && kind !== "reconnecting") return { label: READ_ONLY, mark: "offline" };
  if (!queueable && read.kind === "stale" && read.cause === "saved") return { label: READ_ONLY, mark: "idle" };
  if (connectionShown(machine) && (read.kind === "loading" || read.kind === "missing" || (read.kind === "error" && read.previous === undefined))) return { label: MACHINE_STATUS_WORD.connecting, mark: "run" };
  return undefined;
}

export function conversationQueueable(status: Parameters<typeof canQueueSend>[0], conversation: { archived?: boolean | null } | undefined, resyncing = false): boolean {
  return canQueueSend(status, resyncing) && conversation !== undefined && !conversation.archived;
}

/** The desktop's line for a machine connection: the shared word, or a failure's own message. */
export function machineStatusLabel(status: { kind: string; reason?: string; message?: string }): string {
  return (status.kind === "failed" && status.message) || MACHINE_STATUS_WORD[machineStatusKind({ status })];
}

/** A queued message as both apps draw it: the words it sends, without another session's envelope, and the note under them. */
export function queuedMessageCopy(message: QueuedMessage, paused: boolean): { text: string; note: string } {
  return { text: agentEnvelope(message)?.body ?? message.text, note: `Queued${paused ? " · Paused" : ""}${message.followUp === "steer" ? " · Steered" : ""}` };
}

export function queuedSendNote(send: Pick<QueuedSendView, "phase" | "retryable" | "error">): string {
  if (send.phase === "queued") return "Waiting for the machine";
  if (send.phase === "held") return "Not sent · The conversation changed";
  if (send.phase === "uncertain") return send.retryable ? "Outcome unknown. Retry uses the same command." : "Outcome unknown";
  if (send.phase === "refused") return send.error ?? "Not sent";
  return "Sending…";
}
