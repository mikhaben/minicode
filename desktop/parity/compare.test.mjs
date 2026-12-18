import assert from "node:assert/strict";
import { launchGroup } from "../scripts/process-group.mjs";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { after, test } from "node:test";
import { PNG } from "pngjs";
import { compareImages, loadApprovals, mockCommand, mockServing, notAccepted, runCompare, skipFailures, startMockServer } from "./compare.mjs";

const fixtures = join(dirname(fileURLToPath(import.meta.url)), "fixtures");
const scratch = mkdtempSync(join(tmpdir(), "native-parity-compare-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

const sha256 = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");
const state = (id) => ({ id, app: "minicode", platform: "macos", composition: "native-glass", url: "/?scenario=demo", actions: [], expect: "body", viewport: [1440, 900] });

function setup(name, captures) {
  const root = join(scratch, name);
  const baseline = join(root, "baseline", "macos");
  mkdirSync(join(baseline, "native-glass", "minicode"), { recursive: true });
  const nativeBin = join(root, "fake-native");
  const sources = join(root, "sources.json");
  const calls = join(root, "calls.log");
  writeFileSync(sources, JSON.stringify(captures));
  writeFileSync(nativeBin, `#!${process.execPath}
const fs = require("node:fs");
const args = process.argv.slice(2);
const value = (name) => args[args.indexOf(name) + 1];
fs.appendFileSync(${JSON.stringify(calls)}, JSON.stringify(args) + "\\n");
const source = JSON.parse(fs.readFileSync(${JSON.stringify(sources)}, "utf8"))[value("--screenshot")];
if (!source) process.exit(3);
fs.copyFileSync(source, value("--out"));
`);
  chmodSync(nativeBin, 0o755);
  const stopped = [];
  const startMock = async (args) => ({ url: "ws://127.0.0.1:9/ws", ticket: "ab12", stop: () => stopped.push(args) });
  const putBaseline = (id, source) => copyFileSync(source, join(baseline, "native-glass", "minicode", `${id}.png`));
  const compare = (ids, approvals = [], { family, families } = {}) => runCompare({ app: "minicode", nativeBin, baseline, stateIds: ids, out: join(root, "out"), states: ids.map((id) => ({ ...state(id), family })), families, approvals, startMock });
  return { compare, putBaseline, calls, stopped, out: join(root, "out") };
}

test("an identical pair is the same, and the native binary gets the mock url, ticket and an isolated data root", async () => {
  const run = setup("identical", { "minicode-a": join(fixtures, "base.png") });
  run.putBaseline("minicode-a", join(fixtures, "base.png"));
  const report = await run.compare(["minicode-a"]);
  assert.equal(report.results[0].result, "same");
  assert.equal(report.results[0].diff_ratio, 0);
  const [args] = readFileSync(run.calls, "utf8").trim().split("\n").map((line) => JSON.parse(line));
  assert.deepEqual(args.slice(0, 2), ["--screenshot", "minicode-a"]);
  assert.equal(args[args.indexOf("--mock-url") + 1], "ws://127.0.0.1:9/ws");
  assert.equal(args[args.indexOf("--ticket") + 1], "ab12");
  assert.equal(args[args.indexOf("--data-root") + 1], join(run.out, "data", "minicode-a"));
  assert.deepEqual(run.stopped, [["--scenario", "demo"]]);
  assert.deepEqual(JSON.parse(readFileSync(join(run.out, "report.json"), "utf8")).results.map((entry) => entry.result), ["same"]);
});

test("a pair shifted by one pixel is unapproved and leaves a diff image", async () => {
  const run = setup("shifted", { "minicode-a": join(fixtures, "shifted-1px.png") });
  run.putBaseline("minicode-a", join(fixtures, "base.png"));
  const [entry] = (await run.compare(["minicode-a"])).results;
  assert.equal(entry.result, "unapproved");
  assert.ok(entry.diff_ratio > 0);
  assert.ok(existsSync(entry.diff));
});

test("an approved pair passes only while both digests match the approval", async () => {
  const approval = { state: "minicode-a", baseline_sha256: sha256(join(fixtures, "base.png")), native_sha256: sha256(join(fixtures, "shifted-1px.png")), approved_by: "parent", note: "raster-only" };
  const approved = setup("approved", { "minicode-a": join(fixtures, "shifted-1px.png") });
  approved.putBaseline("minicode-a", join(fixtures, "base.png"));
  assert.equal((await approved.compare(["minicode-a"], [approval])).results[0].result, "approved");
  const drifted = setup("drifted", { "minicode-a": join(fixtures, "shifted-2px.png") });
  drifted.putBaseline("minicode-a", join(fixtures, "base.png"));
  assert.equal((await drifted.compare(["minicode-a"], [approval])).results[0].result, "unapproved");
  const otherState = setup("other-state", { "minicode-a": join(fixtures, "shifted-1px.png") });
  otherState.putBaseline("minicode-a", join(fixtures, "base.png"));
  assert.equal((await otherState.compare(["minicode-a"], [{ ...approval, state: "minicode-b" }])).results[0].result, "unapproved");
});

test("a missing capture or a missing baseline is reported as missing", async () => {
  const run = setup("missing", { "minicode-b": join(fixtures, "base.png") });
  run.putBaseline("minicode-a", join(fixtures, "base.png"));
  const report = await run.compare(["minicode-a", "minicode-b"]);
  assert.deepEqual(report.results.map((entry) => entry.result), ["missing", "missing"]);
  assert.match(report.results[0].reason, /no native capture .* exited 3/);
  assert.match(report.results[1].reason, /no baseline at/);
});

test("a capture of another size is unapproved whatever the approvals say", async () => {
  const smaller = join(scratch, "smaller.png");
  writeFileSync(smaller, PNG.sync.write(new PNG({ width: 8, height: 12 })));
  const run = setup("dimensions", { "minicode-a": smaller });
  run.putBaseline("minicode-a", join(fixtures, "base.png"));
  const approval = { state: "minicode-a", baseline_sha256: sha256(join(fixtures, "base.png")), native_sha256: sha256(smaller), approved_by: "owner", note: "x" };
  const [entry] = (await run.compare(["minicode-a"], [approval])).results;
  assert.equal(entry.result, "unapproved");
  assert.match(entry.reason, /dimensions differ: baseline 16x12, native 8x12/);
});

test("approvals need both digests, a known approver and a note", () => {
  const digest = "a".repeat(64);
  assert.equal(loadApprovals("").length, 0);
  assert.equal(loadApprovals(`[[approval]]\nstate = "s"\nbaseline_sha256 = "${digest}"\nnative_sha256 = "${digest}"\napproved_by = "owner"\nnote = "font hinting"\n`).length, 1);
  assert.throws(() => loadApprovals(`[[approval]]\nstate = "s"\nbaseline_sha256 = "${digest}"\nnative_sha256 = "${digest}"\napproved_by = "worker"\nnote = "n"\n`), /approved_by must be parent or owner/);
  assert.throws(() => loadApprovals(`[[approval]]\nstate = "s"\nbaseline_sha256 = "abc"\nnative_sha256 = "${digest}"\napproved_by = "parent"\nnote = "n"\n`), /baseline_sha256 must be a sha256/);
});

test("each state starts the mock server its URL names", () => {
  assert.deepEqual(mockServing({ app: "minicode", url: "/?scenario=stress&view=files-stress" }), { args: ["--scenario", "stress"] });
  assert.deepEqual(mockServing({ app: "minicode", url: "/quick-composer.html" }), { args: ["--scenario", "demo"] });
  assert.deepEqual(mockServing({ app: "minibot", url: "/?source=host-mock&state=local-refused&open=settings:machines" }), { args: ["--minibot", "local-refused"] });
  assert.deepEqual(mockServing({ app: "minibot", url: "/?source=host-mock&state=agents" }), { args: ["--minibot", "agents"] });
});

const OVERLAY_STATES = ["subagents-many", "agent-status-working", "background-opencode"];

test("each MiniBot overlay family starts the mock server with its world", async () => {
  const run = setup("overlays", {});
  const started = [];
  const states = OVERLAY_STATES.map((world) => ({ ...state(`minibot-${world}`), app: "minibot", url: `/?source=host-mock&state=${world}` }));
  const report = await runCompare({ app: "minibot", nativeBin: join(scratch, "no-binary"), baseline: join(scratch, "overlays", "baseline", "macos"), stateIds: "all", out: run.out, states, approvals: [], startMock: async (args) => { started.push(args); return { url: "ws://127.0.0.1:9/ws", ticket: "ab12", stop: () => {} }; } });
  assert.deepEqual(started, OVERLAY_STATES.map((world) => ["--minibot", world]));
  assert.equal(report.results.some((entry) => entry.result === "skipped"), false);
});

const demo = (deferred) => ({ ...state("minibot-demo"), app: "minibot", url: "/?scenario=needs-you", ...(deferred ? { deferred } : {}) });
const runDemo = async (name, deferred) => {
  const run = setup(name, {});
  return await runCompare({ app: "minibot", nativeBin: join(scratch, "no-binary"), baseline: join(scratch, name, "baseline", "macos"), stateIds: "all", out: run.out, states: [demo(deferred)], approvals: [], startMock: async () => assert.fail("a skipped state started the mock server") });
};

test("a skipped state that is not deferred fails the phase and is named", async () => {
  const report = await runDemo("undeferred");
  assert.deepEqual(report.results.map((entry) => entry.result), ["skipped"]);
  assert.match(report.results[0].reason, /in-process demo, which has no mock-server equivalent/);
  const failures = skipFailures(report.results, 2);
  assert.equal(failures.length, 1);
  assert.match(failures[0], /^parity: skipped state minibot-demo is not deferred past phase 2: .*in-process demo/);
  assert.deepEqual(report.deferred, []);
});

test("a skipped state deferred past the phase passes it and is listed as deferred, outside the phase counts", async () => {
  const deferred = { phase: 5, reason: "fixture demo" };
  const report = await runDemo("deferred", deferred);
  assert.deepEqual(skipFailures(report.results, 2), []);
  assert.deepEqual(report.deferred, [{ state: "minibot-demo", ...deferred }]);
  assert.equal(report.phases[0].of, 0);
  assert.equal(skipFailures(report.results, 5).length, 1);
});

test("a state deferred to the phase being checked fails it", async () => {
  const report = await runDemo("deferred-now", { phase: 2, reason: "later" });
  assert.equal(skipFailures(report.results, 2).length, 1);
});

test("the mock world's overlay families are all served, so none is skipped", () => {
  const source = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../packages/minibot/src/mockWorld.ts"), "utf8");
  const declared = /export const MOCK_WORLD_OVERLAY_FAMILIES = (\[[^\]]*\]) as const;/.exec(source);
  assert.ok(declared, "packages/minibot/src/mockWorld.ts no longer declares MOCK_WORLD_OVERLAY_FAMILIES as a literal array");
  for (const family of JSON.parse(declared[1])) {
    assert.deepEqual(mockServing({ app: "minibot", url: `/?source=host-mock&state=${family}` }), { args: ["--minibot", family] });
  }
});

const SHELL = { shell: { regions: [{ name: "feed", phase: 1, rect: [400, 0, 1040, 900] }, { name: "rail", phase: 2, rect: [0, 0, 400, 900] }] } };

function viewportImage(name, paint = () => {}) {
  const png = new PNG({ width: 144, height: 90 });
  for (let pixel = 0; pixel < png.width * png.height; pixel += 1) png.data.set([24, 24, 27, 255], pixel * 4);
  paint(png);
  const path = join(scratch, `${name}.png`);
  writeFileSync(path, PNG.sync.write(png));
  return path;
}

const railChanged = () => viewportImage("rail-changed", (png) => png.data.set([200, 40, 40, 255], (10 * png.width + 5) * 4));

test("a later-phase region that differs leaves the state accepted for phase 1 only", async () => {
  const run = setup("later-phase", { "minicode-a": railChanged() });
  run.putBaseline("minicode-a", viewportImage("plain"));
  const report = await run.compare(["minicode-a"], [], { family: "shell", families: SHELL });
  const [entry] = report.results;
  assert.equal(entry.result, "unapproved");
  assert.deepEqual(entry.regions.map(({ name, phase, result }) => [name, phase, result]), [["feed", 1, "same"], ["rail", 2, "unapproved"], ["window", 5, "unapproved"]]);
  assert.equal(entry.accepted_through, 1);
  assert.match(entry.reason, /unapproved regions: rail, window/);
  assert.deepEqual(report.phases.map(({ phase, accepted, of }) => [phase, accepted, of]), [[1, 1, 1], [2, 0, 1], [3, 0, 1], [4, 0, 1], [5, 0, 1]]);
  assert.deepEqual(notAccepted(report.results, 1), []);
  assert.deepEqual(notAccepted(report.results, 2).map((item) => item.state), ["minicode-a"]);
});

test("a phase-1 region that differs leaves the state accepted for no phase, even when later regions match", async () => {
  const run = setup("phase-one", { "minicode-a": viewportImage("feed-changed", (png) => png.data.set([200, 40, 40, 255], (10 * png.width + 100) * 4)) });
  run.putBaseline("minicode-a", viewportImage("plain"));
  const [entry] = (await run.compare(["minicode-a"], [], { family: "shell", families: SHELL })).results;
  assert.deepEqual(entry.regions.map(({ name, result }) => [name, result]), [["feed", "unapproved"], ["rail", "same"], ["window", "unapproved"]]);
  assert.equal(entry.accepted_through, 0);
});

test("a region approval accepts that region only, and the whole-pair approval accepts the window", async () => {
  const native = railChanged();
  const plain = viewportImage("plain");
  const digests = { state: "minicode-a", baseline_sha256: sha256(plain), native_sha256: sha256(native), approved_by: "parent", note: "rail is phase 2" };
  const run = setup("region-approval", { "minicode-a": native });
  run.putBaseline("minicode-a", plain);
  const byRegion = (await run.compare(["minicode-a"], [{ ...digests, region: "rail" }], { family: "shell", families: SHELL })).results[0];
  assert.deepEqual(byRegion.regions.map(({ name, result }) => [name, result]), [["feed", "same"], ["rail", "approved"], ["window", "unapproved"]]);
  assert.equal(byRegion.accepted_through, 4);
  assert.equal(byRegion.result, "unapproved");
  const whole = (await run.compare(["minicode-a"], [digests], { family: "shell", families: SHELL })).results[0];
  assert.equal(whole.result, "approved");
  assert.equal(whole.accepted_through, 5);
  await assert.rejects(run.compare(["minicode-a"], [{ ...digests, region: "sidebar" }], { family: "shell", families: SHELL }), /approval for minicode-a names region sidebar, which that state does not have/);
});

test("a state without a family is judged as one window region at phase 1", async () => {
  const run = setup("no-family", { "minicode-a": join(fixtures, "base.png"), "minicode-b": join(fixtures, "shifted-1px.png") });
  run.putBaseline("minicode-a", join(fixtures, "base.png"));
  run.putBaseline("minicode-b", join(fixtures, "base.png"));
  const [same, shifted] = (await run.compare(["minicode-a", "minicode-b"])).results;
  assert.deepEqual(same.regions.map(({ name, phase, result }) => [name, phase, result]), [["window", 1, "same"]]);
  assert.equal(same.accepted_through, 5);
  assert.equal(shifted.accepted_through, 0);
});

const EDGE_WIDTH = 1440;
const EDGE_HEIGHT = 900;
const WHOLE_WINDOW = [{ name: "window", phase: 1, rect: [0, 0, EDGE_WIDTH, EDGE_HEIGHT] }];

function edgePair(name, nudges) {
  const baseline = new PNG({ width: EDGE_WIDTH, height: EDGE_HEIGHT });
  for (let index = 0; index < baseline.data.length; index += 4) baseline.data.set([60, 70, 80, 255], index);
  const native = new PNG({ width: EDGE_WIDTH, height: EDGE_HEIGHT });
  baseline.data.copy(native.data);
  for (const [x, y, delta] of nudges) native.data[(y * EDGE_WIDTH + x) * 4] += delta;
  const root = join(scratch, `edge-${name}`);
  mkdirSync(root, { recursive: true });
  const baselinePath = join(root, "baseline.png");
  const nativePath = join(root, "native.png");
  writeFileSync(baselinePath, PNG.sync.write(baseline));
  writeFileSync(nativePath, PNG.sync.write(native));
  return compareImages({ state: `edge-${name}`, regions: WHOLE_WINDOW, baselinePath, nativePath, diffPath: join(root, "diff.png"), approvals: [] });
}

test("two levels inside the 8 pt edge band count as the same, and the masked pixels are reported", () => {
  const entry = edgePair("band-2", [[0, 450, 2], [1439, 600, 2], [700, 0, 2], [700, 899, 2], [7, 450, 2]]);
  assert.equal(entry.result, "same");
  assert.equal(entry.masked_pixels, 5);
  assert.equal(entry.tolerated_pixels, 0);
});

test("two levels inside a rounded-corner square beyond the band count as the same", () => {
  const entry = edgePair("corner-2", [[12, 12, 2], [1430, 890, 2]]);
  assert.equal(entry.result, "same");
  assert.equal(entry.masked_pixels, 2);
});

test("three levels 7 pt from the edge are a difference", () => {
  const entry = edgePair("band-3", [[7, 450, 3]]);
  assert.equal(entry.result, "unapproved");
  assert.equal(entry.masked_pixels, 0);
  assert.match(entry.reason, /^1 pixels differ/);
});

test("one level at an interior pixel counts as the same, and the tolerated pixels are reported", () => {
  const entry = edgePair("interior-1", [[100, 60, 1], [16, 60, 1]]);
  assert.equal(entry.result, "same");
  assert.equal(entry.tolerated_pixels, 2);
  assert.equal(entry.masked_pixels, 0);
});

test("two levels at an interior pixel are a difference", () => {
  const entry = edgePair("interior-2", [[100, 60, 2], [16, 60, 2], [32, 16, 2]]);
  assert.equal(entry.result, "unapproved");
  assert.equal(entry.tolerated_pixels, 0);
  assert.match(entry.reason, /^3 pixels differ/);
});

const GONE_MS = 10_000;
const groupAlive = (group) => {
  try {
    process.kill(-group, 0);
    return true;
  } catch {
    return false;
  }
};

async function assertGroupGone(group, what) {
  const deadline = Date.now() + GONE_MS;
  while (groupAlive(group)) {
    if (Date.now() >= deadline) {
      try { process.kill(-group, "SIGKILL"); } catch {}
      assert.fail(`${what}: process group ${group} still runs ${GONE_MS} ms later`);
    }
    await sleep(20);
  }
}

const synthetic = (script, groupFile) => ({ program: "sh", args: ["-c", script, groupFile], cwd: scratch });

test("a started mock server stops with its whole process group", { timeout: 30_000 }, async () => {
  const mock = await startMockServer(["--scenario", "demo"]);
  assert.match(mock.url, /^ws:\/\/127\.0\.0\.1:\d+\/ws$/);
  assert.ok(groupAlive(mock.group));
  await mock.stop();
  await assertGroupGone(mock.group, "a stopped mock server");
});

test("a parity process killed with SIGKILL leaves no mock server", { timeout: 30_000 }, async () => {
  const holder = `const { startMockServer } = await import(${JSON.stringify(pathToFileURL(join(dirname(fileURLToPath(import.meta.url)), "compare.mjs")).href)}); const mock = await startMockServer(["--scenario", "demo"]); console.log(process.pid, mock.group); setInterval(() => {}, 1000);`;
  const parent = launchGroup(process.execPath, ["--input-type=module", "-e", holder]);
  const said = await new Promise((resolveSaid, rejectSaid) => {
    let output = "";
    parent.child.stdout.on("data", (chunk) => { output += chunk; if (output.includes("\n")) resolveSaid(output.trim()); });
    parent.exited.then(({ code }) => rejectSaid(new Error(`the holding parent exited ${code} before its mock server started`)));
  });
  const [holderPid, group] = said.split(" ").map(Number);
  assert.ok(groupAlive(group));
  process.kill(holderPid, "SIGKILL");
  await assertGroupGone(group, "the mock server of a parent killed with SIGKILL");
  await parent.stop();
});

test("a mock launcher that ignores SIGTERM and never prints its url is killed after its start deadline", { timeout: 30_000 }, async () => {
  const groupFile = join(scratch, "ignores-term.group");
  await assert.rejects(startMockServer(["--scenario", "demo"], { command: synthetic(`trap "" TERM; echo $$ > "$0"; sleep 120 & wait; wait`, groupFile), startMs: 500 }), /printed no url within 500 ms/);
  await assertGroupGone(Number(readFileSync(groupFile, "utf8")), "a launcher that ignores SIGTERM");
});

test("a mock launcher that exits before its url is refused and its lingering child stopped", { timeout: 30_000 }, async () => {
  const groupFile = join(scratch, "exits.group");
  await assert.rejects(startMockServer(["--scenario", "demo"], { command: synthetic(`echo $$ > "$0"; sleep 120 & exit 3`, groupFile) }), /exited 3 before printing its url/);
  await assertGroupGone(Number(readFileSync(groupFile, "utf8")), "a launcher that exited before its url");
});

function fakeRepository(name, installed, wanted) {
  const root = join(scratch, name);
  const packageDir = join(root, "desktop", "mock-server");
  mkdirSync(packageDir, { recursive: true });
  writeFileSync(join(root, "pnpm-lock.yaml"), wanted);
  if (installed !== undefined) {
    mkdirSync(join(packageDir, "node_modules", "tsx"), { recursive: true });
    writeFileSync(join(packageDir, "node_modules", "tsx", "package.json"), "{}");
    mkdirSync(join(root, "node_modules", ".pnpm"), { recursive: true });
    writeFileSync(join(root, "node_modules", ".pnpm", "lock.yaml"), installed);
  }
  return packageDir;
}

test("missing or outdated mock server dependencies fail before anything starts or installs, and a current install launches", () => {
  assert.throws(() => mockCommand(fakeRepository("uninstalled", undefined, "lockfileVersion: '9.0'\n"), ["--scenario", "demo"]), /^Error: desktop\/mock-server dependencies are missing in .+: run `pnpm install` there first; the parity tools never install$/);
  assert.throws(() => mockCommand(fakeRepository("outdated", "lockfileVersion: '9.0'\nold: 1\n", "lockfileVersion: '9.0'\nnew: 2\n"), ["--scenario", "demo"]), /are outdated: pnpm-lock\.yaml differs from node_modules\/\.pnpm\/lock\.yaml, .*run `pnpm install` there first; the parity tools never install$/);
  const current = fakeRepository("current", "lockfileVersion: '9.0'\n", "lockfileVersion: '9.0'\n");
  assert.deepEqual(mockCommand(current, ["--scenario", "demo"]), { program: process.execPath, args: ["--import", "tsx", "src/server.ts", "--scenario", "demo"], cwd: current });
});
