import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { BASELINE_REVISION, captureStates, flatPath, loadParity, VIEWPORT, withReactApps } from "./capture-baseline.mjs";
import { compareFlat, flatIndex } from "./compare.mjs";
import { runGroup } from "../scripts/process-group.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const NATIVE = join(here, "..");
export const STYLE_STATES_PATH = join(here, "style-states.json");
const WINDOW_PROBE = join(here, "harness", "windows.swift");
const CAPTURE_TEST = "parity_capture::captures_the_requested_state";
const BUILD_MS = 3_600_000;
const NATIVE_CAPTURE_MS = 180_000;
const PROBE_INTERVAL_MS = 500;
const TARGETS = {
  minicode: { args: ["-p", "minicode-native", "--test", "parity_capture"], matches: (target) => target.name === "parity_capture" && target.kind.includes("test") },
  minibot: { args: ["-p", "minibot-native", "--bin", "minibot-native"], matches: (target) => target.name === "minibot-native" && target.kind.includes("bin") },
};

export function loadStyleStates(states, path = STYLE_STATES_PATH) {
  const { surfaces, masks, ...extra } = JSON.parse(readFileSync(path, "utf8"));
  if (Object.keys(extra).length) throw new Error(`style-states.json has unknown fields ${Object.keys(extra).join(", ")}`);
  const seen = new Set();
  const picked = [];
  for (const [surface, ids] of Object.entries(surfaces)) {
    if (!Array.isArray(ids) || !ids.length) throw new Error(`style-states.json surface ${surface} must list state ids`);
    for (const id of ids) {
      if (seen.has(id)) throw new Error(`style-states.json lists ${id} twice`);
      seen.add(id);
      const state = states.find((candidate) => candidate.id === id && candidate.platform === "macos");
      if (!state) throw new Error(`style-states.json surface ${surface} names ${id}, which states.json has no macOS state for`);
      if (state.deferred) throw new Error(`style-states.json surface ${surface} names ${id}, which states.json defers to phase ${state.deferred.phase}`);
      if (!masks[state.app]) throw new Error(`style-states.json has no masks for ${state.app}`);
      picked.push({ state, surface });
    }
  }
  return { picked, masks };
}

export function capturedExecutables(stdout) {
  const found = {};
  for (const line of stdout.split("\n")) {
    if (!line.startsWith("{")) continue;
    const message = JSON.parse(line);
    if (message.reason !== "compiler-artifact" || !message.executable || !message.profile?.test) continue;
    for (const [app, { matches }] of Object.entries(TARGETS)) if (matches(message.target)) found[app] = message.executable;
  }
  return found;
}

async function buildNative(apps, log) {
  const executables = {};
  for (const app of apps) {
    const result = await runGroup("cargo", ["test", "--locked", "--no-run", "--message-format=json-render-diagnostics", ...TARGETS[app].args], { cwd: NATIVE, env: { ...process.env, CARGO_INCREMENTAL: "0" }, timeoutMs: BUILD_MS });
    if (result.code !== 0) throw new Error(`cannot build the ${app} capture test: ${result.stderr.trim().split("\n").slice(-5).join(" ")}`);
    const found = capturedExecutables(result.stdout)[app];
    if (!found) throw new Error(`cargo built no ${app} capture test executable`);
    executables[app] = found;
    log(`built ${app} capture test ${found}`);
  }
  return executables;
}

function descendants(root, table) {
  const children = new Map();
  for (const line of table.trim().split("\n")) {
    const [pid, ppid] = line.trim().split(/\s+/).map(Number);
    if (!children.has(ppid)) children.set(ppid, []);
    children.get(ppid).push(pid);
  }
  const found = new Set([root]);
  const stack = [root];
  while (stack.length) for (const child of children.get(stack.pop()) ?? []) if (!found.has(child)) { found.add(child); stack.push(child); }
  return found;
}

export function onDisplay({ X, Y, Width, Height }, displays) {
  return displays.some((display) => X < display.X + display.Width && X + Width > display.X && Y < display.Y + display.Height && Y + Height > display.Y);
}

export function ownWindows({ windows, displays }, table, root = process.pid) {
  const ours = descendants(root, table);
  return windows.filter((window) => ours.has(window.pid)).map((window) => ({ ...window, shown: onDisplay(window.bounds, displays) }));
}

export async function prepareWindowProbe(cache, { source = WINDOW_PROBE, run = runGroup } = {}) {
  const hash = createHash("sha256").update(readFileSync(source)).digest("hex");
  mkdirSync(cache, { recursive: true });
  const probe = join(cache, `windows-probe-${hash}`);
  const cached = existsSync(probe);
  if (!cached) {
    const building = mkdtempSync(join(cache, "build-"));
    try {
      const compiled = join(building, "windows-probe");
      const built = await run("xcrun", ["swiftc", "-O", source, "-o", compiled], { timeoutMs: 300_000 });
      if (built.code !== 0) throw new Error(`cannot build the window probe: ${built.stderr.trim()}`);
      renameSync(compiled, probe);
    } finally {
      rmSync(building, { recursive: true, force: true });
    }
  }
  const started = performance.now();
  const warm = await run(probe, [], { timeoutMs: 300_000 });
  if (warm.code !== 0) throw new Error(`cannot warm the window probe: ${warm.stderr.trim()}`);
  return { probe, cached, warmupMs: performance.now() - started };
}

async function watchWindows() {
  const { probe, cached, warmupMs } = await prepareWindowProbe(join(tmpdir(), "minicode-parity-window-probes", process.arch));
  const watch = { polls: 0, seen: [], offDisplay: new Set(), stopped: false, maxProbeMs: 0 };
  const loop = (async () => {
    while (!watch.stopped) {
      const started = performance.now();
      const [listed, table] = await Promise.all([runGroup(probe, [], { timeoutMs: 10_000 }), runGroup("ps", ["-A", "-o", "pid=,ppid="], { timeoutMs: 10_000 })]);
      const elapsed = performance.now() - started;
      watch.maxProbeMs = Math.max(watch.maxProbeMs, elapsed);
      if (listed.code !== 0 || table.code !== 0) throw new Error(`the window probe failed during ${watch.during} after ${elapsed.toFixed(1)} ms (${listed.stdout.length} output bytes): ${listed.stderr.trim()} ${table.stderr.trim()}`);
      watch.polls++;
      for (const window of ownWindows(JSON.parse(listed.stdout), table.stdout)) {
        if (window.shown) watch.seen.push({ ...window, at: new Date().toISOString(), during: watch.during });
        else watch.offDisplay.add(`${window.owner} ${window.pid} at ${window.bounds.X},${window.bounds.Y} ${window.bounds.Width}x${window.bounds.Height} during ${watch.during}`);
      }
      await new Promise((done) => setTimeout(done, PROBE_INTERVAL_MS));
    }
  })();
  return {
    watch,
    during: (what) => { watch.during = what; },
    stop: async () => { watch.stopped = true; await loop; return { polls: watch.polls, seen: watch.seen, offDisplay: [...watch.offDisplay], maxProbeMs: watch.maxProbeMs, cached, warmupMs }; },
  };
}

async function captureNative({ state, executable, out }) {
  rmSync(out, { force: true });
  mkdirSync(dirname(out), { recursive: true });
  const result = await runGroup(executable, ["--ignored", "--exact", CAPTURE_TEST, "--nocapture", "--test-threads", "1"], { cwd: join(NATIVE, "apps", state.app), env: { ...process.env, MINICODE_PARITY_STATE: state.id, MINICODE_PARITY_OUT: out }, timeoutMs: NATIVE_CAPTURE_MS });
  return { code: result.code ?? 1, log: `${result.stdout}\n${result.stderr}` };
}

function gitRevision() {
  const head = execFileSync("git", ["-C", here, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  const dirty = execFileSync("git", ["-C", here, "status", "--porcelain", "--", "desktop"], { encoding: "utf8" }).trim() !== "";
  return dirty ? `${head}+dirty` : head;
}

export function namedRegions(state, families) {
  return state.family ? families[state.family].regions.map(({ name, rect }) => ({ name, rect })) : [];
}

function compareState({ out, state, surface, masks, families }) {
  return compareFlat({
    state: state.id,
    surface,
    baselinePath: flatPath(join(out, "react"), state),
    noEffectsPath: flatPath(join(out, "react"), state, ".noeffects"),
    nativePath: join(out, "native", `${state.id}.png`),
    diffPath: join(out, "diff", `${state.id}.png`),
    masks: masks[state.app],
    named: namedRegions(state, families),
  });
}

function writeReport(out, results, meta) {
  const surfaces = {};
  for (const entry of results) (surfaces[entry.surface] ??= []).push(entry);
  const report = { generated_at: new Date().toISOString(), ...meta, viewport: VIEWPORT, scale: 2, surfaces };
  writeFileSync(join(out, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  writeFileSync(join(out, "index.md"), flatIndex(report));
  return report;
}

export function recompareFlat(dir) {
  const out = resolve(dir);
  const previous = JSON.parse(readFileSync(join(out, "report.json"), "utf8"));
  const { families, states } = loadParity();
  const { picked, masks } = loadStyleStates(states);
  const compared = new Set(Object.values(previous.surfaces).flat().map((entry) => entry.state));
  const results = picked.filter(({ state }) => compared.has(state.id)).map(({ state, surface }) => compareState({ out, state, surface, masks, families }));
  const { surfaces, generated_at, viewport, scale, ...meta } = previous;
  return writeReport(out, results, meta);
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { out: { type: "string" }, states: { type: "string" }, rev: { type: "string", default: BASELINE_REVISION } } });
  if (!values.out) throw new Error("usage: style.mjs --out <dir> [--states <id,…>] [--rev <revision>]");
  if (process.platform !== "darwin") throw new Error("the style capture renders through Metal and WebKit on macOS; this is " + process.platform);
  const out = resolve(values.out);
  const { families, states } = loadParity();
  const { picked: all, masks } = loadStyleStates(states);
  const only = values.states?.split(",").map((id) => id.trim()).filter(Boolean);
  const unknown = (only ?? []).filter((id) => !all.some(({ state }) => state.id === id));
  if (unknown.length) throw new Error(`not in style-states.json: ${unknown.join(", ")}`);
  const picked = only ? all.filter(({ state }) => only.includes(state.id)) : all;
  mkdirSync(out, { recursive: true });
  const reactOut = join(out, "react");
  const log = (line) => console.log(line);
  const apps = [...new Set(picked.map(({ state }) => state.app))];
  const watcher = await watchWindows();
  const failures = [];
  let reactRev;
  let windows;
  const results = [];
  try {
    watcher.during("native build");
    const executables = await buildNative(apps, log);
    watcher.during("react");
    await withReactApps({ rev: values.rev, apps }, async ({ origins, rev }) => {
      reactRev = rev;
      const failed = await captureStates({ states: picked.map(({ state }) => state), out: reactOut, origins, flat: true, log });
      failures.push(...failed.map((line) => `react ${line}`));
    });
    for (const { state, surface } of picked) {
      watcher.during(`native ${state.id}`);
      const nativePath = join(out, "native", `${state.id}.png`);
      const captured = await captureNative({ state, executable: executables[state.app], out: nativePath });
      mkdirSync(join(out, "logs"), { recursive: true });
      writeFileSync(join(out, "logs", `${state.id}.log`), captured.log);
      if (captured.code !== 0) failures.push(`native ${state.id}: exited ${captured.code}: ${captured.log.split("\n").filter((line) => line.includes("panicked") || line.includes("assert")).slice(0, 2).join(" ") || "see the log"}`);
      else log(`captured native ${state.app}/${state.id}`);
      const entry = compareState({ out, state, surface, masks, families });
      if (captured.code !== 0 && entry.result === "missing") entry.reason = `${entry.reason}; the capture test exited ${captured.code}, log ${join(out, "logs", `${state.id}.log`)}`;
      results.push(entry);
    }
  } finally {
    windows = await watcher.stop();
  }
  writeReport(out, results, { react_rev: reactRev, native_rev: gitRevision(), window_polls: windows.polls, windows_seen: windows.seen, windows_off_display: windows.offDisplay, window_probe_max_ms: windows.maxProbeMs, window_probe_cached: windows.cached, window_probe_warmup_ms: windows.warmupMs });
  const captured = results.filter((entry) => entry.result !== "missing").length;
  for (const failure of failures) console.error(`failed ${failure}`);
  console.log(`style: ${captured} of ${results.length} states compared; ${windows.polls} window polls, ${windows.seen.length} windows of ours on a display, ${windows.offDisplay.length} off every display; report ${join(out, "index.md")}`);
  if (windows.seen.length) console.error(`style: a window appeared on screen: ${JSON.stringify(windows.seen[0])}`);
  if (failures.length || windows.seen.length || captured < results.length) process.exit(1);
}

if (process.argv[1] && process.argv[1] !== "-" && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`style: ${error.message}`);
    process.exit(1);
  });
}
