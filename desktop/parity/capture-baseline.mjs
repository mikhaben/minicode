import { execFileSync } from "node:child_process";
import { launchGroup, runGroup } from "../scripts/process-group.mjs";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, realpathSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, relative, isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const here = dirname(fileURLToPath(import.meta.url));
export const STATES_PATH = join(here, "states.json");
const PAGE_SCRIPT = join(here, "harness", "page.js");
const GLASS_SOURCE = join(here, "harness", "glass-capture.swift");
const BACKDROP = join(here, "harness", "backdrop.png");
export const BASELINE_REVISION = "2480398f687a780d56f9f025c1c43c9c87454e66";
const APPS = Object.fromEntries(["minicode", "minibot"].map(app => [app, ["apps", `${app}-pc`].join("/")]));
const PLATFORMS = ["macos", "linux"];
const COMPOSITIONS = ["browser", "native-glass", "native-window"];
export const VIEWPORT = [1440, 900];
const DEVICE_SCALE = 2;
const SERVER_START_MS = 90_000;
const INSTALL_MS = 600_000;
const GLASS_CAPTURE_MS = 120_000;
const STATE_TIMEOUT_MS = 15_000;

export const FINAL_PHASE = 5;
export const WINDOW_REGION = "window";

function checkFamilies(families) {
  if (typeof families !== "object" || families === null || Array.isArray(families)) throw new Error("states.json families must map family names to { regions }");
  for (const [family, { regions, ...extra }] of Object.entries(families)) {
    const where = `states.json family ${family}`;
    if (Object.keys(extra).length) throw new Error(`${where}: unknown fields ${Object.keys(extra).join(", ")}`);
    if (!Array.isArray(regions) || !regions.length) throw new Error(`${where}: regions must be a non-empty list`);
    const names = new Set();
    for (const region of regions) {
      const name = region?.name;
      if (typeof name !== "string" || !/^[a-z0-9][a-z0-9-]*$/.test(name)) throw new Error(`${where}: region name ${JSON.stringify(name)} must be lowercase letters, digits and dashes`);
      if (name === WINDOW_REGION) throw new Error(`${where}: region name ${WINDOW_REGION} is the whole window, which every family judges at phase ${FINAL_PHASE}`);
      if (names.has(name)) throw new Error(`${where}: duplicate region ${name}`);
      names.add(name);
      if (!Number.isInteger(region.phase) || region.phase < 1 || region.phase > FINAL_PHASE) throw new Error(`${where}: region ${name} phase must be an integer from 1 to ${FINAL_PHASE}, got ${JSON.stringify(region.phase)}`);
      const rect = region.rect;
      const [x, y, width, height] = Array.isArray(rect) ? rect : [];
      if (!Array.isArray(rect) || rect.length !== 4 || !rect.every(Number.isFinite) || width <= 0 || height <= 0 || x < 0 || y < 0 || x + width > VIEWPORT[0] || y + height > VIEWPORT[1]) {
        throw new Error(`${where}: region ${name} rect must be [x, y, width, height] in points inside ${VIEWPORT.join("x")}, got ${JSON.stringify(rect)}`);
      }
      const unknown = Object.keys(region).filter((field) => !["name", "phase", "rect"].includes(field));
      if (unknown.length) throw new Error(`${where}: region ${name} has unknown fields ${unknown.join(", ")}`);
    }
  }
  return families;
}

export function checkDeferred(deferred, where) {
  if (typeof deferred !== "object" || deferred === null || Array.isArray(deferred)) throw new Error(`${where}: deferred must be { phase, reason }`);
  const { phase, reason, ...extra } = deferred;
  if (!Number.isInteger(phase) || phase < 2 || phase > FINAL_PHASE) throw new Error(`${where}: deferred.phase must be an integer from 2 to ${FINAL_PHASE}, got ${JSON.stringify(phase)}`);
  if (typeof reason !== "string" || !reason.trim()) throw new Error(`${where}: deferred.reason must be a non-empty string`);
  if (Object.keys(extra).length) throw new Error(`${where}: deferred has unknown fields ${Object.keys(extra).join(", ")}`);
}

export function loadParity(path = STATES_PATH) {
  const { families, states, ...extra } = JSON.parse(readFileSync(path, "utf8"));
  if (Object.keys(extra).length) throw new Error(`states.json has unknown top-level fields ${Object.keys(extra).join(", ")}`);
  if (!Array.isArray(states)) throw new Error("states.json states must be a list");
  checkFamilies(families);
  const seen = new Set();
  for (const state of states) {
    const where = `states.json entry ${JSON.stringify(state.id)}`;
    if (typeof state.id !== "string" || !/^[a-z0-9][a-z0-9.-]*$/.test(state.id)) throw new Error(`${where}: id must be lowercase letters, digits, dots and dashes`);
    if (!(state.app in APPS)) throw new Error(`${where}: app must be one of ${Object.keys(APPS).join(", ")}`);
    if (!PLATFORMS.includes(state.platform)) throw new Error(`${where}: platform must be one of ${PLATFORMS.join(", ")}`);
    if (!COMPOSITIONS.includes(state.composition)) throw new Error(`${where}: composition must be one of ${COMPOSITIONS.join(", ")}`);
    if (state.composition === "native-glass" && (state.platform !== "macos" || state.app !== "minicode")) throw new Error(`${where}: native-glass exists only for Minicode on macOS`);
    if (state.composition === "native-window" && (state.platform !== "macos" || state.app !== "minibot")) throw new Error(`${where}: native-window exists only for MiniBot on macOS`);
    if (typeof state.url !== "string" || !state.url.startsWith("/")) throw new Error(`${where}: url must be a path on the app's dev server`);
    if (!Array.isArray(state.actions)) throw new Error(`${where}: actions must be a list`);
    if (typeof state.expect !== "string" || !state.expect) throw new Error(`${where}: expect must be a selector`);
    if (JSON.stringify(state.viewport) !== JSON.stringify(VIEWPORT)) throw new Error(`${where}: viewport must be ${JSON.stringify(VIEWPORT)}`);
    if (state.storage !== undefined && (typeof state.storage !== "object" || Object.values(state.storage).some((value) => typeof value !== "string"))) throw new Error(`${where}: storage must map keys to strings`);
    if (state.family !== undefined && !Object.hasOwn(families, state.family)) throw new Error(`${where}: family ${JSON.stringify(state.family)} is not in states.json families`);
    if (state.deferred !== undefined) checkDeferred(state.deferred, where);
    const key = `${state.platform}/${state.id}`;
    if (seen.has(key)) throw new Error(`${where}: duplicate id on ${state.platform}`);
    seen.add(key);
  }
  return { families, states };
}

export function loadStates(path = STATES_PATH) {
  return loadParity(path).states;
}

export function stateRegions(state, families) {
  const window = [0, 0, ...VIEWPORT];
  if (state.family === undefined) return [{ name: WINDOW_REGION, phase: 1, rect: window }];
  return [...families[state.family].regions, { name: WINDOW_REGION, phase: FINAL_PHASE, rect: window }];
}

export function selectStates(states, { platform, ids }) {
  const matching = states.filter((state) => state.platform === platform);
  if (!ids) return matching;
  const unknown = ids.filter((id) => !matching.some((state) => state.id === id));
  if (unknown.length) throw new Error(`unknown ${platform} state ids: ${unknown.join(", ")}`);
  return matching.filter((state) => ids.includes(state.id));
}

export function baselinePath(out, state) {
  return join(out, state.platform, state.composition, state.app, `${state.id}.png`);
}

export const FLAT_COMPOSITION = "flat";
export const NO_EFFECTS_CSS = "*, *::before, *::after { box-shadow: none !important; text-shadow: none !important; backdrop-filter: none !important; -webkit-backdrop-filter: none !important; }";

export function seeThrough(state) {
  return state.url.startsWith("/quick-composer.html");
}

export function flatPath(out, state, suffix = "") {
  return join(out, state.platform, FLAT_COMPOSITION, state.app, `${state.id}${suffix}.png`);
}

export function nativeWindow(conf, source) {
  const window = conf.app?.windows?.find((entry) => entry.label === "main");
  if (!window) throw new Error(`${source} has no main window`);
  if (window.titleBarStyle !== "Overlay" || window.hiddenTitle !== true) throw new Error(`${source}: native-window needs the main window's titleBarStyle "Overlay" and hiddenTitle true, got ${JSON.stringify(window.titleBarStyle)} and ${JSON.stringify(window.hiddenTitle)}`);
  if (JSON.stringify([window.width, window.height]) !== JSON.stringify(VIEWPORT)) throw new Error(`${source}: the main window is ${window.width}x${window.height}, the baseline needs ${VIEWPORT.join("x")}`);
  const { x, y } = window.trafficLightPosition ?? {};
  if (!Number.isFinite(x) || !Number.isFinite(y)) throw new Error(`${source}: the main window has no trafficLightPosition {x, y}`);
  if (!/^#[0-9a-fA-F]{6}$/.test(window.backgroundColor ?? "")) throw new Error(`${source}: the main window's backgroundColor must be #RRGGBB, got ${JSON.stringify(window.backgroundColor)}`);
  return { title: window.title, background: window.backgroundColor, trafficLights: [x, y] };
}

export function readNativeWindow(checkout, app) {
  const path = join(checkout, APPS[app], "src-tauri", "tauri.conf.json");
  return nativeWindow(JSON.parse(readFileSync(path, "utf8")), path);
}

function pageCall(state) {
  const args = { id: state.id, actions: state.actions, expect: state.expect, timeoutMs: STATE_TIMEOUT_MS };
  return JSON.stringify(args);
}

export async function captureStates({ states, out, origins, glassBinary, windows = {}, flat = false, log = console.log }) {
  const pageScript = readFileSync(PAGE_SCRIPT, "utf8");
  const failures = [];
  const browserStates = flat ? states : states.filter((state) => state.composition === "browser");
  const harnessStates = flat ? [] : states.filter((state) => state.composition !== "browser");
  if (browserStates.length) {
    const { webkit } = await import("playwright");
    const browser = await webkit.launch();
    try {
      for (const state of browserStates) {
        const context = await browser.newContext({ viewport: { width: VIEWPORT[0], height: VIEWPORT[1] }, deviceScaleFactor: DEVICE_SCALE, colorScheme: "dark", reducedMotion: "no-preference" });
        try {
          if (state.storage) await context.addInitScript((entries) => { for (const [key, value] of Object.entries(entries)) localStorage.setItem(key, value); }, state.storage);
          const page = await context.newPage();
          const failed = await serverErrors(page);
          await page.goto(new URL(state.url, origins[state.app]).href);
          if (flat && state.app === "minicode" && !seeThrough(state)) {
            await page.addStyleTag({ content: "html { background: var(--mc-bg) !important; }" });
          }
          try {
            await page.evaluate(`(async () => { ${pageScript}\nreturn await runState(${pageCall(state)}); })()`);
          } catch (error) {
            throw failed.length ? new Error(`${error.message.split("\n")[0]}; ${await describeServerError(failed[0])}`) : error;
          }
          const path = flat ? flatPath(out, state) : baselinePath(out, state);
          mkdirSync(dirname(path), { recursive: true });
          await page.screenshot({ path, animations: "disabled", caret: "hide", omitBackground: flat && seeThrough(state) });
          if (flat) {
            await page.addStyleTag({ content: NO_EFFECTS_CSS });
            await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
            await page.screenshot({ path: flatPath(out, state, ".noeffects"), animations: "disabled", caret: "hide", omitBackground: seeThrough(state) });
          }
          log(`captured ${state.platform}/${flat ? FLAT_COMPOSITION : state.composition}/${state.app}/${state.id}`);
        } catch (error) {
          failures.push(`${state.id}: ${String(error.message ?? error).split("\n")[0]}`);
        } finally {
          await context.close();
        }
      }
    } finally {
      await browser.close();
    }
  }
  for (const state of harnessStates) {
    const path = baselinePath(out, state);
    mkdirSync(dirname(path), { recursive: true });
    const url = new URL(state.url, origins[state.app]).href;
    const window = state.composition === "native-window" ? ["--window", JSON.stringify(windows[state.app])] : [];
    const result = await run(glassBinary, ["--composition", state.composition, ...window, "--url", url, "--page", PAGE_SCRIPT, "--state", pageCall(state), "--out", path, "--backdrop", BACKDROP, "--storage", JSON.stringify(state.storage ?? {})], { timeoutMs: GLASS_CAPTURE_MS });
    if (result.code === 0) log(`captured ${state.platform}/${state.composition}/${state.app}/${state.id}`);
    else failures.push(`${state.id}: ${result.stderr.trim().split("\n").pop() || `glass harness exited ${result.code}`}`);
  }
  return failures;
}

async function serverErrors(page) {
  const failed = [];
  page.on("response", (response) => {
    if (response.status() >= 500) failed.push(response.url());
  });
  return failed;
}

async function describeServerError(url) {
  const body = await (await fetch(url)).text();
  const message = /"message":"((?:\\.|[^"\\])*)"/.exec(body)?.[1];
  return `${url} answered ${message ? JSON.parse(`"${message}"`) : "a server error"}`;
}

async function checkServers(origins) {
  const { webkit } = await import("playwright");
  const browser = await webkit.launch();
  try {
    for (const [app, origin] of Object.entries(origins)) {
      const page = await browser.newPage();
      const failed = await serverErrors(page);
      await page.goto(origin, { waitUntil: "networkidle" });
      if (failed.length) throw new Error(`the ${app} dev server cannot serve the app: ${await describeServerError(failed[0])}`);
      await page.close();
    }
  } finally {
    await browser.close();
  }
}

export async function run(command, args, { cwd, timeoutMs, env } = {}) {
  const { code, stdout, stderr } = await runGroup(command, args, { cwd, env, timeoutMs });
  return { code: code ?? 1, stdout, stderr };
}

async function freePort() {
  return await new Promise((resolve, reject) => {
    const server = createServer();
    server.unref();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

export async function startVite(appDir) {
  const port = await freePort();
  const { child, stop } = launchGroup("pnpm", ["exec", "vite", "--port", String(port), "--strictPort", "--host", "127.0.0.1"], { cwd: appDir });
  let output = "";
  child.stdout.on("data", (chunk) => { output += chunk; });
  child.stderr.on("data", (chunk) => { output += chunk; });
  const origin = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + SERVER_START_MS;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      await stop();
      throw new Error(`vite for ${appDir} exited ${child.exitCode}: ${output.trim().split("\n").slice(-3).join(" ")}`);
    }
    try {
      const response = await fetch(origin);
      if (response.ok) return { origin, stop };
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
  }
  await stop();
  throw new Error(`vite for ${appDir} did not answer on ${origin} within ${SERVER_START_MS} ms`);
}

function repoRoot() {
  return execFileSync("git", ["-C", here, "rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
}

function insideDirectory(path, directory) {
  const rel = relative(directory, path);
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
}

export async function buildGlassHarness(directory) {
  const binary = join(directory, "glass-capture");
  const result = await run("xcrun", ["swiftc", "-O", GLASS_SOURCE, "-o", binary], { timeoutMs: 300_000 });
  if (result.code !== 0) throw new Error(`cannot build the glass harness: ${result.stderr.trim()}`);
  return binary;
}

function git(root, args) {
  return execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
}

export function reusableCheckout(root, rev, { head = git(root, ["rev-parse", "HEAD"]), resolved = git(root, ["rev-parse", "--verify", `${rev}^{commit}`]), dirty = git(root, ["status", "--porcelain", "--", "apps", "packages", "package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml"]) } = {}) {
  return resolved === head && dirty === "";
}

export async function withReactApps({ rev, apps }, use) {
  const root = repoRoot();
  historicalRevision(root, rev, apps);
  if (reusableCheckout(root, rev)) return await serveReactApps({ checkout: root, apps, rev }, use);
  const scratch = realpathSync(mkdtempSync(join(tmpdir(), "native-parity-")));
  if (insideDirectory(scratch, root)) throw new Error(`temporary directory ${scratch} is inside the repository`);
  const checkout = join(scratch, "checkout");
  const servers = [];
  let worktreeAdded = false;
  const removeCheckout = () => {
    if (worktreeAdded) {
      try {
        execFileSync("git", ["-C", root, "worktree", "remove", "--force", checkout], { stdio: "ignore" });
      } catch {
        execFileSync("git", ["-C", root, "worktree", "prune"], { stdio: "ignore" });
      }
    }
    rmSync(scratch, { recursive: true, force: true });
  };
  const interrupted = (signal) => {
    for (const server of servers) void server.stop().catch(() => {});
    removeCheckout();
    process.exit(signal === "SIGINT" ? 130 : 143);
  };
  process.once("SIGINT", interrupted);
  process.once("SIGTERM", interrupted);
  try {
    execFileSync("git", ["-C", root, "worktree", "add", "--detach", checkout, rev], { stdio: "ignore" });
    worktreeAdded = true;
    const install = await run("pnpm", ["install", "--frozen-lockfile", "--prefer-offline"], { cwd: checkout, timeoutMs: INSTALL_MS });
    if (install.code !== 0) throw new Error(`pnpm install at ${rev} failed: ${install.stderr.trim().split("\n").slice(-3).join(" ")}`);
    return await serveReactApps({ checkout, apps, rev, scratch, servers }, use);
  } finally {
    process.off("SIGINT", interrupted);
    process.off("SIGTERM", interrupted);
    removeCheckout();
  }
}

export function historicalRevision(root, rev, apps) {
  if (!/^[a-f0-9]{40}$/.test(rev ?? "")) throw new Error(`historical React capture requires an immutable 40-character commit, not ${rev}; baseline: ${BASELINE_REVISION}`);
  for (const app of apps) {
    if (!Object.hasOwn(APPS, app)) throw new Error(`unknown historical app ${app}`);
    try {
      execFileSync("git", ["-C", root, "cat-file", "-e", `${rev}:${APPS[app]}/package.json`], { stdio: "pipe", timeout: 5000 });
    } catch {
      throw new Error(`historical React app ${app} is absent at ${rev}; use baseline ${BASELINE_REVISION}`);
    }
  }
}

async function serveReactApps({ checkout, apps, rev, scratch = checkout, servers = [] }, use) {
  try {
    const origins = {};
    for (const app of apps) {
      const server = await startVite(join(checkout, APPS[app]));
      servers.push(server);
      origins[app] = server.origin;
    }
    await checkServers(origins);
    return await use({ scratch, checkout, origins, rev: git(checkout, ["rev-parse", "HEAD"]) });
  } finally {
    const stopped = await Promise.allSettled(servers.map((server) => server.stop()));
    servers.length = 0;
    const failed = stopped.find((result) => result.status === "rejected");
    if (failed) throw failed.reason;
  }
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { rev: { type: "string" }, platform: { type: "string" }, out: { type: "string" }, states: { type: "string" }, flat: { type: "boolean" } } });
  if (!values.rev || !values.platform || !values.out) throw new Error("usage: capture-baseline.mjs --rev <revision> --platform <macos|linux> --out <dir> [--states <id,…>] [--flat]");
  const platformOs = { macos: "darwin", linux: "linux" }[values.platform];
  if (!platformOs) throw new Error(`--platform must be one of ${PLATFORMS.join(", ")}`);
  if (process.platform !== platformOs) throw new Error(`${values.platform} states are captured on ${values.platform}; this is ${process.platform}`);
  const states = selectStates(loadStates(), { platform: values.platform, ids: values.states?.split(",").map((id) => id.trim()).filter(Boolean) });
  if (!states.length) throw new Error(`no ${values.platform} states to capture`);

  const apps = [...new Set(states.map((state) => state.app))];
  await withReactApps({ rev: values.rev, apps }, async ({ scratch, checkout, origins }) => {
    const flat = values.flat === true;
    const glassBinary = !flat && states.some((state) => state.composition !== "browser") ? await buildGlassHarness(scratch) : undefined;
    const windows = Object.fromEntries(apps.filter((app) => states.some((state) => state.app === app && state.composition === "native-window")).map((app) => [app, readNativeWindow(checkout, app)]));
    const failures = await captureStates({ states, out: values.out, origins, glassBinary, windows, flat });
    if (failures.length) {
      for (const failure of failures) console.error(`failed ${failure}`);
      throw new Error(`${failures.length} of ${states.length} states failed`);
    }
    console.log(`baseline: ${states.length} states`);
  });
}

if (process.argv[1] && process.argv[1] !== "-" && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`capture-baseline: ${error.message}`);
    process.exit(1);
  });
}
