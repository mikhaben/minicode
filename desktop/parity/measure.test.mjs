import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { descendants, evaluatePolicy, parseCpuSeconds, parseCpuTable, parseDriveLine, parseFootprint, readWorkload, sampleSchedule, summarize } from "./measure.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const MB = 1024 * 1024;
const switchSend = readFileSync(join(here, "workloads", "switch-send.json"), "utf8");

test("the checked-in switch-send workload is the plan's", () => {
  assert.deepEqual(readWorkload(switchSend), { sessions: 8, switch_every_s: 20, send_every_s: 2, warmup_min: 2, measured_min: 10, close_sessions_at_end: true, recovery_s: 60, approvals: "allow" });
});

test("the editor-open workload admits the measured seven MiB input and rejects invalid fields", () => {
  const value = readWorkload(readFileSync(join(here, "workloads", "editor-open.json"), "utf8"));
  assert.deepEqual(value, { kind: "editor-open", file_bytes: 7 * MB, timeout_s: 120 });
  assert.throws(() => readWorkload(JSON.stringify({ ...value, file_bytes: 0 })), /file_bytes/);
  assert.throws(() => readWorkload(JSON.stringify({ ...value, timeout_s: -1 })), /timeout_s/);
  assert.throws(() => readWorkload(JSON.stringify({ ...value, typo: 1 })), /unknown field typo/);
});

test("editor-open timing receipts require real paint, highlighting and a release profile", () => {
  const line = "drive action=editor_open first_paint_ms=12.5 highlight_complete_ms=5.25 file_bytes=7340032 language=typescript profile=release";
  assert.deepEqual(parseDriveLine(line), { kind: "editor-open", first_paint_ms: 12.5, highlight_complete_ms: 5.25, file_bytes: 7 * MB, language: "typescript", profile: "release" });
  assert.throws(() => parseDriveLine(line.replace("profile=release", "profile=debug")), /release/);
  assert.throws(() => parseDriveLine(line.replace("first_paint_ms=12.5 ", "")), /first_paint_ms/);
});

test("editor-open dry-run parses without launching tools or creating its output", () => {
  const root = mkdtempSync(join(tmpdir(), "editor-open-arguments-"));
  const out = join(root, "never-written.json");
  const args = [join(here, "measure.mjs"), "--app", "native", "--workload", "editor-open", "--out", out, "--native-bin", "/does-not-exist/release/minicode-native", "--dry-run"];
  try {
    const result = spawnSync(process.execPath, args, { encoding: "utf8", env: { ...process.env, PATH: "/no-tools" } });
    assert.equal(result.status, 0, result.stderr);
    const parsed = JSON.parse(result.stdout);
    assert.equal(parsed.workload.kind, "editor-open");
    assert.equal(parsed.native_profile, "release");
    assert.equal(existsSync(out), false);
    const invalid = spawnSync(process.execPath, args.map(value => value === "native" ? "both" : value), { encoding: "utf8" });
    assert.notEqual(invalid.status, 0);
    assert.match(invalid.stderr, /--app.*native/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test("a workload with an unknown, missing or out-of-range field is refused by name", () => {
  const plan = JSON.parse(switchSend);
  assert.throws(() => readWorkload(JSON.stringify({ ...plan, sesions: 8 })), /unknown field sesions/);
  const { recovery_s: _, ...missing } = plan;
  assert.throws(() => readWorkload(JSON.stringify(missing)), /lacks recovery_s/);
  assert.throws(() => readWorkload(JSON.stringify({ ...plan, approvals: "deny" })), /approvals is "deny"/);
  assert.throws(() => readWorkload(JSON.stringify({ ...plan, sessions: 0 })), /sessions is 0/);
  assert.throws(() => readWorkload(JSON.stringify({ ...plan, measured_min: 0 })), /measured window above 0/);
});

test("ps CPU times read in every width ps prints", () => {
  assert.equal(parseCpuSeconds("0:07.79"), 7.79);
  assert.equal(parseCpuSeconds("12:03.50"), 723.5);
  assert.equal(parseCpuSeconds("1:02:03.00"), 3723);
  assert.equal(parseCpuSeconds("2-01:00:00.00"), 176_400);
  assert.throws(() => parseCpuSeconds("7.79"), /expected/);
  assert.deepEqual(parseCpuTable("  101   0:01.50\n 2020 1:00:00.00\n"), new Map([[101, 1.5], [2020, 3600]]));
});

test("footprint graphics sums every graphics category in bytes", () => {
  const report = {
    "bytes per unit": 1,
    processes: [{ pid: 7, name: "minicode-native", footprint: 300 * MB, categories: {
      "IOAccelerator (graphics)": { dirty: 10 * MB },
      "Owned physical footprint (unmapped) (graphics)": { dirty: 40 * MB },
      "Owned physical footprint (unmapped)": { dirty: 99 * MB },
      MALLOC_SMALL: { dirty: 150 * MB },
    } }],
  };
  assert.deepEqual(parseFootprint(report).get(7), { name: "minicode-native", footprint_bytes: 300 * MB, graphics_bytes: 50 * MB });
});

test("native drive lines yield the measure mark", () => {
  assert.deepEqual(parseDriveLine("drive unix_ms=1 elapsed_ms=120000 action=measure"), { kind: "action", action: "measure" });
  assert.deepEqual(parseDriveLine("drive action=measure"), { kind: "action", action: "measure" });
  assert.deepEqual(parseDriveLine("drive unix_ms=1 elapsed_ms=2 action=send number=1 session=s1"), { kind: "action", action: "send" });
  assert.equal(parseDriveLine("warning: action=measure"), null);
});

test("a native app's processes are its whole tree", () => {
  assert.deepEqual(descendants(10, "  10 1\n  11 10\n  12 11\n  13 1\n"), [10, 11, 12]);
});

test("the switch-send schedule samples each measured minute and ends just before the app exits", () => {
  const points = sampleSchedule(readWorkload(switchSend));
  assert.equal(points.filter((point) => point.phase === "measured").length, 9);
  assert.deepEqual(points.at(-2), { at: 600_000, phase: "measured-end" });
  assert.deepEqual(points.at(-1), { at: 658_000, phase: "recovery-end" });
});

const CYCLED = ["session-2", "session-rich"];

function series(app, { cpuPerMin, startMb, slopeMb, recoveryMb, sessions = CYCLED }) {
  const sample = (phase, minute, mb, cpu) => ({ t_s: 120 + minute * 60, phase, processes: [{ pid: 1, name: app, cpu_s: cpu, footprint_bytes: mb * MB, graphics_bytes: 0 }] });
  const samples = [sample("warmup", -1, startMb, 0), sample("measure-start", 0, startMb, 10)];
  for (let minute = 1; minute < 10; minute++) samples.push(sample("measured", minute, startMb + slopeMb * minute, 10 + cpuPerMin * minute));
  samples.push(sample("measured-end", 10, startMb + slopeMb * 10, 10 + cpuPerMin * 10));
  samples.push(sample("recovery-end", 11, recoveryMb, 10 + cpuPerMin * 10));
  const drive_log = app === "native" ? sessions.map((session, index) => `drive unix_ms=1 elapsed_ms=1 action=switch index=${index} session=${session}`) : [];
  return { app, samples, drive_log };
}


test("a lean, flat native run that returns to its warm-up size passes", () => {
  const native = summarize(series("native", { cpuPerMin: 6, startMb: 200, slopeMb: 1, recoveryMb: 205 }));
  assert.equal(native.cpu_s_per_min, 6);
  assert.ok(Math.abs(native.slope_mb_per_min - 1) < 1e-9);
  assert.equal(evaluatePolicy({ native }).result, "pass");
});

test("each policy limit fails on its own", () => {
  const failing = (shape) => evaluatePolicy({ native: summarize(series("native", { cpuPerMin: 6, startMb: 200, slopeMb: 1, recoveryMb: 205, ...shape })) }).checks.filter((check) => !check.pass).map((check) => check.name);
  assert.deepEqual(failing({ slopeMb: 5 }), ["slope"]);
  assert.deepEqual(failing({ recoveryMb: 221 }), ["recovery"]);
});

test("a native-only report evaluates memory without claiming a React CPU comparison", () => {
  const native = summarize(series("native", { cpuPerMin: 6, startMb: 200, slopeMb: 1, recoveryMb: 205 }));
  const policy = evaluatePolicy({ native });
  assert.equal(policy.result, "pass");
  assert.deepEqual(policy.missing, []);
  assert.deepEqual(policy.checks.map(check => check.name), ["slope", "recovery"]);
  assert.equal(evaluatePolicy({}).result, "incomplete");
});

test("a series without its measured window is refused by name", () => {
  const broken = series("native", { cpuPerMin: 6, startMb: 200, slopeMb: 1, recoveryMb: 205 });
  broken.samples = broken.samples.filter((sample) => sample.phase !== "recovery-end");
  assert.throws(() => summarize(broken), /native has no recovery-end sample/);
});

test("a native report retains every visited session in order", () => {
  const native = summarize(series("native", { cpuPerMin: 6, startMb: 200, slopeMb: 1, recoveryMb: 205, sessions: ["session-4", "session-7", "session-4"] }));
  assert.deepEqual(native.visited, ["session-4", "session-7", "session-4"]);
});
