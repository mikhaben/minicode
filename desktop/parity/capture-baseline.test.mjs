import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { runGroup } from "../scripts/process-group.mjs";
import { historicalRevision, loadParity, loadStates, nativeWindow, readNativeWindow, stateRegions } from "./capture-baseline.mjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

test("historical capture requires a committed package for every selected React app", t => {
  const checkout = mkdtempSync(join(tmpdir(), "historical-revision-"));
  t.after(() => rmSync(checkout, { recursive: true, force: true }));
  const env = {
    ...process.env,
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_AUTHOR_NAME: "Test",
    GIT_AUTHOR_EMAIL: "test@example.invalid",
    GIT_COMMITTER_NAME: "Test",
    GIT_COMMITTER_EMAIL: "test@example.invalid",
  };
  const git = (...args) => execFileSync("git", args, { cwd: checkout, env, encoding: "utf8", timeout: 5000 }).trim();
  git("init", "--quiet", "--template=", "--object-format=sha1");
  for (const app of ["minicode", "minibot"]) mkdirSync(join(checkout, "apps", `${app}-pc`), { recursive: true });
  const minicodeManifest = join("apps", "minicode-pc", "package.json");
  writeFileSync(join(checkout, minicodeManifest), "{}\n");
  git("add", minicodeManifest);
  const oneApp = git("commit-tree", git("write-tree"), "-m", "Minicode fixture");
  const minibotManifest = join("apps", "minibot-pc", "package.json");
  writeFileSync(join(checkout, minibotManifest), "{}\n");
  git("add", minibotManifest);
  const bothApps = git("commit-tree", git("write-tree"), "-p", oneApp, "-m", "MiniBot fixture");
  assert.doesNotThrow(() => historicalRevision(checkout, bothApps, ["minicode", "minibot"]));
  assert.throws(() => historicalRevision(checkout, oneApp, ["minicode", "minibot"]), /minibot is absent/);
  assert.throws(() => historicalRevision(checkout, "HEAD", ["minicode"]), /immutable/);
  assert.throws(() => historicalRevision(checkout, "0".repeat(40), ["minicode"]), /absent/);
});

test("the baseline predicate can be imported from stdin", async () => {
  const result = await runGroup(process.execPath, ["--input-type=module", "-e", "process.argv[1] = '-'; await import('./desktop/parity/capture-baseline.mjs');"], {
    cwd: repo,
    timeoutMs: 5000,
  });
  assert.equal(result.code, 0, result.stderr);
});
const mainWindow = { label: "main", title: "Mini", width: 1440, height: 900, titleBarStyle: "Overlay", hiddenTitle: true, trafficLightPosition: { x: 20, y: 46 }, backgroundColor: "#08080A" };

test("a historical native window reads its checkout's config", t => {
  const checkout = mkdtempSync(join(tmpdir(), "historical-window-"));
  t.after(() => rmSync(checkout, { recursive: true, force: true }));
  const directory = join(checkout, "apps", "minibot-pc", "src-tauri");
  mkdirSync(directory, { recursive: true });
  writeFileSync(join(directory, "tauri.conf.json"), JSON.stringify({ app: { windows: [mainWindow] } }));
  assert.deepEqual(readNativeWindow(checkout, "minibot"), { title: "Mini", background: "#08080A", trafficLights: [20, 46] });
});

test("a main window without the overlay title bar or a hex background is refused, naming the field", () => {
  const conf = (window) => ({ app: { windows: [{ ...mainWindow, ...window }] } });
  assert.throws(() => nativeWindow(conf({ titleBarStyle: "Visible" }), "conf"), /titleBarStyle "Overlay"/);
  assert.throws(() => nativeWindow(conf({ backgroundColor: "black" }), "conf"), /backgroundColor must be #RRGGBB, got "black"/);
  assert.throws(() => nativeWindow(conf({ trafficLightPosition: undefined }), "conf"), /no trafficLightPosition/);
  assert.throws(() => nativeWindow(conf({ width: 1280 }), "conf"), /1280x900, the baseline needs 1440x900/);
});

test("native-window is refused for Minicode", () => {
  const directory = mkdtempSync(join(tmpdir(), "parity-states-"));
  try {
    const path = join(directory, "states.json");
    writeFileSync(path, JSON.stringify({ families: {}, states: [{ id: "minicode-demo", app: "minicode", platform: "macos", composition: "native-window", url: "/", actions: [], expect: "body", viewport: [1440, 900] }] }));
    assert.throws(() => loadStates(path), /native-window exists only for MiniBot on macOS/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("every MiniBot state captures in a native window", () => {
  const minibot = loadStates().filter((state) => state.app === "minibot");
  assert.ok(minibot.length > 0);
  assert.deepEqual(minibot.filter((state) => state.composition !== "native-window").map((state) => state.id), []);
});

test("a family names regions inside the viewport, each with a phase, and a state names a family that exists", () => {
  const directory = mkdtempSync(join(tmpdir(), "parity-families-"));
  const state = { id: "minibot-home", app: "minibot", platform: "macos", composition: "native-window", url: "/", actions: [], expect: "body", viewport: [1440, 900], family: "home" };
  const load = (regions, family = "home") => {
    const path = join(directory, "states.json");
    writeFileSync(path, JSON.stringify({ families: { home: { regions } }, states: [{ ...state, family }] }));
    return loadParity(path);
  };
  const feed = { name: "feed", phase: 1, rect: [256, 0, 1184, 900] };
  try {
    const { families, states } = load([feed, { name: "rail", phase: 2, rect: [0, 0, 256, 900] }]);
    assert.deepEqual(stateRegions(states[0], families).map(({ name, phase }) => [name, phase]), [["feed", 1], ["rail", 2], ["window", 5]]);
    assert.deepEqual(stateRegions({ ...states[0], family: undefined }, families), [{ name: "window", phase: 1, rect: [0, 0, 1440, 900] }]);
    assert.throws(() => load([feed], "settings"), /family "settings" is not in states.json families/);
    assert.throws(() => load([{ ...feed, phase: 6 }]), /region feed phase must be an integer from 1 to 5, got 6/);
    assert.throws(() => load([{ ...feed, rect: [256, 0, 1200, 900] }]), /region feed rect must be \[x, y, width, height\] in points inside 1440x900/);
    assert.throws(() => load([{ ...feed, name: "window" }]), /region name window is the whole window/);
    assert.throws(() => load([feed, feed]), /duplicate region feed/);
    assert.throws(() => load([]), /regions must be a non-empty list/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("a deferred state names a phase from 2 to the last and a reason", () => {
  const directory = mkdtempSync(join(tmpdir(), "parity-deferred-"));
  const state = { id: "minibot-demo", app: "minibot", platform: "macos", composition: "native-window", url: "/?scenario=demo", actions: [], expect: "body", viewport: [1440, 900] };
  const load = (deferred) => {
    const path = join(directory, "states.json");
    writeFileSync(path, JSON.stringify({ families: {}, states: [{ ...state, deferred }] }));
    return loadParity(path);
  };
  try {
    assert.equal(load({ phase: 5, reason: "fixture demo" }).states[0].deferred.phase, 5);
    assert.throws(() => load({ phase: 0, reason: "r" }), /deferred.phase must be an integer from 2 to 5, got 0/);
    assert.throws(() => load({ phase: 1, reason: "r" }), /deferred.phase must be an integer from 2 to 5, got 1/);
    assert.throws(() => load({ phase: 6, reason: "r" }), /got 6/);
    assert.throws(() => load({ phase: 3, reason: " " }), /deferred.reason must be a non-empty string/);
    assert.throws(() => load({ phase: 3, reason: "r", by: "me" }), /deferred has unknown fields by/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("every MiniBot fixture-demo state is deferred to phase 5, and no other state is deferred", () => {
  const states = loadStates();
  const demo = states.filter((state) => state.id.startsWith("minibot-demo-"));
  assert.equal(demo.length, 40);
  assert.deepEqual(demo.filter((state) => state.deferred?.phase !== 5).map((state) => state.id), []);
  assert.deepEqual(states.filter((state) => !state.id.startsWith("minibot-demo-") && state.deferred).map((state) => state.id), []);
});
