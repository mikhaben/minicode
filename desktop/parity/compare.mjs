import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import pixelmatch from "pixelmatch";
import { PNG } from "pngjs";
import { FINAL_PHASE, loadParity, stateRegions, VIEWPORT, WINDOW_REGION } from "./capture-baseline.mjs";
import { parseTables } from "./toml.mjs";
import { launchGroup, runGroup } from "../scripts/process-group.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const APPROVALS_PATH = join(here, "approvals.toml");
const MOCK_PACKAGE = join(here, "..", "mock-server");
const APPROVERS = ["parent", "owner"];
const APPROVAL_FIELDS = ["state", "baseline_sha256", "native_sha256", "approved_by", "note"];
const OPTIONAL_APPROVAL_FIELDS = ["region"];
const MOCK_START_MS = 60_000;
const NATIVE_CAPTURE_MS = 120_000;
const MOCK_LINE = /^mock-server url=(\S+) ticket=([0-9a-f]+)$/;
const SHOWCASE_LINE = /^mock-server showcase=(\{.*\})$/m;
export const RESULTS = ["same", "approved", "unapproved", "missing", "skipped"];
const ACCEPTED = ["same", "approved"];
export const PHASES = Array.from({ length: FINAL_PHASE }, (_, index) => index + 1);

export function loadApprovals(text, source = "approvals.toml") {
  const approvals = parseTables(text, "approval", source);
  for (const [index, approval] of approvals.entries()) {
    const where = `${source} approval ${index + 1}`;
    for (const field of APPROVAL_FIELDS) if (typeof approval[field] !== "string" || !approval[field]) throw new Error(`${where}: ${field} must be a non-empty string`);
    const extra = Object.keys(approval).filter((field) => !APPROVAL_FIELDS.includes(field) && !OPTIONAL_APPROVAL_FIELDS.includes(field));
    if ("region" in approval && (typeof approval.region !== "string" || !approval.region)) throw new Error(`${where}: region must be a non-empty string`);
    if (extra.length) throw new Error(`${where}: unknown fields ${extra.join(", ")}`);
    if (!APPROVERS.includes(approval.approved_by)) throw new Error(`${where}: approved_by must be ${APPROVERS.join(" or ")}`);
    for (const field of ["baseline_sha256", "native_sha256"]) if (!/^[0-9a-f]{64}$/.test(approval[field])) throw new Error(`${where}: ${field} must be a sha256 hex digest`);
  }
  return approvals;
}

export function mockServing(state) {
  const params = new URL(state.url, "http://parity.invalid").searchParams;
  if (state.app === "minicode") {
    const workspace = {
      "session-demo": "default", "sidebar-demo": "sidebar", "session-stress": "long-session",
      "home-draft-demo": "home-draft",
      sidebar: "sidebar", "long-session": "long-session", "sidebar-sessions-demo": "sidebar",
      "rail-icons-demo": "sidebar", "session-only-demo": "session-only", "notifications-demo": "files-editor",
      "sidebar-explorer-demo": "sidebar", "sidebar-changes-demo": "sidebar", "review-demo": "review",
      "deck-restored-demo": "session-with-files", "terminal-demo": "terminal", "session-with-files-demo": "session-with-files",
      "diff-tab-demo": "diff-tab", "files-editor-demo": "files-editor", "git-diff-demo": "git-diff",
      "git-history-demo": "git-history", "remote-session-demo": "remote-session", "long-project-stress": "long-project",
    }[params.get("view")];
    return { args: ["--scenario", params.get("scenario") ?? "demo", ...(workspace ? ["--workspace", workspace] : []), ...(params.get("fixture") === "due-reminder" ? ["--fixture", "due-reminder"] : [])] };
  }
  if (params.get("source") !== "host-mock") return { skip: `${state.url} is the MiniBot desktop's in-process demo, which has no mock-server equivalent` };
  const world = params.get("state") ?? "populated";
  const onboarded = ["loading", "permission-denied", "conversation-loading", "forbidden", "not-found", "uncertain-archive", "read-only-child", "attachments", "received-attachments"].includes(world);
  return { args: ["--minibot", world, ...(onboarded ? ["--fixture", "onboarded"] : [])] };
}

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

export const EDGE_BAND_PT = 8;
export const WINDOW_CORNER_RADIUS_PT = 16;
export const EDGE_TOLERANCE = 2;
export const DITHER_TOLERANCE = 1;

export function inEdgeMask(x, y, width, height, scale) {
  const band = EDGE_BAND_PT * scale;
  const corner = WINDOW_CORNER_RADIUS_PT * scale;
  if (x < band || y < band || x >= width - band || y >= height - band) return true;
  return (x < corner || x >= width - corner) && (y < corner || y >= height - corner);
}

function absorbJitter(baseline, native, scale) {
  const adjusted = Buffer.from(native.data);
  let masked = 0;
  let tolerated = 0;
  for (let y = 0; y < baseline.height; y++) {
    for (let x = 0; x < baseline.width; x++) {
      const index = (y * baseline.width + x) * 4;
      let delta = 0;
      for (let channel = 0; channel < 4; channel++) delta = Math.max(delta, Math.abs(baseline.data[index + channel] - native.data[index + channel]));
      if (delta === 0 || delta > EDGE_TOLERANCE) continue;
      const edge = inEdgeMask(x, y, baseline.width, baseline.height, scale);
      if (!edge && delta > DITHER_TOLERANCE) continue;
      baseline.data.copy(adjusted, index, index, index + 4);
      if (edge) masked++;
      else tolerated++;
    }
  }
  return { adjusted, masked, tolerated };
}

function crop(png, [x, y, width, height], scale) {
  const left = Math.round(x * scale);
  const top = Math.round(y * scale);
  const right = Math.round((x + width) * scale);
  const bottom = Math.round((y + height) * scale);
  const out = new PNG({ width: right - left, height: bottom - top });
  for (let row = top; row < bottom; row += 1) png.data.copy(out.data, (row - top) * out.width * 4, (row * png.width + left) * 4, (row * png.width + right) * 4);
  return out;
}

export function acceptedThrough(regions) {
  let phase = 0;
  for (const next of PHASES) {
    if (regions.some((region) => region.phase === next && !ACCEPTED.includes(region.result))) break;
    phase = next;
  }
  return phase;
}

export function compareImages({ state, regions, baselinePath, nativePath, diffPath, approvals }) {
  const unjudged = regions.map(({ name, phase }) => ({ name, phase, result: "missing", diff_ratio: null }));
  const entry = { state, result: "missing", diff_ratio: null, baseline: baselinePath, native: nativePath, diff: null, regions: unjudged, accepted_through: 0 };
  if (!existsSync(baselinePath)) return { ...entry, reason: `no baseline at ${baselinePath}` };
  if (!existsSync(nativePath)) return { ...entry, reason: `no native capture at ${nativePath}` };
  const baselineBytes = readFileSync(baselinePath);
  const nativeBytes = readFileSync(nativePath);
  const digests = { baseline_sha256: sha256(baselineBytes), native_sha256: sha256(nativeBytes) };
  const baseline = PNG.sync.read(baselineBytes);
  const native = PNG.sync.read(nativeBytes);
  if (baseline.width !== native.width || baseline.height !== native.height) {
    return { ...entry, ...digests, result: "unapproved", regions: unjudged.map((region) => ({ ...region, result: "unapproved" })), reason: `dimensions differ: baseline ${baseline.width}x${baseline.height}, native ${native.width}x${native.height}` };
  }
  const approvedFor = (region) => approvals.some((approval) => approval.state === state && approval.baseline_sha256 === digests.baseline_sha256 && approval.native_sha256 === digests.native_sha256 && (approval.region === undefined || approval.region === region));
  const scale = baseline.width / VIEWPORT[0];
  const { adjusted, masked, tolerated } = digests.baseline_sha256 === digests.native_sha256 ? { adjusted: native.data, masked: 0, tolerated: 0 } : absorbJitter(baseline, native, scale);
  const absorbed = { width: native.width, data: adjusted };
  const judged = regions.map(({ name, phase, rect }) => {
    const a = crop(baseline, rect, scale);
    const b = crop(absorbed, rect, scale);
    const different = pixelmatch(a.data, b.data, null, a.width, a.height, { threshold: 0, includeAA: true });
    return { name, phase, result: different === 0 ? "same" : approvedFor(name) ? "approved" : "unapproved", diff_ratio: different / (a.width * a.height) };
  });
  const window = judged.find((region) => region.name === WINDOW_REGION);
  const judgedEntry = { ...entry, ...digests, regions: judged, accepted_through: acceptedThrough(judged), result: window.result, diff_ratio: window.diff_ratio, masked_pixels: masked, tolerated_pixels: tolerated };
  if (window.result === "same") return judgedEntry;
  const diff = new PNG({ width: baseline.width, height: baseline.height });
  const different = pixelmatch(baseline.data, adjusted, diff.data, baseline.width, baseline.height, { threshold: 0, includeAA: true });
  mkdirSync(dirname(diffPath), { recursive: true });
  writeFileSync(diffPath, PNG.sync.write(diff));
  const unapproved = judged.filter((region) => region.result === "unapproved").map((region) => region.name);
  return { ...judgedEntry, diff: diffPath, ...(unapproved.length ? { reason: `${different} pixels differ and no approval matches both digests; unapproved regions: ${unapproved.join(", ")}` } : {}) };
}

export const FLAT_TOLERANCE = 1;
export const EFFECT_DILATE_PX = 2;
export const REGION_CELL_PT = 16;
export const HOT_CELL_RATIO = 0.02;
export const TOP_REGIONS = 3;
export const SOLID_RADIUS_PX = 2;

export function solidPixels(different, width, height, radius = SOLID_RADIUS_PX) {
  const across = new Uint8Array(different.length);
  for (let y = 0; y < height; y++) {
    let run = 0;
    for (let x = 0; x < width; x++) {
      run = different[y * width + x] ? run + 1 : 0;
      if (run > 2 * radius) across[y * width + x - radius] = 1;
    }
  }
  const solid = new Uint8Array(different.length);
  for (let x = 0; x < width; x++) {
    let run = 0;
    for (let y = 0; y < height; y++) {
      run = across[y * width + x] ? run + 1 : 0;
      if (run > 2 * radius) solid[(y - radius) * width + x] = 1;
    }
  }
  return solid;
}

export function namedMismatch(different, mask, width, named, scale) {
  return named.map(({ name, rect: [x, y, w, h] }) => {
    let compared = 0;
    let count = 0;
    for (let row = Math.round(y * scale); row < Math.round((y + h) * scale); row++) {
      for (let column = Math.round(x * scale); column < Math.round((x + w) * scale); column++) {
        const pixel = row * width + column;
        if (mask[pixel]) continue;
        compared++;
        count += different[pixel];
      }
    }
    return { name, mismatch_percent: compared ? Number(((100 * count) / compared).toFixed(2)) : 0 };
  }).sort((a, b) => b.mismatch_percent - a.mismatch_percent);
}

export function flatten(png) {
  const data = Buffer.from(png.data);
  for (let index = 0; index < data.length; index += 4) {
    const alpha = data[index + 3];
    if (alpha === 255) continue;
    for (let channel = 0; channel < 3; channel++) data[index + channel] = Math.round((data[index + channel] * alpha) / 255);
    data[index + 3] = 255;
  }
  return { width: png.width, height: png.height, data };
}

function differs(a, b, index, tolerance) {
  for (let channel = 0; channel < 3; channel++) if (Math.abs(a[index + channel] - b[index + channel]) > tolerance) return true;
  return false;
}

export function effectsMask(withEffects, withoutEffects, dilate = EFFECT_DILATE_PX) {
  const { width, height } = withEffects;
  const raw = new Uint8Array(width * height);
  for (let pixel = 0; pixel < raw.length; pixel++) if (differs(withEffects.data, withoutEffects.data, pixel * 4, 0)) raw[pixel] = 1;
  if (!dilate) return raw;
  const mask = new Uint8Array(raw.length);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if (!raw[y * width + x]) continue;
      for (let dy = -dilate; dy <= dilate; dy++) {
        const row = y + dy;
        if (row < 0 || row >= height) continue;
        for (let dx = -dilate; dx <= dilate; dx++) {
          const column = x + dx;
          if (column >= 0 && column < width) mask[row * width + column] = 1;
        }
      }
    }
  }
  return mask;
}

export function maskRects(mask, width, rects, scale) {
  for (const [x, y, w, h] of rects) {
    const top = Math.max(0, Math.round(y * scale));
    const bottom = Math.min(mask.length / width, Math.round((y + h) * scale));
    const left = Math.max(0, Math.round(x * scale));
    const right = Math.min(width, Math.round((x + w) * scale));
    for (let row = top; row < bottom; row++) mask.fill(1, row * width + left, row * width + right);
  }
  return mask;
}

export function hotRegions(different, width, height, scale, { cellPt = REGION_CELL_PT, hotRatio = HOT_CELL_RATIO, top = TOP_REGIONS, named = [] } = {}) {
  const cell = Math.round(cellPt * scale);
  const columns = Math.ceil(width / cell);
  const rows = Math.ceil(height / cell);
  const counts = new Uint32Array(columns * rows);
  for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) if (different[y * width + x]) counts[Math.floor(y / cell) * columns + Math.floor(x / cell)]++;
  const hot = (index) => counts[index] > hotRatio * cell * cell;
  const seen = new Uint8Array(counts.length);
  const regions = [];
  for (let start = 0; start < counts.length; start++) {
    if (seen[start] || !hot(start)) continue;
    const stack = [start];
    seen[start] = 1;
    let pixels = 0;
    let [minX, minY, maxX, maxY] = [columns, rows, -1, -1];
    while (stack.length) {
      const index = stack.pop();
      const cx = index % columns;
      const cy = Math.floor(index / columns);
      pixels += counts[index];
      minX = Math.min(minX, cx); minY = Math.min(minY, cy); maxX = Math.max(maxX, cx); maxY = Math.max(maxY, cy);
      for (const [nx, ny] of [[cx - 1, cy], [cx + 1, cy], [cx, cy - 1], [cx, cy + 1]]) {
        if (nx < 0 || ny < 0 || nx >= columns || ny >= rows) continue;
        const next = ny * columns + nx;
        if (!seen[next] && hot(next)) { seen[next] = 1; stack.push(next); }
      }
    }
    const rect = [minX * cellPt, minY * cellPt, Math.min((maxX + 1) * cellPt, width / scale) - minX * cellPt, Math.min((maxY + 1) * cellPt, height / scale) - minY * cellPt];
    regions.push({ rect, pixels, ...regionName(rect, named) });
  }
  return regions.sort((a, b) => b.pixels - a.pixels).slice(0, top);
}

function regionName([x, y, w, h], named) {
  let best;
  let bestArea = 0;
  for (const { name, rect: [rx, ry, rw, rh] } of named) {
    const area = Math.max(0, Math.min(x + w, rx + rw) - Math.max(x, rx)) * Math.max(0, Math.min(y + h, ry + rh) - Math.max(y, ry));
    if (area > bestArea) { best = name; bestArea = area; }
  }
  return best ? { within: best } : {};
}

export function compareFlat({ state, surface, baselinePath, noEffectsPath, nativePath, diffPath, masks = [], named = [] }) {
  const entry = { state, surface, result: "missing", mismatch_percent: null, baseline: baselinePath, native: nativePath, diff: null, regions: [] };
  for (const [what, path] of [["baseline", baselinePath], ["effects-free baseline", noEffectsPath], ["native capture", nativePath]]) if (!existsSync(path)) return { ...entry, reason: `no ${what} at ${path}` };
  const baseline = flatten(PNG.sync.read(readFileSync(baselinePath)));
  const noEffects = flatten(PNG.sync.read(readFileSync(noEffectsPath)));
  const native = flatten(PNG.sync.read(readFileSync(nativePath)));
  if (baseline.width !== native.width || baseline.height !== native.height) return { ...entry, result: "different", reason: `dimensions differ: baseline ${baseline.width}x${baseline.height}, native ${native.width}x${native.height}` };
  const { width, height } = baseline;
  const scale = width / VIEWPORT[0];
  const mask = maskRects(effectsMask(baseline, noEffects), width, masks.map((item) => item.rect), scale);
  const different = new Uint8Array(width * height);
  let compared = 0;
  let count = 0;
  const diff = new PNG({ width, height });
  for (let pixel = 0; pixel < different.length; pixel++) {
    const index = pixel * 4;
    const grey = Math.round((native.data[index] + native.data[index + 1] + native.data[index + 2]) / 12);
    let colour = [grey, grey, grey];
    if (mask[pixel]) colour = [grey, grey, Math.min(255, grey + 90)];
    else {
      compared++;
      if (differs(baseline.data, native.data, index, FLAT_TOLERANCE)) {
        different[pixel] = 1;
        count++;
        colour = [255, 40, 40];
      }
    }
    diff.data[index] = colour[0];
    diff.data[index + 1] = colour[1];
    diff.data[index + 2] = colour[2];
    diff.data[index + 3] = 255;
  }
  mkdirSync(dirname(diffPath), { recursive: true });
  writeFileSync(diffPath, PNG.sync.write(diff));
  const masked = different.length - compared;
  return {
    ...entry,
    result: count === 0 ? "same" : "different",
    mismatch_percent: compared ? Number(((100 * count) / compared).toFixed(3)) : 0,
    different_pixels: count,
    masked_percent: Number(((100 * masked) / different.length).toFixed(3)),
    diff: diffPath,
    named_regions: namedMismatch(different, mask, width, named, scale),
    regions: hotRegions(solidPixels(different, width, height), width, height, scale, { named }),
  };
}

export function flatIndex(report) {
  const lines = [`# Style parity, flat`, "", `React ${report.react_rev}, native ${report.native_rev}, ${report.generated_at}. Mismatch is the share of unmasked pixels that differ by more than ${FLAT_TOLERANCE} level in a channel; masks cover shadows, backdrop blur and traffic lights. Named regions are the states.json family's regions, by mismatch. Solid regions are touching ${REGION_CELL_PT} pt cells where differing pixels form areas at least ${2 * SOLID_RADIUS_PX + 1} px across (fills, borders and boxes that moved or changed colour, not text antialiasing alone), as [x, y, width, height] in points.`, ""];
  for (const [surface, entries] of Object.entries(report.surfaces)) {
    lines.push(`## ${surface}`, "", "| State | Mismatch % | Named regions | Solid regions |", "| --- | --- | --- | --- |");
    for (const entry of entries) {
      const regions = entry.regions.map((region) => `${region.within ? `${region.within} ` : ""}[${region.rect.join(", ")}]`).join("; ");
      const mismatch = entry.mismatch_percent === null ? `${entry.result}: ${entry.reason}` : String(entry.mismatch_percent);
      const named = (entry.named_regions ?? []).slice(0, TOP_REGIONS).map((region) => `${region.name} ${region.mismatch_percent}`).join("; ");
      lines.push(`| ${entry.state} | ${mismatch} | ${named || "no family"} | ${regions || "none"} |`);
    }
    lines.push("");
  }
  return `${lines.join("\n")}\n`;
}

export function notAccepted(results, phase) {
  return results.filter((entry) => entry.result !== "skipped" && entry.accepted_through < phase);
}

export function skipFailures(results, phase) {
  return results
    .filter((entry) => entry.result === "skipped" && !(entry.deferred && entry.deferred.phase > phase))
    .map((entry) => `parity: skipped state ${entry.state} is not deferred past phase ${phase}: ${entry.reason}`);
}

export function deferredStates(results) {
  return results.filter((entry) => entry.result === "skipped" && entry.deferred).map((entry) => ({ state: entry.state, phase: entry.deferred.phase, reason: entry.deferred.reason }));
}

export function phaseSummary(results) {
  const judged = results.filter((entry) => entry.result !== "skipped");
  return PHASES.map((phase) => ({ phase, accepted: judged.filter((entry) => entry.accepted_through >= phase).length, of: judged.length }));
}

async function run(command, args, timeoutMs) {
  try {
    const { code, stderr } = await runGroup(command, args, { timeoutMs });
    return { code: code ?? 1, stderr };
  } catch (error) {
    return { code: 1, stderr: String(error.message) };
  }
}

export function mockCommand(packageDir, args) {
  const repository = resolve(packageDir, "..", "..");
  const installed = join(repository, "node_modules", ".pnpm", "lock.yaml");
  if (!existsSync(join(packageDir, "node_modules", "tsx", "package.json")) || !existsSync(installed)) throw new Error(`desktop/mock-server dependencies are missing in ${repository}: run \`pnpm install\` there first; the parity tools never install`);
  if (!readFileSync(installed).equals(readFileSync(join(repository, "pnpm-lock.yaml")))) throw new Error(`desktop/mock-server dependencies in ${repository} are outdated: pnpm-lock.yaml differs from node_modules/.pnpm/lock.yaml, the lockfile of its last install; run \`pnpm install\` there first; the parity tools never install`);
  return { program: process.execPath, args: ["--import", "tsx", "src/server.ts", ...args], cwd: packageDir };
}

export async function startMockServer(args, { signal, command = mockCommand(MOCK_PACKAGE, args), startMs = MOCK_START_MS } = {}) {
  const { child, group, stop } = launchGroup(command.program, command.args, { cwd: command.cwd });
  let output = "";
  const tail = () => output.trim().split("\n").slice(-2).join(" ");
  return await new Promise((resolveStart, rejectStart) => {
    let settled = false;
    const fail = (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", abort);
      stop().then(() => rejectStart(error), (stopError) => rejectStart(new Error(`${error.message}; ${stopError.message}`)));
    };
    const timer = setTimeout(() => fail(new Error(`mock server ${args.join(" ")} printed no url within ${startMs} ms: ${tail()}`)), startMs);
    const abort = () => fail(signal.reason ?? new Error("mock startup aborted"));
    signal?.addEventListener("abort", abort, { once: true });
    const onData = (chunk) => {
      output += chunk;
      for (const line of output.split("\n")) {
        const match = MOCK_LINE.exec(line.trim());
        if (match && !settled) {
          settled = true;
          clearTimeout(timer);
          signal?.removeEventListener("abort", abort);
          const showcase = SHOWCASE_LINE.exec(output);
          resolveStart({ url: match[1], ticket: match[2], group, stop, ...(showcase ? { showcase: JSON.parse(showcase[1]) } : {}) });
        }
      }
    };
    child.stdout.on("data", onData);
    child.stderr.on("data", (chunk) => { output += chunk; });
    child.once("exit", (code, exitSignal) => fail(new Error(`mock server ${args.join(" ")} exited ${code ?? exitSignal} before printing its url: ${tail()}`)));
    child.once("error", (error) => fail(error));
    if (signal?.aborted) abort();
  });
}

export async function runCompare({ app, nativeBin, baseline, stateIds, out, states, families = {}, approvals, startMock = startMockServer }) {
  const platform = basename(baseline);
  const candidates = states.filter((state) => state.app === app && state.platform === platform);
  if (!candidates.length) throw new Error(`no ${app} states for platform "${platform}"; --baseline must be the <out>/<platform> directory capture-baseline wrote`);
  const selected = stateIds === "all" ? candidates : stateIds.map((id) => candidates.find((state) => state.id === id) ?? id);
  const unknown = selected.filter((state) => typeof state === "string");
  if (unknown.length) throw new Error(`unknown ${platform} ${app} states: ${unknown.join(", ")}`);
  for (const approval of approvals.filter((item) => item.region !== undefined)) {
    const state = candidates.find((item) => item.id === approval.state);
    if (state && !stateRegions(state, families).some((region) => region.name === approval.region)) throw new Error(`approvals.toml approval for ${approval.state} names region ${approval.region}, which that state does not have`);
  }
  const results = [];
  for (const state of selected) {
    const baselinePath = join(baseline, state.composition, state.app, `${state.id}.png`);
    const nativePath = join(out, "native", `${state.id}.png`);
    const dataRoot = join(out, "data", state.id);
    rmSync(nativePath, { force: true });
    rmSync(dataRoot, { recursive: true, force: true });
    mkdirSync(dirname(nativePath), { recursive: true });
    mkdirSync(dataRoot, { recursive: true });
    const serving = mockServing(state);
    if (serving.skip) {
      results.push({ state: state.id, result: "skipped", diff_ratio: null, baseline: baselinePath, native: nativePath, diff: null, regions: [], accepted_through: 0, reason: serving.skip, ...(state.deferred ? { deferred: state.deferred } : {}) });
      continue;
    }
    let capture;
    let mock;
    try {
      mock = await startMock(serving.args);
      capture = await run(nativeBin, ["--screenshot", state.id, "--out", nativePath, "--mock-url", mock.url, "--ticket", mock.ticket, "--data-root", dataRoot], NATIVE_CAPTURE_MS);
    } catch (error) {
      capture = { code: 1, stderr: error.message };
    } finally {
      await mock?.stop();
    }
    const entry = compareImages({ state: state.id, regions: stateRegions(state, families), baselinePath, nativePath, diffPath: join(out, "diff", `${state.id}.png`), approvals });
    if (capture.code !== 0 && entry.result === "missing") entry.reason = `${entry.reason}; ${basename(nativeBin)} exited ${capture.code}: ${capture.stderr.trim().split("\n").pop() ?? ""}`;
    results.push(entry);
  }
  const report = { generated_at: new Date().toISOString(), app, baseline, results, phases: phaseSummary(results), deferred: deferredStates(results) };
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  return report;
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { app: { type: "string" }, "native-bin": { type: "string" }, baseline: { type: "string" }, states: { type: "string" }, out: { type: "string" }, phase: { type: "string" }, flat: { type: "boolean" }, dir: { type: "string" } } });
  if (values.flat) {
    if (!values.dir) throw new Error("usage: compare.mjs --flat --dir <style.mjs output>");
    const { recompareFlat } = await import("./style.mjs");
    const report = recompareFlat(values.dir);
    console.log(`style: ${Object.values(report.surfaces).flat().length} states compared again; report ${join(resolve(values.dir), "index.md")}`);
    return;
  }
  for (const name of ["app", "native-bin", "baseline", "states", "out"]) if (!values[name]) throw new Error(`missing --${name}; usage: compare.mjs --app <minicode|minibot> --native-bin <path> --baseline <dir>/<platform> --states <id,…|all> --out <dir> [--phase <1-${FINAL_PHASE}>]`);
  const phase = values.phase === undefined ? FINAL_PHASE : Number(values.phase);
  if (!PHASES.includes(phase)) throw new Error(`--phase must be an integer from 1 to ${FINAL_PHASE}, got ${values.phase}`);
  const { families, states } = loadParity();
  const report = await runCompare({
    app: values.app,
    nativeBin: resolve(values["native-bin"]),
    baseline: resolve(values.baseline),
    stateIds: values.states === "all" ? "all" : values.states.split(",").map((id) => id.trim()).filter(Boolean),
    out: resolve(values.out),
    states,
    families,
    approvals: loadApprovals(readFileSync(APPROVALS_PATH, "utf8")),
  });
  const counts = Object.fromEntries(RESULTS.map((result) => [result, report.results.filter((entry) => entry.result === result).length]));
  for (const entry of report.results.filter((item) => item.reason)) console.error(`${entry.result} ${entry.state}: ${entry.reason}`);
  console.log(`parity: ${counts.same} same, ${counts.approved} approved, ${counts.unapproved} unapproved, ${counts.missing} missing, ${counts.skipped} skipped; report ${join(resolve(values.out), "report.json")}`);
  console.log(`parity phases: ${report.phases.map((entry) => `phase ${entry.phase} ${entry.accepted}/${entry.of}`).join(", ")}`);
  const unassigned = skipFailures(report.results, phase);
  for (const line of unassigned) console.error(line);
  const short = notAccepted(report.results, phase);
  if (short.length) console.error(`parity: ${short.length} states are not accepted for phase ${phase}: ${short.map((entry) => entry.state).join(", ")}`);
  if (unassigned.length || short.length) process.exit(1);
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`compare: ${error.message}`);
    process.exit(1);
  });
}
