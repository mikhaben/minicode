import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { startMockServer } from "./compare.mjs";
import { launchGroup } from "../scripts/process-group.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const APPS = ["native"];
const MINUTE_MS = 60_000;
const MB = 1024 * 1024;
const LAUNCH_SLACK_MS = 120_000;
const EXIT_SLACK_MS = 60_000;
const FINAL_SAMPLE_LEAD_MS = 2_000;
const POLL_MS = 200;
const SAMPLE_TIMEOUT_MS = 60_000;

export const POLICY = { slopeMbPerMinMax: 5, recoveryRatioMax: 1.1 };

const WORKLOAD_FIELDS = {
  sessions: "count",
  switch_every_s: "positive",
  send_every_s: "positive",
  warmup_min: "duration",
  measured_min: "duration",
  close_sessions_at_end: "boolean",
  recovery_s: "duration",
  approvals: "allow",
};
const EDITOR_FIELDS = { kind: "editor-open", file_bytes: "bytes", timeout_s: "positive" };

export function readWorkload(text, source = "workload") {
  let value;
  try {
    value = JSON.parse(text);
  } catch (error) {
    throw new Error(`${source} is not JSON: ${error.message}`);
  }
  if (value === null || typeof value !== "object" || Array.isArray(value)) throw new Error(`${source} must be a JSON object`);
  const fields = value.kind === "editor-open" ? EDITOR_FIELDS : WORKLOAD_FIELDS;
  for (const key of Object.keys(value)) {
    if (!(key in fields)) throw new Error(`${source} has unknown field ${key}; known: ${Object.keys(fields).join(", ")}`);
  }
  for (const [key, kind] of Object.entries(fields)) {
    if (!(key in value)) throw new Error(`${source} lacks ${key}`);
    const field = value[key];
    const admitted = {
      count: Number.isInteger(field) && field > 0,
      positive: typeof field === "number" && Number.isFinite(field) && field > 0,
      duration: typeof field === "number" && Number.isFinite(field) && field >= 0,
      boolean: typeof field === "boolean",
      allow: field === "allow",
      "editor-open": field === "editor-open",
      bytes: Number.isSafeInteger(field) && field > 0,
    }[kind];
    if (!admitted) throw new Error(`${source} ${key} is ${JSON.stringify(field)}; it must be ${{ count: "a whole number above 0", positive: "a number above 0", duration: "a number of 0 or more", boolean: "true or false", allow: '"allow"', "editor-open": '"editor-open"', bytes: "a safe whole byte count above 0" }[kind]}`);
  }
  if (value.kind !== "editor-open" && value.measured_min <= 0) throw new Error(`${source} measured_min is ${value.measured_min}; the policy needs a measured window above 0`);
  return value;
}

export function parseCpuSeconds(text) {
  const match = /^\s*(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+(?:\.\d+)?)\s*$/.exec(text);
  if (!match) throw new Error(`ps printed CPU time ${JSON.stringify(text)}, expected [[dd-]hh:]mm:ss.ss`);
  const [, days = "0", hours = "0", minutes, seconds] = match;
  return Number(days) * 86_400 + Number(hours) * 3_600 + Number(minutes) * 60 + Number(seconds);
}

export function parseCpuTable(text) {
  const table = new Map();
  for (const line of text.split("\n")) {
    const match = /^\s*(\d+)\s+(\S+)\s*$/.exec(line);
    if (match) table.set(Number(match[1]), parseCpuSeconds(match[2]));
  }
  return table;
}

export function parseFootprint(report) {
  const unit = report["bytes per unit"] ?? 1;
  const table = new Map();
  for (const process of report.processes ?? []) {
    let graphics = 0;
    for (const [name, category] of Object.entries(process.categories ?? {})) {
      if (name.endsWith("(graphics)")) graphics += category.dirty * unit;
    }
    table.set(process.pid, { name: process.name, footprint_bytes: process.footprint * unit, graphics_bytes: graphics });
  }
  return table;
}

export function parseDriveLine(line) {
  const action = /^drive\b.*\baction=(\w+)/.exec(line);
  if (action?.[1] === "editor_open") {
    const values = Object.fromEntries([...line.matchAll(/\b([a-z_]+)=(\S+)/g)].map((match) => match.slice(1)));
    if (values.profile !== "release") throw new Error(`editor-open requires a release profile, got ${values.profile}`);
    if (values.language !== "typescript") throw new Error(`editor-open requires TypeScript, got ${values.language}`);
    const metrics = Object.fromEntries(["first_paint_ms", "highlight_complete_ms", "file_bytes"].map((key) => {
      const value = Number(values[key]);
      if (!Number.isFinite(value) || value < 0 || (key === "file_bytes" && (!Number.isSafeInteger(value) || value === 0))) throw new Error(`editor-open ${key} is ${values[key]}; a complete nonnegative timing and positive byte count are required`);
      return [key, value];
    }));
    return { kind: "editor-open", ...metrics, language: "typescript", profile: "release" };
  }
  return action ? { kind: "action", action: action[1] } : null;
}

export function descendants(root, table) {
  const children = new Map();
  for (const line of table.split("\n")) {
    const match = /^\s*(\d+)\s+(\d+)\s*$/.exec(line);
    if (!match) continue;
    const [pid, parent] = [Number(match[1]), Number(match[2])];
    children.set(parent, [...(children.get(parent) ?? []), pid]);
  }
  const found = [root];
  for (let index = 0; index < found.length; index++) found.push(...(children.get(found[index]) ?? []));
  return found;
}

export function sampleSchedule(workload) {
  const measured = workload.measured_min * MINUTE_MS;
  const end = measured + workload.recovery_s * 1000;
  const points = [];
  for (let at = MINUTE_MS; at < measured; at += MINUTE_MS) points.push({ at, phase: "measured" });
  points.push({ at: measured, phase: "measured-end" });
  for (let at = measured + MINUTE_MS; at < end - FINAL_SAMPLE_LEAD_MS; at += MINUTE_MS) points.push({ at, phase: "recovery" });
  points.push({ at: Math.max(measured, end - FINAL_SAMPLE_LEAD_MS), phase: "recovery-end" });
  return points;
}

const total = (sample, field) => sample.processes.reduce((sum, process) => sum + process[field], 0);

function slope(points) {
  const n = points.length;
  const meanX = points.reduce((sum, [x]) => sum + x, 0) / n;
  const meanY = points.reduce((sum, [, y]) => sum + y, 0) / n;
  const spread = points.reduce((sum, [x]) => sum + (x - meanX) ** 2, 0);
  return points.reduce((sum, [x, y]) => sum + (x - meanX) * (y - meanY), 0) / spread;
}

export function visitedSessions(series) {
  return series.drive_log.flatMap((line) => {
    const match = /\baction=switch index=\d+ session=(\S+)/.exec(line);
    return match ? [match[1]] : [];
  });
}

export function summarize(series) {
  const start = series.samples.find((sample) => sample.phase === "measure-start");
  const end = series.samples.find((sample) => sample.phase === "measured-end");
  const recovered = series.samples.find((sample) => sample.phase === "recovery-end");
  if (!start || !end || !recovered) throw new Error(`${series.app} has no ${!start ? "measure-start" : !end ? "measured-end" : "recovery-end"} sample`);
  const startCpu = new Map(start.processes.map((process) => [process.pid, process.cpu_s]));
  const cpu = end.processes.reduce((sum, process) => sum + process.cpu_s - (startCpu.get(process.pid) ?? 0), 0);
  const minutes = (end.t_s - start.t_s) / 60;
  const window = series.samples.filter((sample) => sample.t_s >= start.t_s && sample.t_s <= end.t_s);
  return {
    visited: visitedSessions(series),
    cpu_s_per_min: cpu / minutes,
    warmup_footprint_mb: total(start, "footprint_bytes") / MB,
    measured_end_footprint_mb: total(end, "footprint_bytes") / MB,
    recovery_footprint_mb: total(recovered, "footprint_bytes") / MB,
    warmup_graphics_mb: total(start, "graphics_bytes") / MB,
    recovery_graphics_mb: total(recovered, "graphics_bytes") / MB,
    slope_mb_per_min: slope(window.map((sample) => [(sample.t_s - start.t_s) / 60, total(sample, "footprint_bytes") / MB])),
  };
}

export function evaluatePolicy(summaries) {
  const checks = [];
  const missing = APPS.filter((app) => !summaries[app]);
  const native = summaries.native;
  if (native) {
    checks.push({ name: "slope", detail: `native footprint grows ${native.slope_mb_per_min.toFixed(2)} MB/min after warm-up`, limit: `below ${POLICY.slopeMbPerMinMax} MB/min`, pass: native.slope_mb_per_min < POLICY.slopeMbPerMinMax });
    const ratio = native.recovery_footprint_mb / native.warmup_footprint_mb;
    checks.push({ name: "recovery", detail: `native footprint ${native.recovery_footprint_mb.toFixed(1)} MB after recovery is ${ratio.toFixed(3)} of its warm-up ${native.warmup_footprint_mb.toFixed(1)} MB`, limit: `at most ${POLICY.recoveryRatioMax}`, pass: ratio <= POLICY.recoveryRatioMax });
  }
  const result = checks.some((check) => !check.pass) ? "fail" : missing.length > 0 ? "incomplete" : "pass";
  return { result, checks, missing };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function capture(command, args) {
  return execFileSync(command, args, { encoding: "utf8", timeout: SAMPLE_TIMEOUT_MS, stdio: ["ignore", "pipe", "pipe"] });
}

function sampleProcesses(pids, scratch) {
  const cpu = parseCpuTable(capture("ps", ["-o", "pid=,time=", "-p", pids.join(",")]));
  const json = join(scratch, "footprint.json");
  capture("footprint", ["-j", json, ...pids.flatMap((pid) => ["-p", String(pid)])]);
  const memory = parseFootprint(JSON.parse(readFileSync(json, "utf8")));
  return pids.map((pid) => {
    const used = memory.get(pid);
    if (!cpu.has(pid) || !used) throw new Error(`process ${pid} disappeared during sampling`);
    return { pid, name: used.name, cpu_s: cpu.get(pid), footprint_bytes: used.footprint_bytes, graphics_bytes: used.graphics_bytes };
  });
}

function launch(command, args, { cwd } = {}) {
  const launched = launchGroup(command, args, { cwd });
  const { child } = launched;
  const state = { child, lines: [], stdout: "", exit: null, closed: false, listeners: [] };
  let pending = "";
  child.stdout.on("data", (chunk) => { state.stdout += chunk; });
  child.stderr.on("data", (chunk) => {
    pending += chunk;
    const lines = pending.split("\n");
    pending = lines.pop();
    for (const line of lines) {
      state.lines.push(line);
      for (const listener of state.listeners) listener(line);
    }
  });
  launched.exited.then((exit) => { state.exit = exit; });
  child.on("close", () => { state.closed = true; });
  state.stop = launched.stop;
  return state;
}

function launchedProgram(state) {
  return descendants(state.child.pid, capture("ps", ["-axo", "pid=,ppid="])).slice(1);
}

async function until(condition, deadline, what) {
  while (!condition()) {
    if (Date.now() > deadline) throw new Error(`${what} did not happen in time`);
    await sleep(POLL_MS);
  }
}

async function driveAndSample({ app, state, workload, pids, scratch, log }) {
  const launched = Date.now();
  const samples = [];
  let markAt = null;
  const onLine = (line) => {
    const parsed = parseDriveLine(line);
    if (parsed?.kind === "action" && parsed.action === "measure" && markAt === null) markAt = Date.now();
  };
  state.lines.forEach(onLine);
  state.listeners.push(onLine);
  const alive = (when) => {
    if (state.exit) throw new Error(`${app} exited ${state.exit.code ?? state.exit.signal} before ${when}; last output: ${state.lines.slice(-5).join(" | ")}`);
  };
  const take = (phase) => {
    alive(`the ${phase} sample`);
    const sample = { t_s: (Date.now() - launched) / 1000, phase, processes: sampleProcesses(pids(), scratch) };
    samples.push(sample);
    log(`${app} ${phase} t=${sample.t_s.toFixed(0)}s footprint=${(total(sample, "footprint_bytes") / MB).toFixed(1)}MB graphics=${(total(sample, "graphics_bytes") / MB).toFixed(1)}MB cpu=${total(sample, "cpu_s").toFixed(1)}s`);
  };
  const markDeadline = launched + workload.warmup_min * MINUTE_MS + LAUNCH_SLACK_MS;
  let next = launched + MINUTE_MS;
  while (markAt === null) {
    alive("the measured window");
    if (Date.now() > markDeadline) throw new Error(`${app} did not start its measured window within ${(markDeadline - launched) / 1000} s of launch`);
    if (Date.now() >= next) {
      take("warmup");
      next += MINUTE_MS;
    }
    await sleep(POLL_MS);
  }
  take("measure-start");
  for (const point of sampleSchedule(workload)) {
    await until(() => Date.now() >= markAt + point.at || state.exit !== null, markAt + point.at + MINUTE_MS, `${app}'s ${point.phase} sample`);
    take(point.phase);
  }
  const end = markAt + (workload.measured_min * 60 + workload.recovery_s) * 1000;
  await until(() => state.exit !== null, end + EXIT_SLACK_MS, `${app}'s exit after recovery`);
  if (state.exit.code !== 0) throw new Error(`${app} exited ${state.exit.code ?? state.exit.signal} after the run; last output: ${state.lines.slice(-5).join(" | ")}`);
  return { app, samples, drive_log: state.lines.filter((line) => line.startsWith("drive ")), result: state.stdout.trim() || null };
}

async function measureNative({ root, binary, workloadPath, workload, scratch, cleanups, log }) {
  if (!existsSync(binary)) throw new Error(`no native binary at ${binary}; build it first: (cd desktop && cargo build --release --locked --bin minicode-native)`);
  const mock = await startMockServer(["--scenario", "demo"]);
  cleanups.push(mock.stop);
  const dataRoot = mkdtempSync(join(tmpdir(), "minicode-perf-native-"));
  cleanups.push(() => rmSync(dataRoot, { recursive: true, force: true }));
  const state = launch(binary, ["--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", dataRoot, "--drive", workloadPath]);
  cleanups.push(state.stop);
  const pids = () => launchedProgram(state);
  try {
    return await driveAndSample({ app: "native", state, workload, pids, scratch, log });
  } finally {
    await state.stop();
    await mock.stop();
  }
}

async function measureEditorOpen({ root, binary, workloadPath, workload, cleanups }) {
  if (!existsSync(binary)) throw new Error(`no release native binary at ${binary}; build minicode-native with --release first`);
  const mock = await startMockServer(["--scenario", "demo"]);
  cleanups.push(mock.stop);
  const dataRoot = mkdtempSync(join(tmpdir(), "minicode-perf-editor-"));
  cleanups.push(() => rmSync(dataRoot, { recursive: true, force: true }));
  const state = launch(binary, ["--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", dataRoot, "--drive", workloadPath]);
  cleanups.push(state.stop);
  await until(() => state.closed, Date.now() + workload.timeout_s * 1000 + LAUNCH_SLACK_MS, "native editor-open completion and timing output");
  if (state.exit.code !== 0) throw new Error(`native editor-open exited ${state.exit.code ?? state.exit.signal}: ${state.lines.slice(-5).join(" | ")}`);
  const receipts = state.lines.map(parseDriveLine).filter((line) => line?.kind === "editor-open");
  if (receipts.length !== 1) throw new Error(`native editor-open produced ${receipts.length} timing receipts, expected exactly one`);
  if (receipts[0].file_bytes !== workload.file_bytes) throw new Error(`native editor-open measured ${receipts[0].file_bytes} bytes, asked for ${workload.file_bytes}`);
  return { app: "native", metrics: receipts[0], drive_log: state.lines.filter((line) => line.startsWith("drive ")) };
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { app: { type: "string" }, workload: { type: "string" }, out: { type: "string" }, "native-bin": { type: "string" }, "dry-run": { type: "boolean" } } });
  const usage = "usage: measure.mjs --app native --workload <name> --out <report.json> [--native-bin <path>] [--dry-run]";
  if (!values.app || !values.workload || !values.out) throw new Error(usage);
  const apps = [values.app];
  if (!apps.every((app) => APPS.includes(app))) throw new Error(`--app is ${values.app}; ${usage}`);
  const workloadPath = join(here, "workloads", `${values.workload}.json`);
  if (!existsSync(workloadPath)) throw new Error(`no workload ${workloadPath}`);
  const workload = readWorkload(readFileSync(workloadPath, "utf8"), workloadPath);
  if (workload.kind === "editor-open" && values.app !== "native") throw new Error("editor-open measures the native release app only; use --app native");
  if (values["dry-run"]) {
    console.log(JSON.stringify({ app: values.app, workload, native_profile: "release", native_bin: values["native-bin"] ?? join(here, "..", "target", "release", "minicode-native"), out: values.out }, null, 2));
    return 0;
  }
  const root = execFileSync("git", ["-C", here, "rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
  const binary = values["native-bin"] ?? join(root, "desktop", "target", "release", "minicode-native");
  const scratch = mkdtempSync(join(tmpdir(), "minicode-perf-"));
  const cleanups = [() => rmSync(scratch, { recursive: true, force: true })];
  const cleanup = async () => {
    for (const step of cleanups.splice(0).reverse()) await step();
  };
  const interrupted = (signal) => {
    void cleanup().catch(() => {});
    process.exit(signal === "SIGINT" ? 130 : 143);
  };
  process.once("SIGINT", interrupted);
  process.once("SIGTERM", interrupted);
  const log = (line) => console.log(line);
  const series = {};
  try {
    for (const app of apps) {
      const context = { root, binary, workloadPath, workload, scratch, cleanups, log };
      series[app] = workload.kind === "editor-open" ? await measureEditorOpen(context) : await measureNative(context);
    }
  } finally {
    await cleanup();
  }
  mkdirSync(dirname(values.out), { recursive: true });
  const source = {
    revision: execFileSync("git", ["-C", root, "rev-parse", "HEAD"], { encoding: "utf8" }).trim(),
    dirty: execFileSync("git", ["-C", root, "status", "--porcelain"], { encoding: "utf8" }).trim() !== "",
    native_bin: series.native ? { path: binary, sha256: createHash("sha256").update(readFileSync(binary)).digest("hex") } : null,
  };
  if (workload.kind === "editor-open") {
    writeFileSync(values.out, `${JSON.stringify({ workload: values.workload, workload_plan: workload, source, native_profile: "release", metrics: series.native.metrics, policy: null, series }, null, 2)}\n`);
    console.log(`editor-open: first paint ${series.native.metrics.first_paint_ms} ms; highlighting complete ${series.native.metrics.highlight_complete_ms} ms`);
    return 0;
  }
  const summaries = Object.fromEntries(Object.entries(series).map(([app, data]) => [app, summarize(data)]));
  const policy = evaluatePolicy(summaries);
  writeFileSync(values.out, `${JSON.stringify({ workload: values.workload, workload_plan: workload, source, policy_limits: POLICY, policy, summaries, series }, null, 2)}\n`);
  for (const check of policy.checks) console.log(`${check.pass ? "ok" : "FAIL"} ${check.name}: ${check.detail} (${check.limit})`);
  if (policy.missing.length > 0) console.log(`missing: ${policy.missing.join(", ")} series`);
  console.log(`policy: ${policy.result}`);
  return policy.result === "pass" ? 0 : 1;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      console.error(`measure: ${error.message}`);
      process.exit(1);
    },
  );
}
