/**
 * Claude Code's own "Esc again" hint lives one second (its `escape-again-to-clear`
 * feedback, `timeoutMs: 1000`, Claude Code 2.1.303); the second press must land inside it.
 */
export const ESCAPE_STOP_WINDOW_MS = 1000;

/** The running turn a focused Stop button stops: a run the daemon has not named yet has no `runId`. */
export type EscapeStopTarget = Readonly<{ sessionId: string; runId?: string }>;
export type EscapeStopArm = EscapeStopTarget & Readonly<{ until: number }>;

/** Whether two targets are the same turn: a target without a run id matches any run of its session. */
export function sameEscapeStopTurn(a: EscapeStopTarget, b: EscapeStopTarget): boolean {
  return a.sessionId === b.sessionId && (a.runId === undefined || b.runId === undefined || a.runId === b.runId);
}

/** The first plain Escape on a running turn only arms Stop; a second one for the same turn inside the window stops it. */
export function escapeStopDecision(
  armed: EscapeStopArm | undefined,
  target: EscapeStopTarget,
  now: number,
): "arm" | "stop" {
  return armed && sameEscapeStopTurn(armed, target) && now < armed.until ? "stop" : "arm";
}

/** Escape with no modifier, outside an IME composition (`isComposing`, or WebKit's `keyCode` 229 for the key that ends one). */
export function isPlainEscape(event: { key: string; altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; isComposing?: boolean; keyCode?: number }): boolean {
  return event.key === "Escape" && !event.isComposing && event.keyCode !== 229 &&
    !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
}
