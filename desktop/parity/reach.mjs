import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { loadStates } from "./capture-baseline.mjs";
import { mockServing, startMockServer } from "./compare.mjs";
import { runGroup } from "../scripts/process-group.mjs";

const CAPTURE_MS = 120_000;

async function capture(binary, args, signal) {
  try {
    const { code, output, timedOut } = await runGroup(binary, args, { timeoutMs: CAPTURE_MS, signal });
    return { code, output, timedOut };
  } catch (error) {
    return { code: null, output: error.message, timedOut: false };
  }
}

export async function runReach({ states, binaries, platform, out, signal, startMock = startMockServer, runCapture = capture }) {
  mkdirSync(out, { recursive: true });
  const results = [];
  for (const state of states) {
    if (state.platform !== platform) {
      results.push({ state: state.id, platform: state.platform, app: state.app, result: "unavailable", reason: `requires a ${state.platform} binary and display; this run is ${platform}` });
      continue;
    }
    if (signal?.aborted) {
      results.push({ state: state.id, platform, app: state.app, result: "failed", reason: "sweep interrupted before this state ran" });
      continue;
    }
    const root = mkdtempSync(join(tmpdir(), "native-reach-"));
    const png = join(out, `${state.id}.png`);
    const log = join(out, `${state.id}.log`);
    rmSync(png, { force: true });
    let mock;
    let entry;
    try {
      const serving = mockServing(state);
      mock = await startMock(serving.args ?? ["--minibot", "populated"], { signal });
      const run = await runCapture(binaries[state.app], ["--screenshot", state.id, "--out", png, "--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", root], signal);
      writeFileSync(log, run.output);
      const receipt = `screenshot: state ${state.id} reached its expect target`;
      const lines = run.output.trim().split("\n");
      let reason;
      if (serving.skip) reason = serving.skip;
      else if (run.timedOut) reason = `capture exceeded ${CAPTURE_MS} ms`;
      else if (run.code !== 0) reason = lines.find((line) => line.startsWith(`screenshot: state ${state.id} action `)) || lines.at(-1) || `capture exited with status ${run.code}`;
      else if (!lines.includes(receipt)) reason = "capture exited successfully without reaching its expect target";
      else if (!existsSync(png)) reason = "capture reached its expect target but did not create a fresh PNG";
      entry = { state: state.id, platform, app: state.app, result: reason ? "failed" : "reached", code: run.code, log, png, ...(reason ? { reason } : {}) };
    } catch (error) {
      entry = { state: state.id, platform, app: state.app, result: "failed", reason: error.message, log };
      writeFileSync(log, String(error.stack ?? error));
    } finally {
      await mock?.stop();
      rmSync(root, { recursive: true, force: true });
    }
    results.push(entry);
    writeFileSync(join(out, "report.json"), JSON.stringify({ platform, compared: false, results }, null, 2) + "\n");
    console.log(`${entry.result} ${state.id}${entry.reason ? `: ${entry.reason}` : ""}`);
  }
  const report = { platform, compared: false, results };
  writeFileSync(join(out, "report.json"), JSON.stringify(report, null, 2) + "\n");
  return report;
}

async function main() {
  const { values } = parseArgs({ options: { minicode: { type: "string" }, minibot: { type: "string" }, out: { type: "string" } } });
  for (const option of ["minicode", "minibot", "out"]) if (!values[option]) throw new Error(`missing --${option}`);
  const controller = new AbortController();
  const stop = () => controller.abort(new Error("sweep interrupted"));
  process.once("SIGTERM", stop);
  process.once("SIGINT", stop);
  const report = await runReach({ states: loadStates(), binaries: { minicode: resolve(values.minicode), minibot: resolve(values.minibot) }, platform: process.platform === "darwin" ? "macos" : "linux", out: resolve(values.out), signal: controller.signal });
  process.removeListener("SIGTERM", stop);
  process.removeListener("SIGINT", stop);
  if (report.results.some((entry) => entry.result === "failed")) process.exitCode = 1;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => { console.error(error.message); process.exitCode = 1; });
}
