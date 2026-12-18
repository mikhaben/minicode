import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { loadavg, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { startMockServer } from "./compare.mjs";
import { launchGroup } from "../scripts/process-group.mjs";

const here = dirname(fileURLToPath(import.meta.url));

export const STEPS = ["process_start", "main", "app_ready", "window_opened", "first_frame_presented", "quit_requested"];
export const APPS = {
  minicode: { binary: "minicode-native", mock: ["--scenario", "demo"] },
  minibot: { binary: "minibot-native", mock: ["--minibot", "populated"] },
};
export const MIN_ROUNDS = 6;
export const ROUND_DEADLINE_MS = 30_000;

export function readMarks(text, source = "marks") {
  let value;
  try {
    value = JSON.parse(text);
  } catch (error) {
    throw new Error(`${source} is not JSON: ${error.message}`);
  }
  if (!Array.isArray(value?.marks)) throw new Error(`${source} has no marks array`);
  const marks = new Map();
  for (const entry of value.marks) {
    if (typeof entry?.step !== "string" || !Number.isSafeInteger(entry.unix_us) || entry.unix_us <= 0) throw new Error(`${source} has a malformed mark ${JSON.stringify(entry)}`);
    if (!marks.has(entry.step)) marks.set(entry.step, entry.unix_us);
  }
  const missing = STEPS.filter((step) => !marks.has(step));
  if (missing.length > 0) throw new Error(`${source} lacks ${missing.join(", ")}; process_start is recorded on macOS only`);
  for (let index = 1; index < STEPS.length; index++) {
    const [earlier, later] = [STEPS[index - 1], STEPS[index]];
    if (marks.get(later) < marks.get(earlier)) throw new Error(`${source} has ${later} at ${marks.get(later)} µs before ${earlier} at ${marks.get(earlier)} µs`);
  }
  return marks;
}

export function roundTimings(marks, exitUs) {
  const start = marks.get("process_start");
  const quit = marks.get("quit_requested");
  if (exitUs < quit) throw new Error(`the process exited at ${exitUs} µs, before its quit_requested mark at ${quit} µs`);
  return {
    main_us: marks.get("main") - start,
    app_ready_us: marks.get("app_ready") - start,
    window_opened_us: marks.get("window_opened") - start,
    first_frame_us: marks.get("first_frame_presented") - start,
    quit_to_exit_us: exitUs - quit,
  };
}

export function schedule(rounds, sides) {
  return Array.from({ length: rounds }, (_, round) => (round % 2 === 0 ? sides : [...sides].reverse()).map((side) => ({ round, side }))).flat();
}

export function percentile(sorted, fraction) {
  return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(fraction * sorted.length) - 1))];
}

export function summarize(timings) {
  if (timings.length < 2) throw new Error(`summarizing needs at least 2 rounds to drop the warm-up round, got ${timings.length}`);
  const measured = timings.slice(1);
  return Object.fromEntries(Object.keys(measured[0]).map((metric) => {
    const sorted = measured.map((timing) => timing[metric]).sort((a, b) => a - b);
    return [metric, { median: percentile(sorted, 0.5), p10: percentile(sorted, 0.1), p90: percentile(sorted, 0.9), min: sorted[0], max: sorted.at(-1), runs: sorted.length }];
  }));
}

const wallUs = () => Math.round((performance.timeOrigin + performance.now()) * 1000);
const digits = (us) => us.toLocaleString("en-US");

async function launchOnce({ binary, mock, scratch, round, side }) {
  const dataRoot = mkdtempSync(join(scratch, `${side}-${round}-`));
  const marksPath = join(dataRoot, "launch-marks.json");
  const launched = launchGroup(binary, ["--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", dataRoot, "--launch-probe", marksPath]);
  let output = "";
  launched.child.stdout.on("data", (chunk) => { output += chunk; });
  launched.child.stderr.on("data", (chunk) => { output += chunk; });
  let timer;
  const deadline = new Promise((resolve) => { timer = setTimeout(() => resolve(null), ROUND_DEADLINE_MS); });
  const exit = await Promise.race([launched.exited.then((status) => ({ status, at: wallUs() })), deadline]);
  clearTimeout(timer);
  if (exit === null) {
    await launched.stop();
    throw new Error(`${side} round ${round} did not quit within ROUND_DEADLINE_MS=${ROUND_DEADLINE_MS}; output: ${output.trim().split("\n").slice(-5).join(" | ")}`);
  }
  if (exit.status.code !== 0) throw new Error(`${side} round ${round} exited ${exit.status.code ?? exit.status.signal}; output: ${output.trim().split("\n").slice(-5).join(" | ")}`);
  if (!existsSync(marksPath)) throw new Error(`${side} round ${round} exited without writing ${marksPath}`);
  const timings = roundTimings(readMarks(readFileSync(marksPath, "utf8"), marksPath), exit.at);
  rmSync(dataRoot, { recursive: true, force: true });
  return timings;
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { app: { type: "string" }, rounds: { type: "string" }, out: { type: "string" }, bin: { type: "string" }, "before-bin": { type: "string" } } });
  const usage = `usage: launch.mjs --app ${Object.keys(APPS).join("|")} --rounds <n ≥ ${MIN_ROUNDS}> --out <report.json> [--bin <release binary>] [--before-bin <release binary>]`;
  const app = APPS[values.app];
  const rounds = Number(values.rounds);
  if (!app || !values.out || !Number.isInteger(rounds)) throw new Error(usage);
  if (rounds < MIN_ROUNDS) throw new Error(`--rounds is ${rounds}; MIN_ROUNDS=${MIN_ROUNDS} keeps five measured rounds after the warm-up round`);
  if (process.platform !== "darwin") throw new Error(`launch.mjs runs on macOS only, where the app records its process start; this is ${process.platform}`);
  const root = execFileSync("git", ["-C", here, "rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
  const binaries = { after: values.bin ?? join(root, "desktop", "target", "release", app.binary), ...(values["before-bin"] ? { before: values["before-bin"] } : {}) };
  for (const [side, binary] of Object.entries(binaries)) {
    if (!existsSync(binary)) throw new Error(`no ${side} binary at ${binary}; build it first: (cd desktop && cargo build --release --locked --bin ${app.binary})`);
  }
  const scratch = mkdtempSync(join(tmpdir(), "minicode-launch-"));
  const load = { before: loadavg() };
  let mock;
  const interrupted = (signal) => {
    rmSync(scratch, { recursive: true, force: true });
    void (mock?.stop() ?? Promise.resolve()).finally(() => process.exit(signal === "SIGINT" ? 130 : 143));
  };
  process.once("SIGINT", interrupted);
  process.once("SIGTERM", interrupted);
  mock = await startMockServer(app.mock);
  const timings = Object.fromEntries(Object.keys(binaries).map((side) => [side, []]));
  try {
    for (const { round, side } of schedule(rounds, Object.keys(binaries))) {
      timings[side].push(await launchOnce({ binary: binaries[side], mock, scratch, round, side }));
      const last = timings[side].at(-1);
      console.log(`${side} round ${round}: first frame ${digits(last.first_frame_us)} µs, quit to exit ${digits(last.quit_to_exit_us)} µs`);
    }
  } finally {
    await mock.stop();
    rmSync(scratch, { recursive: true, force: true });
  }
  load.after = loadavg();
  const summaries = Object.fromEntries(Object.entries(timings).map(([side, list]) => [side, summarize(list)]));
  const source = {
    revision: execFileSync("git", ["-C", root, "rev-parse", "HEAD"], { encoding: "utf8" }).trim(),
    binaries: Object.fromEntries(Object.entries(binaries).map(([side, path]) => [side, { path, sha256: createHash("sha256").update(readFileSync(path)).digest("hex") }])),
  };
  mkdirSync(dirname(values.out), { recursive: true });
  writeFileSync(values.out, `${JSON.stringify({ app: values.app, rounds, warmup_rounds_dropped: 1, unit: "µs", origin: "process_start", load, source, summaries, timings }, null, 2)}\n`);
  console.log(`load average before ${load.before.map((value) => value.toFixed(1)).join(" ")}, after ${load.after.map((value) => value.toFixed(1)).join(" ")}`);
  for (const [side, summary] of Object.entries(summaries)) {
    for (const [metric, stats] of Object.entries(summary)) console.log(`${side} ${metric}: median ${digits(stats.median)} µs (p10 ${digits(stats.p10)}, p90 ${digits(stats.p90)}, ${stats.runs} runs)`);
  }
  return 0;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      console.error(`launch: ${error.message}`);
      process.exit(1);
    },
  );
}
