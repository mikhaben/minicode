import type { TextRunParams, TextRunView } from "@minicode/protocol";
import * as demo from "../fixtures/demo/textRuns";
import * as empty from "../fixtures/empty/textRuns";
import * as stress from "../fixtures/stress/textRuns";
import type { MockContext, MockDomain } from "../state";

interface Run {
  params: TextRunParams;
  view: TextRunView;
  revision: number;
}
interface TextRuns {
  runs: Record<string, Run>;
  queue: string[];
}
declare module "../state" {
  interface MockSlices {
    textRuns: TextRuns;
  }
}
const fixtures = { demo, empty, stress, agents: demo };
function publish(ctx: MockContext, run: Run) {
  ctx.publish("text.run", (params) => params.runId === run.view.runId, {
    kind: "event",
    data: structuredClone(run.view),
    cursor: String(++run.revision),
  });
}
function start(ctx: MockContext, run: Run) {
  if (run.view.status !== "queued") return;
  const state = ctx.slice("textRuns");
  if (
    Object.values(state.runs).some(
      (other) =>
        other !== run &&
        other.params.harness === run.params.harness &&
        other.view.status === "running",
    )
  )
    return;
  run.view.status = "running";
  publish(ctx, run);
  const fixture =
    run.params.purpose === "pr"
      ? fixtures[ctx.scenario].pr
      : fixtures[ctx.scenario].answer;
  const text =
    run.params.purpose === "commit" || run.params.purpose === "pr"
      ? fixture.text
      : "Workspace update";
  const midpoint = Math.ceil(text.length / 2);
  // text_runs.rs: streamed output is batched every 120 ms.
  ctx.scheduler.setTimeout(() => {
    if (run.view.status !== "running") return;
    run.view.text = text.slice(0, midpoint);
    publish(ctx, run);
  }, 120);
  ctx.scheduler.setTimeout(() => {
    if (run.view.status !== "running") return;
    run.view.text = text;
    run.view.status = "done";
    publish(ctx, run);
    const next = state.queue
      .map((id) => state.runs[id])
      .find(
        (other) =>
          other.view.status === "queued" &&
          other.params.harness === run.params.harness,
      );
    if (next) start(ctx, next);
  }, 240);
}
export const textRunsDomain = {
  createSlice: () => ({ textRuns: { runs: {}, queue: [] } }),
  methods: {
    "text.run": (ctx, params, call) => {
      const path = params.cwd;
      if (!path.startsWith("/"))
        ctx.fail(
          "bad_request",
          "path_not_absolute",
          `Path must be absolute: ${path}`,
        );
      const directory =
        ctx.slice("files").environments[ctx.env ?? "local"][path];
      if (!directory)
        ctx.fail("not_found", "path_not_found", `Path not found: ${path}`);
      if (directory.kind !== "directory")
        ctx.fail("bad_request", "not_a_directory", `Not a directory: ${path}`);
      if (
        params.harness !== "claude" &&
        params.harness !== "codex" &&
        params.harness !== "pi" &&
        params.harness !== "opencode" &&
        params.harness !== "antigravity"
      )
        ctx.fail(
          "unsupported",
          "text_runs_unsupported",
          `No text runner for ${params.harness}`,
        );
      const id = call.commandId!,
        state = ctx.slice("textRuns");
      const run: Run = {
        params: structuredClone(params),
        revision: 0,
        view: {
          runId: id,
          purpose: params.purpose,
          status: "queued",
          text: "",
          blocks: [],
          providerThreadId: params.threadId ?? `mock-thread-${id}`,
        },
      };
      state.runs[id] = run;
      state.queue.push(id);
      ctx.scheduler.setTimeout(() => start(ctx, run), 0);
      return { runId: id };
    },
    "text.cancel": (ctx, params) => {
      const state = ctx.slice("textRuns"),
        run = state.runs[params.runId];
      if (!run)
        ctx.fail(
          "not_found",
          "text_run_not_found",
          `Text run not found: ${params.runId}`,
        );
      if (run.view.status === "done" || run.view.status === "error")
        return { cancelled: false, reason: "already_finished" };
      run.view.status = "error";
      run.view.error = "Text run cancelled";
      publish(ctx, run);
      const next = state.queue
        .map((id) => state.runs[id])
        .find(
          (other) =>
            other.view.status === "queued" &&
            other.params.harness === run.params.harness,
        );
      if (next) start(ctx, next);
      return { cancelled: true };
    },
  },
  topics: {
    "text.run": (ctx, params, sink) => {
      const run = ctx.slice("textRuns").runs[params.runId];
      if (!run) {
        sink.end("not_found");
        return { close() {} };
      }
      sink.snapshot(structuredClone(run.view), String(run.revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
