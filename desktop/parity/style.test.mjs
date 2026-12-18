import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { PNG } from "pngjs";
import { reusableCheckout } from "./capture-baseline.mjs";
import { compareFlat, flatIndex, hotRegions, solidPixels } from "./compare.mjs";
import { capturedExecutables, loadStyleStates, ownWindows, prepareWindowProbe } from "./style.mjs";
import { loadStates } from "./capture-baseline.mjs";

const scratch = mkdtempSync(join(tmpdir(), "native-parity-style-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

const WIDTH = 2880;
const HEIGHT = 1800;

test("a source-keyed window probe is compiled once and warmed before every capture run", async () => {
  const source = join(scratch, "probe.swift");
  const cache = join(scratch, "probe-cache");
  mkdirSync(cache);
  writeFileSync(source, "first probe source");
  const calls = [];
  const run = async (program, args, options) => {
    calls.push({ program, args, options });
    if (program === "xcrun") writeFileSync(args.at(-1), "compiled");
    return { code: 0, stdout: "{}", stderr: "" };
  };
  const first = await prepareWindowProbe(cache, { source, run });
  const second = await prepareWindowProbe(cache, { source, run });
  assert.equal(first.probe, second.probe);
  assert.equal(calls.filter(call => call.program === "xcrun").length, 1);
  assert.equal(calls.filter(call => call.program === first.probe).length, 2);
  assert.deepEqual(calls.map(call => call.program), ["xcrun", first.probe, first.probe]);
  writeFileSync(source, "changed probe source");
  const changed = await prepareWindowProbe(cache, { source, run });
  assert.notEqual(changed.probe, first.probe);
  assert.equal(calls.filter(call => call.program === "xcrun").length, 2);
});

test("a failed probe preparation reports the failure instead of publishing a partial binary or skipping warm-up", async () => {
  const source = join(scratch, "failed-probe.swift");
  const cache = join(scratch, "failed-probe-cache");
  writeFileSync(source, "source");
  await assert.rejects(prepareWindowProbe(cache, { source, run: async (_, args) => {
    writeFileSync(args.at(-1), "partial");
    return { code: 1, stderr: "compiler refused" };
  } }), /cannot build the window probe: compiler refused/);
  let compiles = 0;
  const run = async (program, args) => {
    if (program === "xcrun") {
      compiles++;
      writeFileSync(args.at(-1), "compiled");
      return { code: 0, stderr: "" };
    }
    return { code: 1, stderr: "startup refused" };
  };
  await assert.rejects(prepareWindowProbe(cache, { source, run }), /cannot warm the window probe: startup refused/);
  assert.equal(compiles, 1);
});

function image(paint) {
  const png = new PNG({ width: WIDTH, height: HEIGHT });
  for (let y = 0; y < HEIGHT; y++) {
    for (let x = 0; x < WIDTH; x++) {
      const index = (y * WIDTH + x) * 4;
      const [r, g, b, a = 255] = paint(x, y);
      png.data[index] = r;
      png.data[index + 1] = g;
      png.data[index + 2] = b;
      png.data[index + 3] = a;
    }
  }
  return png;
}

function write(name, paint) {
  const path = join(scratch, `${name}.png`);
  writeFileSync(path, PNG.sync.write(image(paint)));
  return path;
}

const inside = (x, y, [left, top, width, height]) => x >= left * 2 && x < (left + width) * 2 && y >= top * 2 && y < (top + height) * 2;
const BACKGROUND = [20, 20, 24];
const CARD = [400, 300, 200, 100];
const SHADOW = [390, 290, 220, 120];

test("the curated style list names only live macOS states, each once, and every app has masks", () => {
  const { picked } = loadStyleStates(loadStates());
  assert.ok(!picked.some(({ state }) => state.id === "minicode-overlay-projectless-menu"), "the projectless blank title menu is unreachable on macOS React");
  assert.ok(picked.length >= 40 && picked.length <= 78, `${picked.length} curated states`);
  assert.ok(picked.some(({ state }) => state.id === "minicode-overlay-project-heading-menu"), "the reachable heading menu is curated");
  assert.deepEqual([...new Set(picked.map(({ state }) => state.app))].sort(), ["minibot", "minicode"]);
});

test("inbox detail selects an issue instead of recapturing the default pull request", () => {
  const states = loadStates();
  for (const platform of ["macos", "linux"]) {
    const detail = states.find(state => state.id === "minicode-view-inbox-item-demo" && state.platform === platform);
    assert.ok(detail.actions.some(action => action.click_label?.startsWith("Open issue #43:")), `${platform}: explicitly choose the issue`);
  }
});

test("automation detail selects the failed stress fixture rather than recapturing the successful default", () => {
  const states = loadStates();
  for (const platform of ["macos", "linux"]) {
    const detail = states.find(state => state.id === "minicode-automations-detail" && state.platform === platform);
    assert.equal(new URL(detail.url, "http://localhost").searchParams.get("scenario"), "stress");
    assert.ok(detail.actions.some(action => action.click && action.native?.click_id === "automation-daily-review"));
  }
});

test("a curated id that states.json lacks, repeats or defers is refused, naming it", () => {
  const states = [
    { id: "a", app: "minicode", platform: "macos" },
    { id: "late", app: "minicode", platform: "macos", deferred: { phase: 5, reason: "later" } },
  ];
  const masks = { minicode: [] };
  const list = (surfaces) => {
    const path = join(scratch, `list-${Object.keys(surfaces).join("-")}.json`);
    writeFileSync(path, JSON.stringify({ surfaces, masks }));
    return path;
  };
  assert.throws(() => loadStyleStates(states, list({ gone: ["missing"] })), /names missing, which states.json has no macOS state for/);
  assert.throws(() => loadStyleStates(states, list({ twice: ["a", "a"] })), /lists a twice/);
  assert.throws(() => loadStyleStates(states, list({ deferred: ["late"] })), /names late, which states.json defers to phase 5/);
});

test("the capture executables are the test builds of the capture targets, not the app binary or other tests", () => {
  const artifact = (name, kind, test, executable) => JSON.stringify({ reason: "compiler-artifact", target: { name, kind: [kind] }, profile: { test }, executable });
  const stdout = [
    artifact("minibot-native", "bin", false, "/t/debug/minibot-native"),
    artifact("minibot-native", "bin", true, "/t/debug/deps/minibot_native-1"),
    artifact("accessibility", "test", true, "/t/debug/deps/accessibility-2"),
    artifact("parity_capture", "test", true, "/t/debug/deps/parity_capture-3"),
    "warning: not json",
  ].join("\n");
  assert.deepEqual(capturedExecutables(stdout), { minibot: "/t/debug/deps/minibot_native-1", minicode: "/t/debug/deps/parity_capture-3" });
});

test("a window of a grandchild process counts as ours, an unrelated one does not, and one parked off every display is not shown", () => {
  const table = "10 1\n11 10\n12 11\n99 1\n";
  const displays = [{ X: 0, Y: 0, Width: 1512, Height: 982 }];
  const at = (X, Y) => ({ X, Y, Width: 1280, Height: 720 });
  const windows = [{ pid: 12, owner: "capture", bounds: at(100, 100) }, { pid: 11, owner: "Playwright", bounds: at(-10000, -10000) }, { pid: 99, owner: "Finder", bounds: at(0, 0) }];
  assert.deepEqual(ownWindows({ windows, displays }, table, 10).map(({ owner, shown }) => [owner, shown]), [["capture", true], ["Playwright", false]]);
});

test("a revision other than a clean HEAD needs its own checkout", () => {
  assert.equal(reusableCheckout("/repo", "HEAD", { head: "abc", resolved: "abc", dirty: "" }), true);
  assert.equal(reusableCheckout("/repo", "old", { head: "abc", resolved: "def", dirty: "" }), false);
  assert.equal(reusableCheckout("/repo", "HEAD", { head: "abc", resolved: "abc", dirty: " M packages/core/src/index.ts" }), false);
});

test("flat comparison ignores shadows and traffic lights but counts a styling difference and locates it", () => {
  const baseline = write("baseline", (x, y) => (inside(x, y, CARD) ? [200, 200, 200] : inside(x, y, SHADOW) ? [10, 10, 12] : BACKGROUND));
  const noEffects = write("no-effects", (x, y) => (inside(x, y, CARD) ? [200, 200, 200] : BACKGROUND));
  const native = write("native", (x, y) => {
    if (inside(x, y, [0, 0, 84, 40])) return [255, 0, 0];
    if (inside(x, y, [400, 300, 200, 20])) return [180, 180, 180];
    return inside(x, y, CARD) ? [200, 200, 200] : BACKGROUND;
  });
  const entry = compareFlat({
    state: "s",
    surface: "cards",
    baselinePath: baseline,
    noEffectsPath: noEffects,
    nativePath: native,
    diffPath: join(scratch, "diff", "s.png"),
    masks: [{ name: "traffic-lights", rect: [0, 0, 84, 40] }],
    named: [{ name: "card", rect: CARD }],
  });
  assert.equal(entry.result, "different");
  assert.equal(entry.different_pixels, (400 - 4) * (40 - 2), "the shadow mask grows 2 px into the card");
  assert.equal(entry.regions.length, 1);
  assert.deepEqual(entry.regions[0].rect, [400, 288, 208, 32]);
  assert.equal(entry.regions[0].within, "card");
  assert.match(flatIndex({ react_rev: "r", native_rev: "n", generated_at: "now", surfaces: { cards: [entry] } }), /\| s \| \d/);
});

test("a native capture with transparent pixels is judged as drawn over black", () => {
  const baseline = write("opaque", () => BACKGROUND);
  const native = write("transparent", () => [200, 200, 200, 0]);
  const entry = compareFlat({ state: "t", surface: "x", baselinePath: baseline, noEffectsPath: baseline, nativePath: native, diffPath: join(scratch, "diff", "t.png") });
  assert.equal(entry.mismatch_percent, 100);
});

test("hot regions merge touching cells and rank by differing pixels", () => {
  const width = 64;
  const height = 64;
  const different = new Uint8Array(width * height);
  for (let y = 0; y < 8; y++) for (let x = 0; x < 40; x++) different[y * width + x] = 1;
  different[60 * width + 60] = 1;
  const regions = hotRegions(different, width, height, 1, { cellPt: 8, hotRatio: 0 });
  assert.deepEqual(regions.map((region) => [region.rect, region.pixels]), [[[0, 0, 40, 8], 320], [[56, 56, 8, 8], 1]]);
});

test("thin differing strokes, like text antialiasing, form no solid region while a filled box does", () => {
  const width = 64;
  const height = 64;
  const different = new Uint8Array(width * height);
  for (let y = 0; y < 64; y += 6) for (let x = 0; x < 64; x++) { different[y * width + x] = 1; different[(y + 1) * width + x] = 1; }
  for (let y = 40; y < 56; y++) for (let x = 40; x < 56; x++) different[y * width + x] = 1;
  const solid = solidPixels(different, width, height);
  assert.deepEqual(hotRegions(solid, width, height, 1, { cellPt: 8, hotRatio: 0 }).map((region) => region.rect), [[40, 40, 16, 16]]);
});
