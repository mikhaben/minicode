import type { TerminalEvent, TerminalSnapshot, TerminalTopicParams } from "@minicode/protocol";
import { limitError } from "./errors";
import type { Subscription, SubscriptionHandlers } from "./types";

/** BE 46be31e8 docs/protocol.md: a terminal's unanswered input is bounded by `terminal_write_bytes`. */
export const TERMINAL_OUTBOX_BYTES = 4 * 1024 * 1024;
/** Policy: a unit the shell or a link refused waits one second before its resend, the delay backendPty gives a reconnect before saying so. */
export const TERMINAL_INPUT_RETRY_MS = 1000;

/** Input that left the outbox unapplied: `undelivered` never reached the shell; whether `unknown` did, nobody can tell. */
export type TerminalInputLoss = { fate: "undelivered" | "unknown"; bytes: number };
export type TerminalInputHandlers = SubscriptionHandlers<"terminal"> & { lost(loss: TerminalInputLoss): void };
export type OpenTerminal = (params: TerminalTopicParams, handlers: SubscriptionHandlers<"terminal">) => Subscription;
export interface TerminalInputSubscription {
  close(): void;
  /** Queues one unit until the terminal answers it; throws `terminal_write_bytes` past the outbox bound. */
  write(bytes: Uint8Array): void;
  /** An emulator reply answers the moment, so it is sent only while connected and never resent. */
  reply(bytes: Uint8Array): void;
}
interface Scheduler { setTimeout(fn: () => void, ms: number): unknown; clearTimeout(handle: unknown): void }

type Unit = { seq: number; bytes: Uint8Array };
type Attachment = { subscription?: Subscription; ready: boolean; closed: boolean; generation: number; replaying: number; loss?: TerminalInputLoss; handlers: TerminalInputHandlers; open(): void };
type Outbox = {
  key: string; stream: string; seen: boolean; next: number; applied: number; resentFrom: number;
  units: Unit[]; bytes: number; retry?: unknown; gone: boolean; attachments: Attachment[];
};

/** One outbox per terminal for the life of the app process, so input survives reconnects, remounts and outages (root plan D387). */
export function createTerminalInputs(options: { scheduler?: Scheduler; streamId?: () => string } = {}) {
  const scheduler = options.scheduler ?? { setTimeout: (fn, ms) => setTimeout(fn, ms), clearTimeout: handle => clearTimeout(handle as ReturnType<typeof setTimeout>) };
  const streamId = options.streamId ?? (() => crypto.randomUUID());
  const outboxes = new Map<string, Outbox>();
  const keyOf = (env: string | undefined, terminalId: string) => JSON.stringify([env ?? null, terminalId]);

  function outbox(key: string): Outbox {
    let box = outboxes.get(key);
    if (!box) {
      box = { key, stream: streamId(), seen: false, next: 1, applied: 0, resentFrom: 0, units: [], bytes: 0, gone: false, attachments: [] };
      outboxes.set(key, box);
    }
    return box;
  }
  function acknowledge(box: Outbox, applied: number) {
    if (applied <= box.applied) return;
    box.applied = applied;
    while (box.units.length && box.units[0]!.seq <= applied) box.bytes -= box.units.shift()!.bytes.byteLength;
  }
  function stopRetry(box: Outbox) { scheduler.clearTimeout(box.retry); box.retry = undefined; }
  function target(box: Outbox) { return [...box.attachments].reverse().find(attachment => attachment.ready); }
  function resend(box: Outbox, via = target(box)) {
    stopRetry(box);
    if (!via) return;
    box.resentFrom = box.applied;
    for (const unit of box.units) via.subscription!.input(unit.bytes, { seq: unit.seq });
  }
  function later(box: Outbox) {
    if (box.retry !== undefined) return;
    box.retry = scheduler.setTimeout(() => { box.retry = undefined; resend(box); }, TERMINAL_INPUT_RETRY_MS);
  }
  function takeUnits(box: Outbox): number {
    const bytes = box.bytes;
    box.units = []; box.bytes = 0;
    stopRetry(box);
    return bytes;
  }
  function gone(box: Outbox) {
    if (box.gone) return;
    box.gone = true;
    if (outboxes.get(box.key) === box) outboxes.delete(box.key);
    const bytes = takeUnits(box);
    if (bytes) for (const attachment of [...box.attachments]) attachment.handlers.lost({ fate: "undelivered", bytes });
  }
  function forgotten(box: Outbox) {
    const bytes = takeUnits(box);
    Object.assign(box, { stream: streamId(), seen: false, next: 1, applied: 0, resentFrom: 0 });
    for (const attachment of [...box.attachments]) {
      if (bytes) attachment.loss = { fate: "unknown", bytes };
      attachment.subscription?.close();
      attachment.open();
    }
  }
  function reportLoss(attachment: Attachment) {
    const loss = attachment.loss;
    attachment.loss = undefined;
    if (loss) attachment.handlers.lost(loss);
  }

  function snapshot(box: Outbox, attachment: Attachment, data: TerminalSnapshot, cursor: string) {
    if (data.input?.started && box.seen) { forgotten(box); return; }
    attachment.ready = true;
    attachment.replaying = data.replayBytes ?? 0;
    if (data.input) { box.seen = true; acknowledge(box, data.input.applied); resend(box, attachment); }
    attachment.handlers.snapshot(data, cursor);
    if (!attachment.replaying) reportLoss(attachment);
  }
  function event(box: Outbox, attachment: Attachment, data: TerminalEvent, cursor: string) {
    const { inputAck, inputRefused, ...rest } = data;
    if (inputAck) acknowledge(box, inputAck.applied);
    if (inputRefused && inputAck && inputRefused.code === "not_found") gone(box);
    else if (inputRefused && inputAck && inputRefused.reason === "input_gap" && box.applied > box.resentFrom) resend(box);
    else if (inputRefused) later(box);
    if (Object.values(rest).some(value => value != null)) attachment.handlers.event(rest, cursor);
  }

  return {
    subscribe(env: string | undefined, params: Omit<TerminalTopicParams, "inputStream">, open: OpenTerminal, handlers: TerminalInputHandlers): TerminalInputSubscription {
      const box = outbox(keyOf(env, params.terminalId));
      const attachment: Attachment = {
        ready: false, closed: false, generation: 0, replaying: 0, handlers,
        open() {
          const generation = ++attachment.generation;
          attachment.ready = false;
          const live = () => !attachment.closed && generation === attachment.generation;
          attachment.subscription = open({ ...params, inputStream: box.stream }, {
            snapshot: (data, cursor) => { if (live()) snapshot(box, attachment, data, cursor); },
            event: (data, cursor) => { if (live()) event(box, attachment, data, cursor); },
            replay: bytes => {
              if (!live()) return;
              handlers.replay?.(bytes);
              attachment.replaying -= bytes.byteLength;
              if (attachment.replaying <= 0) reportLoss(attachment);
            },
            output: (offset, bytes) => { if (live()) handlers.output?.(offset, bytes); },
            error: wire => { if (live()) handlers.error?.(wire); },
            end: (reason, cursor) => {
              if (!live()) return;
              attachment.ready = false;
              handlers.end?.(reason, cursor);
              if (reason === "not_found") gone(box);
            },
          });
        },
      };
      box.attachments.push(attachment);
      attachment.open();
      return {
        close() {
          if (attachment.closed) return;
          attachment.closed = true; attachment.ready = false;
          box.attachments.splice(box.attachments.indexOf(attachment), 1);
          attachment.subscription?.close();
        },
        write(bytes) {
          if (box.gone) { handlers.lost({ fate: "undelivered", bytes: bytes.byteLength }); return; }
          const asked = box.bytes + bytes.byteLength;
          if (asked > TERMINAL_OUTBOX_BYTES) throw limitError("terminal_write_bytes", TERMINAL_OUTBOX_BYTES, asked, "Input not sent: the terminal has not confirmed earlier input.");
          const unit = { seq: box.next++, bytes: bytes.slice() };
          box.units.push(unit); box.bytes = asked;
          if (box.retry === undefined) target(box)?.subscription!.input(unit.bytes, { seq: unit.seq });
        },
        reply(bytes) { if (attachment.ready) attachment.subscription!.input(bytes, { reply: true }); },
      };
    },
    /** Drops a killed terminal's outbox; its stream is never used again. */
    forget(env: string | undefined, terminalId: string) {
      const box = outboxes.get(keyOf(env, terminalId));
      if (!box) return;
      stopRetry(box);
      outboxes.delete(box.key);
    },
  };
}
