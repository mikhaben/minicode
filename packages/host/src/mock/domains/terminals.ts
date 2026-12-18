import type { TerminalExit, TerminalInputAck, TerminalSummary, WireError } from "@minicode/protocol";
import * as demo from "../fixtures/demo/terminals";
import * as empty from "../fixtures/empty/terminals";
import * as stress from "../fixtures/stress/terminals";
import { localWorld } from "../worldDescriptor";
import type { MockContext, MockDomain } from "../state";
import { checkLimit, limitError, serverError, type HostError } from "../../errors";
import { appOf } from "../turns";

interface Terminal {
  app?: string;
  summary: TerminalSummary;
  history: Uint8Array;
  end: number;
  line: number[];
  cr: boolean;
  closing?: boolean;
  exit?: TerminalExit;
  streams: Map<string, { applied: number; held: number }>;
}
declare module "../state" { interface MockSlices { terminals: Map<string, Terminal> } }
const fixtures = { demo, empty, stress, agents: demo };
const encoder = new TextEncoder();
// BE d3541ca docs/protocol.md:230,232: replay ring and per-frame input limits.
const REPLAY_BYTES = 2 * 1024 * 1024, WRITE_BYTES = 4 * 1024 * 1024;
// BE 46be31e8 docs/protocol.md: terminal_input_streams and terminal_input_stream_bytes.
const STREAMS = 1024, STREAM_BYTES = 64;
const prompt = (cwd: string) => `\u001b[36m ${cwd.split("/").pop()}\u001b[0m \u001b[32m❯\u001b[0m `;
function terminal(summary: TerminalSummary, text: string): Terminal {
  const history = encoder.encode(text + prompt(summary.cwd));
  return { summary: structuredClone(summary), history, end: history.length, line: [], cr: false, streams: new Map() };
}
function list(ctx: MockContext, app = ctx.app) { return { terminals: [...ctx.slice("terminals").values()].filter(item => !app || (item.app ?? "minicode") === app).map(item => structuredClone(item.summary)) }; }
function publishList(ctx: MockContext) {
  for (const app of new Set([ctx.app, "minicode", "minibot", "", ...[...ctx.slice("terminals").values()].map(item => item.app ?? "minicode")])) {
    ctx.publish("terminals", params => appOf(ctx, params) === app, { kind: "event", data: list(ctx, app), cursor: "" });
  }
}
function cursor(ctx: MockContext, offset: number) { return `${ctx.slice("backend").description.bootId}.${offset}`; }
function output(ctx: MockContext, item: Terminal, bytes: Uint8Array) {
  if (!bytes.length) return;
  const offset = item.end;
  const combined = new Uint8Array(item.history.length + bytes.length);
  combined.set(item.history); combined.set(bytes, item.history.length);
  item.history = combined.slice(Math.max(0, combined.length - REPLAY_BYTES));
  item.end += bytes.length;
  ctx.publish("terminal", params => params.terminalId === item.summary.terminalId && (!appOf(ctx, params) || appOf(ctx, params) === (item.app ?? "minicode")), { kind: "output", offset, bytes });
}
function exit(ctx: MockContext, item: Terminal) {
  item.summary.running = false; item.exit = { code: 0, signal: null };
  ctx.publish("terminal", params => params.terminalId === item.summary.terminalId, { kind: "event", data: { exit: item.exit }, cursor: cursor(ctx, item.end) });
  if (item.closing) ctx.slice("terminals").delete(item.summary.terminalId);
  publishList(ctx);
}
function dimensions(cols: number, rows: number) {
  // BE d3541ca docs/protocol.md:182 and terminal manager dimensions(): min 2, max 65535.
  for (const [name, actual] of [["terminal_cols", cols], ["terminal_rows", rows]] as const) {
    checkLimit(name, 65535, actual);
  }
  return { cols: Math.max(2, cols), rows: Math.max(2, rows) };
}
function get(ctx: MockContext, id: string, app = ctx.app) {
  const item = ctx.slice("terminals").get(id);
  if (!item || app && (item.app ?? "minicode") !== app) ctx.fail("not_found", "unknown_terminal", `Unknown terminal ${id}`);
  return item;
}
/** BE 46be31e8 ledger.rs: a held stream is never forgotten; past the cap the least recently used idle one is. */
function holdStream(item: Terminal, id: string) {
  let state = item.streams.get(id);
  const started = !state;
  if (state) item.streams.delete(id);
  else {
    if (item.streams.size >= STREAMS) {
      const idle = [...item.streams].find(([, stream]) => !stream.held);
      if (!idle) throw limitError("terminal_input_streams", STREAMS, STREAMS + 1);
      item.streams.delete(idle[0]);
    }
    state = { applied: 0, held: 0 };
  }
  state.held++;
  item.streams.set(id, state);
  return { state, started };
}
// Keep incomplete UTF-8 in the line buffer; only decode a complete command.
function command(bytes: number[]) {
  try { return decodeURIComponent(bytes.map(byte => `%${byte.toString(16).padStart(2, "0")}`).join("")); }
  catch { return "�"; }
}
export const terminalsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ terminals: new Map(fixtures[scenario].terminals.map(summary => [summary.terminalId, terminal({ ...summary, cwd: world.projects[0]!.cwd }, fixtures[scenario].banner.replace(" minicode", ` ${world.projects[0]!.name}`))])) }),
  methods: {
    "terminals.create": (ctx, params, call) => {
      // BE d3541ca terminal manager.rs:46,211-224 counts shells that run or start.
      const actual = [...ctx.slice("terminals").values()].filter(item => item.summary.running).length + 1;
      checkLimit("terminals_running", 32, actual);
      const size = dimensions(params.cols, params.rows);
      const requested = params.cwd.replace(/^~(?=\/|$)/, ctx.world.home);
      const cwd = ctx.slice("files").environments[ctx.env ?? "local"]?.[requested]?.kind === "directory" ? requested : ctx.world.home;
      const terminalId = call.commandId!;
      const item = terminal({ terminalId, cwd, shell: params.shell ?? "/bin/zsh", ...size, running: true }, "Minicode mock shell\r\n");
      item.app = appOf(ctx, params);
      ctx.slice("terminals").set(terminalId, item); publishList(ctx);
      // The list is delivered before the create response (BE manager.rs:197-200).
      return new Promise<{ terminalId: string }>(resolve => ctx.scheduler.setTimeout(() => resolve({ terminalId }), 0));
    },
    "terminals.resize": (ctx, params) => {
      const size = dimensions(params.cols, params.rows);
      const item = get(ctx, params.terminalId, appOf(ctx, params));
      if (!item.summary.running || item.closing) ctx.fail("not_found", "unknown_terminal", `Terminal ${params.terminalId} is not running`);
      Object.assign(item.summary, size);
      publishList(ctx); return structuredClone(item.summary);
    },
    "terminals.kill": (ctx, params) => {
      const { terminalId } = params;
      const app = appOf(ctx, params);
      const item = ctx.slice("terminals").get(terminalId);
      if (!item || app && (item.app ?? "minicode") !== app) return { reason: "unknown_terminal" };
      if (!item.summary.running) { ctx.slice("terminals").delete(terminalId); publishList(ctx); return {}; }
      if (item.closing) return { reason: "already_stopping" };
      item.closing = true;
      ctx.scheduler.setTimeout(() => exit(ctx, item), 0);
      return {};
    },
    "terminals.status": (ctx, params) => {
      const { terminalId } = params;
      const app = appOf(ctx, params);
      const item = ctx.slice("terminals").get(terminalId);
      if (item && app && (item.app ?? "minicode") !== app) get(ctx, terminalId, app);
      return { running: item?.summary.running ?? false, foregroundProcess: null };
    },
  },
  topics: {
    terminals: (ctx, params, sink) => { sink.snapshot(list(ctx, appOf(ctx, params)), ""); return { close() {} }; },
    terminal: (ctx, params, sink, options) => {
      const { terminalId } = params;
      const app = appOf(ctx, params);
      const item = ctx.slice("terminals").get(terminalId);
      if (!item || app && (item.app ?? "minicode") !== app) { sink.end("not_found"); return { close() {} }; }
      const start = item.end - item.history.length;
      let resume: number | undefined;
      if (options.cursor !== undefined) {
        const prefix = `${ctx.slice("backend").description.bootId}.`;
        const suffix = options.cursor.startsWith(prefix) ? options.cursor.slice(prefix.length) : "";
        resume = /^\d+$/.test(suffix) ? Number(suffix) : NaN;
        if (!Number.isSafeInteger(resume) || resume < start || resume > item.end) { sink.end("gap"); return { close() {} }; }
      }
      let stream: ReturnType<typeof holdStream> | undefined;
      if (params.inputStream != null) {
        const size = encoder.encode(params.inputStream).length;
        try {
          if (!size) throw serverError("bad_request", "inputStream is empty", "invalid_input_stream");
          checkLimit("terminal_input_stream_bytes", STREAM_BYTES, size);
          stream = holdStream(item, params.inputStream);
        } catch (error) { sink.end("failed", undefined, (error as HostError).wire); return { close() {} }; }
      }
      sink.snapshot({ cols: item.summary.cols, rows: item.summary.rows, truncated: start > 0, exit: item.exit, end: resume ?? item.end, replayBytes: resume === undefined ? item.history.length : 0,
        ...(stream ? { input: { applied: stream.state.applied, started: stream.started } } : {}) }, cursor(ctx, resume ?? item.end));
      if (resume === undefined) sink.replay(item.history.slice());
      else if (resume < item.end) sink.output(resume, item.history.slice(resume - start));
      return {
        close() { if (stream) stream.state.held--; },
        input(bytes, frame) {
          const refuse = (error: WireError, inputAck?: TerminalInputAck) => sink.event({ ...(inputAck ? { inputAck } : {}), inputRefused: error }, cursor(ctx, item.end));
          if (bytes.length > WRITE_BYTES) { refuse(limitError("terminal_write_bytes", WRITE_BYTES, bytes.length).wire!); return; }
          if (!stream) { refuse(serverError("bad_request", "Input needs a subscription that names an inputStream", "input_stream_required").wire!); return; }
          const exited = !item.summary.running || item.closing;
          const gone = serverError("not_found", `Terminal ${terminalId} has exited`, "unknown_terminal").wire!;
          if ("reply" in frame) { if (exited) refuse(gone); return; }
          if (frame.seq === 0) { refuse(serverError("bad_request", "Input sequence 0 is invalid; units start at 1", "input_sequence_invalid").wire!); return; }
          const ledger = stream.state, answer = { seq: frame.seq, applied: ledger.applied };
          if (exited) { refuse(gone, answer); return; }
          if (frame.seq <= ledger.applied) { sink.event({ inputAck: answer }, cursor(ctx, item.end)); return; }
          if (frame.seq > ledger.applied + 1) { refuse(serverError("conflict", `Input unit ${frame.seq} skips unit ${ledger.applied + 1}`, "input_gap").wire!, answer); return; }
          ledger.applied = frame.seq;
          sink.event({ inputAck: { seq: frame.seq, applied: ledger.applied } }, cursor(ctx, item.end));
          let echo: number[] = [];
          const flush = () => { output(ctx, item, new Uint8Array(echo)); echo = []; };
          for (const byte of bytes) {
            if (byte === 10 && item.cr) { item.cr = false; continue; }
            item.cr = byte === 13;
            if (byte === 13 || byte === 10) {
              echo.push(13, 10); flush();
              const line = command(item.line).trim(); item.line = [];
              if (line === "exit") { exit(ctx, item); return; }
              const answer = line === "pwd" ? item.summary.cwd : line === "ls" ? "\u001b[34msrc/\u001b[0m  \u001b[34mpackages/\u001b[0m  README.md  package.json" : line === "echo" ? "" : line.startsWith("echo ") ? line.slice(5) : line ? `mock shell: command not found: ${line}` : undefined;
              output(ctx, item, encoder.encode((answer === undefined ? "" : `${answer}\r\n`) + prompt(item.summary.cwd)));
            } else if (byte === 127 || byte === 8) {
              if (item.line.length) { let removed = item.line.pop()!; while ((removed & 0xc0) === 0x80 && item.line.length) removed = item.line.pop()!; echo.push(8, 32, 8); }
            } else { item.line.push(byte); echo.push(byte); }
          }
          flush();
        },
      };
    },
  },
} satisfies MockDomain;
