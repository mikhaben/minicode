import type { HostSession, SendingMessage } from "@minicode/protocol";

/**
 * The Undo window a device asks for with each of the user's messages: owner-set device policy
 * (plan D6); the machine holds the message for it (backend D276, capped at 10 s).
 */
export const UNDO_SEND_DELAY_MS = 2500;

/** The messages a session holds in their Undo window, a refused one excepted. */
export function heldSends(session: { sending?: readonly SendingMessage[] | null }): SendingMessage[] {
  return (session.sending ?? []).filter(message => !message.refused);
}

/** The messages the machine refused when their window ended: every device shows each until it is edited or removed. */
export function refusedSends(session: { sending?: readonly SendingMessage[] | null }): SendingMessage[] {
  return (session.sending ?? []).filter(message => !!message.refused);
}

/**
 * Whether a session reads as sending (D276): the machine holds a message of the user's (a list
 * row's `sending`, or a live entry of a full session's), or this device sent one whose hold it
 * hasn't seen yet (`sentHere`).
 */
export function isSending(s: { sending?: boolean | readonly SendingMessage[] | null }, sentHere = false): boolean {
  return sentHere || (Array.isArray(s.sending) ? heldSends({ sending: s.sending }).length > 0 : !!s.sending);
}

/**
 * A full session as the session list's rule reads it: a turn or background work runs, or it is
 * sending (`isSending`). Its header, runner and working line read this, so none of them reads idle
 * between the tap and the turn's end.
 */
export function hostSessionBusy(
  value: Pick<HostSession, "status"> & { session: { busy?: boolean; backgroundTasks?: readonly unknown[] | null; sending?: readonly SendingMessage[] | null } },
  sentHere = false,
): boolean {
  return value.status === "running" || !!value.session.busy || (value.session.backgroundTasks?.length ?? 0) > 0 ||
    isSending(value.session, sentHere);
}
