import type { PendingClientRequest, WireError } from "@minicode/protocol";
import { createClientRequests } from "../src/connector/clientRequests";
import { HostError } from "../src/errors";
import { createTerminalInputs } from "../src/terminalInput";
import { PairingError, parsePairingLink } from "../src/pairing/link";
import type { InputFrame, SubscriptionHandlers } from "../src/types";

type Effect =
  | { run: { requestId: string; kind: string; params: unknown; refused?: WireError } }
  | { respond: { requestId: string; result?: unknown; error?: WireError } };

export type ClientRequestStep =
  | { do: "handle"; kind: string }
  | { do: "unhandle"; kind: string }
  | { do: "update"; requests: PendingClientRequest[] }
  | { do: "now"; at: number }
  | { do: "handled"; requestId: string; result?: unknown; error?: WireError }
  | { do: "responded"; requestId: string; error?: WireError }
  | { do: "drop" }
  | { do: "open" };

type Deferred = { resolve(value: unknown): void; reject(error: unknown): void };

function deferred(): { promise: Promise<unknown>; settle: Deferred } {
  let settle!: Deferred;
  const promise = new Promise<unknown>((resolve, reject) => { settle = { resolve, reject }; });
  return { promise, settle };
}

async function settled() {
  for (let round = 0; round < 20; round++) await Promise.resolve();
}

export async function runClientRequestTrace(steps: ClientRequestStep[]): Promise<Effect[][]> {
  const realNow = Date.now;
  let now = 0;
  Date.now = () => now;
  try {
    let generation = 0;
    let open = true;
    let queue: (() => void)[] = [];
    let effects: Effect[] = [];
    const handlers = new Map<string, Deferred>();
    const calls = new Map<string, Deferred>();
    const unhandles = new Map<string, () => void>();
    const requests = createClientRequests({
      call: ((_method: string, params: { requestId: string; result?: unknown; error?: WireError }) => {
        effects.push({ respond: params });
        const { promise, settle } = deferred();
        calls.set(params.requestId, settle);
        return promise;
      }) as never,
      generation: () => generation,
      isOpen: () => open,
      origin: () => ({ environmentId: "env", name: "env" }),
      schedule: (fn) => { queue.push(fn); return fn; },
      cancel: (handle) => { queue = queue.filter((fn) => fn !== handle); },
    });
    const flush = async () => {
      for (let round = 0; round < 10; round++) {
        await settled();
        const ready = queue;
        queue = [];
        for (const fn of ready) fn();
        await settled();
      }
    };
    const out: Effect[][] = [];
    for (const step of steps) {
      effects = [];
      switch (step.do) {
        case "handle":
          unhandles.set(step.kind, requests.onClientRequest(step.kind as never, (params, context) => {
            effects.push({ run: { requestId: context.requestId, kind: step.kind, params, ...(context.refused ? { refused: context.refused } : {}) } });
            const { promise, settle } = deferred();
            handlers.set(context.requestId, settle);
            return promise as never;
          }));
          break;
        case "unhandle": unhandles.get(step.kind)?.(); break;
        case "update": requests.update({ requests: step.requests }); break;
        case "now": now = step.at; break;
        case "handled": {
          const settle = handlers.get(step.requestId);
          if (step.error) settle?.reject(new HostError(step.error.message, { wire: step.error }));
          else settle?.resolve(step.result);
          break;
        }
        case "responded": {
          const settle = calls.get(step.requestId);
          if (step.error) settle?.reject(new HostError(step.error.message, { wire: step.error }));
          else settle?.resolve({});
          break;
        }
        case "drop": generation++; open = false; requests.dropped(); break;
        case "open": open = true; break;
      }
      await flush();
      out.push(effects);
    }
    return out;
  } finally {
    Date.now = realNow;
  }
}

function vectorFile(cases: { input: unknown; output: unknown }[]): string {
  return `${JSON.stringify(cases, null, 2)}\n`;
}

const wire = (code: WireError["code"], message: string, reason?: string): WireError =>
  ({ code, message, retryable: false, uncertain: false, ...(reason ? { reason } : {}) });

const PREFLIGHT = (requestId: string, expiresAt = 10_000): PendingClientRequest =>
  ({ requestId, kind: "editorPreflight", params: { paths: [`/w/${requestId}`] }, expiresAt });

const CLIENT_REQUEST_TRACES: ClientRequestStep[][] = [
  [
    { do: "now", at: 1_000 },
    { do: "handle", kind: "editorPreflight" },
    { do: "update", requests: [PREFLIGHT("r1"), PREFLIGHT("r2")] },
    { do: "handled", requestId: "r1", result: { blockers: [] } },
    { do: "responded", requestId: "r1" },
    { do: "update", requests: [PREFLIGHT("r2")] },
    { do: "handled", requestId: "r2", error: wire("internal", "save failed") },
    { do: "responded", requestId: "r2" },
    { do: "update", requests: [] },
  ],
  [
    { do: "now", at: 5_000 },
    { do: "handle", kind: "editorPreflight" },
    { do: "update", requests: [PREFLIGHT("old", 5_000), PREFLIGHT("live", 9_000)] },
    { do: "now", at: 9_500 },
    { do: "update", requests: [PREFLIGHT("old", 5_000), PREFLIGHT("live", 9_000), PREFLIGHT("late", 9_400)] },
  ],
  [
    { do: "now", at: 1_000 },
    { do: "update", requests: [PREFLIGHT("r1")] },
    { do: "handle", kind: "editorPreflight" },
    { do: "handled", requestId: "r1", result: { blockers: "wrong" } },
    { do: "responded", requestId: "r1", error: wire("bad_request", "result does not fit", "invalid_result") },
    { do: "handled", requestId: "r1", result: { blockers: [] } },
    { do: "responded", requestId: "r1", error: wire("not_found", "answered", "unknown_request") },
    { do: "update", requests: [PREFLIGHT("r1")] },
  ],
  [
    { do: "now", at: 1_000 },
    { do: "handle", kind: "editorPreflight" },
    { do: "update", requests: [PREFLIGHT("r1")] },
    { do: "drop" },
    { do: "handled", requestId: "r1", result: { blockers: [] } },
    { do: "open" },
    { do: "update", requests: [PREFLIGHT("r1")] },
    { do: "handled", requestId: "r1", result: { blockers: [] } },
    { do: "drop" },
    { do: "responded", requestId: "r1" },
    { do: "open" },
    { do: "update", requests: [PREFLIGHT("r1")] },
  ],
  [
    { do: "now", at: 1_000 },
    { do: "handle", kind: "editorPreflight" },
    { do: "update", requests: [PREFLIGHT("r1")] },
    { do: "update", requests: [] },
    { do: "handled", requestId: "r1", result: { blockers: [] } },
    { do: "update", requests: [PREFLIGHT("r1")] },
    { do: "unhandle", kind: "editorPreflight" },
    { do: "update", requests: [PREFLIGHT("r1"), PREFLIGHT("r2")] },
    { do: "handle", kind: "ssh.prompt" },
    { do: "update", requests: [PREFLIGHT("r1"), { requestId: "p1", kind: "ssh.prompt", params: { prompt: "yes?" }, expiresAt: 10_000 }] },
  ],
];


export type TerminalInputStep =
  | { do: "subscribe"; id: string; terminal: string; env?: string }
  | { do: "write"; id: string; text?: string; size?: number }
  | { do: "reply"; id: string; text: string }
  | { do: "close"; id: string }
  | { do: "forget"; terminal: string; env?: string }
  | { do: "snapshot"; id: string; generation?: number; applied?: number; started?: boolean; replayBytes?: number }
  | { do: "event"; id: string; generation?: number; ack?: { seq: number; applied: number }; refused?: WireError; exit?: { code: number | null; signal: number | null } }
  | { do: "replay"; id: string; text: string }
  | { do: "end"; id: string; reason: string }
  | { do: "tick"; ms: number };

const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
const SHOWN_TEXT_BYTES = 64;
const shown = (bytes: Uint8Array) => bytes.byteLength > SHOWN_TEXT_BYTES ? { bytes: bytes.byteLength } : { text: text(bytes) };

export function runTerminalInputTrace(steps: TerminalInputStep[]): unknown[][] {
  let now = 0;
  let timers: { at: number; fn: () => void; handle: number }[] = [];
  let handles = 0;
  const scheduler = {
    setTimeout: (fn: () => void, ms: number) => { const handle = ++handles; timers.push({ at: now + ms, fn, handle }); return handle; },
    clearTimeout: (handle: unknown) => { timers = timers.filter((timer) => timer.handle !== handle); },
  };
  let minted = 0;
  const inputs = createTerminalInputs({ scheduler, streamId: () => `stream-${++minted}` });
  let effects: unknown[] = [];
  const opened = new Map<string, SubscriptionHandlers<"terminal">[]>();
  const subscriptions = new Map<string, ReturnType<typeof inputs.subscribe>>();
  const out: unknown[][] = [];
  for (const step of steps) {
    effects = [];
    switch (step.do) {
      case "subscribe": {
        const id = step.id;
        opened.set(id, []);
        subscriptions.set(id, inputs.subscribe(step.env, { terminalId: step.terminal }, (params, handlers) => {
          const generations = opened.get(id)!;
          generations.push(handlers);
          const generation = generations.length;
          effects.push({ open: { id, generation, inputStream: params.inputStream } });
          return {
            input: (bytes: Uint8Array, frame: InputFrame) => { effects.push({ input: { id, generation, ...("seq" in frame ? { seq: frame.seq } : { reply: true }), ...shown(bytes) } }); },
            close: () => { effects.push({ close: { id, generation } }); },
            restart: () => {},
          };
        }, {
          snapshot: (data) => { effects.push({ snapshot: { id, replayBytes: data.replayBytes ?? 0 } }); },
          event: (data) => { effects.push({ event: { id, data } }); },
          replay: (bytes) => { effects.push({ replay: { id, text: text(bytes) } }); },
          end: (reason) => { effects.push({ end: { id, reason } }); },
          lost: (loss) => { effects.push({ lost: { id, ...loss } }); },
        }));
        break;
      }
      case "write":
        try { subscriptions.get(step.id)!.write(step.size === undefined ? new TextEncoder().encode(step.text ?? "") : new Uint8Array(step.size)); }
        catch (error) { effects.push({ refused: (error as HostError).wire }); }
        break;
      case "reply": subscriptions.get(step.id)!.reply(new TextEncoder().encode(step.text)); break;
      case "close": subscriptions.get(step.id)!.close(); break;
      case "forget": inputs.forget(step.env, step.terminal); break;
      case "snapshot": case "event": case "replay": case "end": {
        const generations = opened.get(step.id)!;
        const handlers = generations[(("generation" in step ? step.generation : undefined) ?? generations.length) - 1]!;
        if (step.do === "snapshot")
          handlers.snapshot!({ cols: 80, rows: 24, truncated: false, end: 0, replayBytes: step.replayBytes ?? 0, ...(step.applied === undefined ? {} : { input: { applied: step.applied, started: step.started ?? false } }) }, "c");
        else if (step.do === "event")
          handlers.event!({ ...(step.ack ? { inputAck: step.ack } : {}), ...(step.refused ? { inputRefused: step.refused } : {}), ...(step.exit ? { exit: step.exit } : {}) }, "c");
        else if (step.do === "replay") handlers.replay!(new TextEncoder().encode(step.text));
        else handlers.end!(step.reason as never, "c");
        break;
      }
      case "tick": {
        now += step.ms;
        for (;;) {
          const due = timers.filter((timer) => timer.at <= now).sort((a, b) => a.at - b.at)[0];
          if (!due) break;
          timers = timers.filter((timer) => timer !== due);
          due.fn();
        }
        break;
      }
    }
    out.push(effects);
  }
  return out;
}

const gap = wire("conflict", "gap", "input_gap");
const gone = wire("not_found", "the shell stopped");
const busy = wire("limit_exceeded", "too much pending");

const TERMINAL_INPUT_TRACES: TerminalInputStep[][] = [
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", text: "a" },
    { do: "event", id: "v", ack: { seq: 1, applied: 1 } },
    { do: "write", id: "v", text: "b" },
    { do: "write", id: "v", text: "c" },
    { do: "snapshot", id: "v", applied: 1 },
    { do: "event", id: "v", ack: { seq: 3, applied: 3 } },
    { do: "write", id: "v", text: "d" },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", text: "ls" },
    { do: "write", id: "v", text: "\r" },
    { do: "snapshot", id: "v", applied: 0, started: true, replayBytes: 4 },
    { do: "snapshot", id: "v", generation: 2, applied: 0, started: true, replayBytes: 4 },
    { do: "replay", id: "v", text: "$ ls" },
    { do: "write", id: "v", text: "x" },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", text: "a" },
    { do: "event", id: "v", ack: { seq: 1, applied: 0 }, refused: gone },
    { do: "write", id: "v", text: "b" },
    { do: "subscribe", id: "w", terminal: "u" },
    { do: "snapshot", id: "w", applied: 0, started: true },
    { do: "write", id: "w", text: "q" },
    { do: "end", id: "w", reason: "not_found" },
    { do: "write", id: "w", text: "r" },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", text: "a" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "snapshot", id: "v", generation: 1, applied: 0 },
    { do: "event", id: "v", generation: 1, ack: { seq: 1, applied: 1 } },
    { do: "snapshot", id: "v", generation: 2, applied: 0, started: true },
    { do: "event", id: "v", exit: { code: 0, signal: null } },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", text: "a" },
    { do: "write", id: "v", text: "b" },
    { do: "write", id: "v", text: "c" },
    { do: "event", id: "v", ack: { seq: 1, applied: 1 } },
    { do: "event", id: "v", ack: { seq: 3, applied: 1 }, refused: gap },
    { do: "event", id: "v", ack: { seq: 3, applied: 1 }, refused: gap },
    { do: "tick", ms: 999 },
    { do: "tick", ms: 1 },
    { do: "event", id: "v", ack: { seq: 2, applied: 1 }, refused: busy },
    { do: "write", id: "v", text: "d" },
    { do: "tick", ms: 1000 },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "reply", id: "v", text: "early" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "reply", id: "v", text: "\u001b]11;rgb:0/0/0\u001b\\" },
    { do: "end", id: "v", reason: "shutdown" },
    { do: "reply", id: "v", text: "late" },
    { do: "snapshot", id: "v", applied: 0 },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true, replayBytes: 3 },
    { do: "replay", id: "v", text: "abc" },
    { do: "event", id: "v", exit: { code: 1, signal: null } },
    { do: "end", id: "v", reason: "unsubscribed" },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", text: "a" },
    { do: "event", id: "v", ack: { seq: 1, applied: 0 }, refused: busy },
    { do: "forget", terminal: "t" },
    { do: "tick", ms: 2000 },
    { do: "close", id: "v" },
    { do: "subscribe", id: "w", terminal: "t" },
  ],
  [
    { do: "subscribe", id: "v", terminal: "t" },
    { do: "snapshot", id: "v", applied: 0, started: true },
    { do: "write", id: "v", size: 5 * 1024 * 1024 },
    { do: "write", id: "v", size: 3 * 1024 * 1024 },
    { do: "write", id: "v", size: 2 * 1024 * 1024 },
  ],
];

const PAIRING_LINKS = [
  "https://mini.example.dev/pair#code=ABC123",
  "  HTTPS://Mini.Example.DEV:443/PAIR/#CODE=abc%20def  ",
  "HTTPS://Mini.Example.DEV:443/PAIR/#CODE=abc",
  "https://mini.example.dev:8443/pair/#code=x%2Fy",
  "https://mini.example.dev./pair#code=ok",
  "http://127.0.0.1:3790/pair#code=local",
  "http://127.000.0.1/pair#code=octal",
  "http://[::1]:80/pair#code=v6",
  "http://[0:0:0:0:0:0:0:1]/pair#code=v6full",
  "https://[2001:DB8::1]/pair#code=v6",
  "http://[1::2::3]/pair#code=bad",
  "http://localhost/pair#code=nope",
  "https://localhost/pair#code=fine",
  "http://mini.example.dev/pair#code=plain",
  "https://mini.example.dev/pair?x=1#code=a",
  "https://mini.example.dev/pairing#code=a",
  "https://mini.example.dev/pair#code=",
  "https://mini.example.dev/pair#code=a&b",
  "https://mini.example.dev/pair#code=%E0%A4",
  "https://mini.example.dev/pair#code=%zz",
  "https://mini.example.dev/pair#code=%C3%A9t%C3%A9",
  "https://mini.example.dev:70000/pair#code=a",
  "https://mini.example.dev:00080/pair#code=a",
  "https://-bad.example/pair#code=a",
  "https://mini_example.dev/pair#code=a",
  "https://256.1.1.1/pair#code=a",
  "ftp://mini.example.dev/pair#code=a",
  "https:///pair#code=a",
  "https://mini.example.dev/pair#code=a%E2%80%83b",
];

export const HOST_VECTORS: Record<string, () => Promise<string>> = {
  "host/pairing-link": async () =>
    vectorFile(PAIRING_LINKS.map((link) => {
      try { return { input: { link }, output: { ok: parsePairingLink(link) } }; }
      catch (error) {
        if (!(error instanceof PairingError)) throw error;
        return { input: { link }, output: { error: { reason: error.reason, message: error.message } } };
      }
    })),
  "host/client-requests": async () => {
    const cases = [];
    for (const steps of CLIENT_REQUEST_TRACES) cases.push({ input: { steps }, output: await runClientRequestTrace(steps) });
    return vectorFile(cases);
  },
  "host/terminal-input": async () => vectorFile(TERMINAL_INPUT_TRACES.map((steps) => ({ input: { steps }, output: runTerminalInputTrace(steps) }))),
};
