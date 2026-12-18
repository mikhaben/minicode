/**
 * A development-only trace of how a chat opens, for tuning on the owner's phone: one log line per
 * phase, `[perf] chat-open <sessionId> <phase> +<ms>`, timed from the open's first mark (the
 * touch-down, else the tap, else the screen), and the same for a message's long-press sheet. Off in
 * release builds (`__DEV__` is false there, so every function returns at once) and under Jest.
 */
const ON = __DEV__ && process.env.NODE_ENV !== 'test';

type Open = { sessionId: string; start: number; commits: number };
let open: Open | undefined;

const elapsed = (start: number) => `+${Math.round(performance.now() - start)}ms`;

function line(text: string) {
  console.log(`[perf] ${text}`);
}

/** A finger on a session row (`touch-down`) or the tap that pushes its chat (`tap`); a tap continues its row's touch. */
export function traceOpenStart(sessionId: string, phase: 'touch-down' | 'tap') {
  if (!ON) return;
  if (phase === 'touch-down' || open?.sessionId !== sessionId) open = { sessionId, start: performance.now(), commits: 0 };
  line(`chat-open ${sessionId} ${phase} ${elapsed(open.start)}`);
}

/** A phase of the open; a chat opened without a row tap (a note, Archived) starts its open here. */
export function traceOpen(sessionId: string, phase: string, detail?: string) {
  if (!ON) return;
  if (open?.sessionId !== sessionId) open = { sessionId, start: performance.now(), commits: 0 };
  line(`chat-open ${sessionId} ${phase} ${elapsed(open.start)}${detail ? ` ${detail}` : ''} commits=${open.commits}`);
}

/** One React commit of the open chat, counted per open. */
export function traceCommit(sessionId: string) {
  if (!ON || open?.sessionId !== sessionId) return;
  open.commits++;
}
