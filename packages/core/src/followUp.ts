import type { FollowUpBehavior, QueuedMessage } from "@minicode/protocol";
import type { HarnessId } from "./labels";

export type FollowUpMethod = "sessions.send" | "sessions.steer" | "sessions.queue" | "sessions.editLastTurn";

/**
 * The method a composer send uses: an edited resend rewrites the last turn; while the
 * session works, `behavior` (the `sessions.followUpBehavior` setting) steers or queues.
 */
export function followUpMethod({ busy, behavior, harness, resendEdited }: {
  busy: boolean;
  behavior: FollowUpBehavior | undefined;
  harness: string | undefined;
  resendEdited?: boolean;
}): FollowUpMethod {
  if (resendEdited) return "sessions.editLastTurn";
  if (!busy) return "sessions.send";
  return behavior === "steer" && canSteer(harness) ? "sessions.steer" : "sessions.queue";
}

export function canSteer(_harness: string | undefined): boolean {
  return true;
}

/** The reason the daemon refuses a command on a queued message it is already handing to the harness. */
export const SESSION_BUSY = "session_busy";

/**
 * Which of the user's queued messages are on their way into the running turn, among `marked`:
 * those a Steer was accepted for or a command was refused `SESSION_BUSY` on. Each stays marked
 * while it is still queued, the turn runs and the queue goes on; a paused queue (a failed or
 * uncertain delivery, or a Stop) or a settled turn gives the row back to the user.
 */
export function steeringQueued(marked: Iterable<string>, queue: { ids: readonly string[]; running: boolean; paused: boolean }): ReadonlySet<string> {
  if (!queue.running || queue.paused) return new Set();
  const queued = new Set(queue.ids);
  return new Set([...marked].filter((id) => queued.has(id)));
}

/** "2 of 3": a queued message's place among every queued message, another session's included. */
export function queuePosition(ids: readonly string[], id: string): string | undefined {
  const at = ids.indexOf(id);
  return at < 0 ? undefined : `${at + 1} of ${ids.length}`;
}

/**
 * What the row of the message being edited reads. The machine sends no held head
 * (`sessions.queue.hold`), so once nothing runs and the edited message is first, the queue waits.
 */
export function queuedEditTag(queue: { ids: readonly string[]; running: boolean; paused: boolean }, id: string): "Editing" | "Queue waits for this edit" {
  return !queue.running && !queue.paused && queue.ids[0] === id ? "Queue waits for this edit" : "Editing";
}

/**
 * The queued message as the machine has it now, when it refused a save or removal because the
 * message changed since the edit began: the refusal (a `WireError`, or what a client kept of one)
 * carries it as `current` (backend D275).
 */
export function changedQueuedMessage(refusal: { reason?: string | null; current?: unknown } | undefined): QueuedMessage | undefined {
  if (refusal?.reason !== "queued_message_changed") return undefined;
  const current = refusal.current as Partial<QueuedMessage> | null | undefined;
  return current && typeof current.id === "string" && typeof current.text === "string" ? current as QueuedMessage : undefined;
}

/** Whether an edit changed a queued message: its trimmed text, or its files, each named by a key. */
export function queuedEditChanged(before: { text: string; files: readonly string[] }, after: { text: string; files: readonly string[] }): boolean {
  return before.text.trim() !== after.text.trim()
    || before.files.length !== after.files.length
    || before.files.some((file, index) => file !== after.files[index]);
}

/**
 * Whether a Steer under way can be forced (`sessions.queue.forceSteer`, backend D274): on Claude
 * and OpenCode a steered message stays queued until the harness takes it at its next step, so
 * the machine can stop the turn and send it first. Codex takes a steer at once, and Pi holds it
 * in its own queue the moment it is steered, so neither leaves anything to force.
 */
export function forceSteerable(harness: HarnessId): boolean {
  return harness === "claude" || harness === "opencode";
}

/**
 * Whether a Steer sent while a turn runs waits as the queue's first message until the harness
 * takes it (backend `steer.rs`: native safe input on Claude and OpenCode, a retained steer on Pi).
 * Codex takes a steer into the turn at once, as a user message. A session whose native input the
 * machine turned off sends its steer as a user message too, which its echo then shows.
 */
export function steerQueues(harness: string): boolean {
  return harness === "claude" || harness === "opencode" || harness === "pi";
}

/**
 * The queued messages a Steer put first for the harness to take (`steerQueues`, backend `steer.rs`
 * queues them with `followUp: "steer"` and starts delivering them): they are on their way however
 * much of the Steer this device remembers, after a restart included.
 */
export function queuedSteers(messages: readonly Pick<QueuedMessage, "id" | "followUp">[], harness: HarnessId): string[] {
  return steerQueues(harness) ? messages.filter((message) => message.followUp === "steer").map((message) => message.id) : [];
}

/**
 * Where a message shows from the moment it is sent until the machine's echo replaces it: in the
 * transcript, or in the queue, first (a Steer that waits for the harness, `steerQueues`) or last
 * (queued behind the running turn). It is where the machine puts the message under the send's
 * command id, so the echo takes its place.
 */
export function sentPlace({ busy, behavior, harness, resendEdited, compacting, switchingHarness }: {
  busy: boolean;
  behavior: FollowUpBehavior | undefined;
  harness: string;
  resendEdited?: boolean;
  compacting?: boolean;
  switchingHarness?: boolean;
}): "transcript" | "queueFirst" | "queueLast" {
  const method = followUpMethod({ busy, behavior, harness, resendEdited });
  if (method === "sessions.queue") return "queueLast";
  return method === "sessions.steer" && (compacting || switchingHarness || steerQueues(harness)) ? "queueFirst" : "transcript";
}

/**
 * A client's hold on the queued message it edits, as far as the machine's answers show it
 * (`sessions.queue.hold`): asked and not answered yet, held, or not held, `elsewhere` when
 * another device holds it. A hold belongs to the connection that took it (`connection`, any value
 * that changes with each connection) and ends with it; `seen` is whether the session showed it as
 * `editingQueuedMessageId` since it was granted.
 */
export type EditHold =
  | { kind: "asking"; connection: unknown }
  | { kind: "held"; connection: unknown; seen: boolean }
  | { kind: "unheld"; elsewhere: boolean };

/**
 * The hold as the client sees it now, on connection `connection` with the session showing
 * `editingId`: one taken on another connection ended with that one, and one the session stopped
 * showing after it showed it ended too (a bridge that dropped, a Force steer). A hold is never
 * inferred from an earlier answer. Unchanged, it is the same object.
 */
export function editHoldNow(hold: EditHold, id: string, now: { connection: unknown; editingId: string | null | undefined }): EditHold {
  if (hold.kind === "unheld") return hold;
  if (hold.connection !== now.connection) return { kind: "unheld", elsewhere: false };
  if (hold.kind === "asking") return hold;
  if (now.editingId === id) return hold.seen ? hold : { ...hold, seen: true };
  return hold.seen ? { kind: "unheld", elsewhere: false } : hold;
}

/** What an edit says about its hold when it has none; a held or asked-for one says nothing. */
export function editHoldNotice(hold: EditHold): string | undefined {
  if (hold.kind !== "unheld") return undefined;
  return hold.elsewhere
    ? "Another device is editing this message."
    : "Not held: the queue can send this message as it was before you save.";
}
