import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rename, rm } from "node:fs/promises";
import { realpathSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { createInterface } from "node:readline/promises";
import { runningAppsScript } from "./install.mjs";

const QUIT_DEADLINE_MS = 10_000;
const QUIT_POLL_MS = 200;
const native = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const WIDGET = {
  name: "Minicode Widget",
  bundleIdentifier: "com.mikeben.minicode-widget",
  executable: "minicode-widget",
  sources: join(native, "apps/minicode-widget/bundle"),
};

export async function workspaceVersion(manifest = join(native, "Cargo.toml")) {
  const text = await readFile(manifest, "utf8");
  const section = /\[workspace\.package\]([^[]*)/.exec(text)?.[1] ?? "";
  const version = /^version\s*=\s*"([^"]+)"/m.exec(section)?.[1];
  if (!version) throw new Error(`${manifest} names no [workspace.package] version`);
  return version;
}

export function widgetPlan({ root = native, home = homedir(), identity, version }) {
  const out = join(root, "target/package/minicode-widget");
  const app = join(out, `${WIDGET.name}.app`);
  const contents = join(app, "Contents");
  const plist = join(contents, "Info.plist");
  const installed = join(home, "Applications", `${WIDGET.name}.app`);
  const sign = identity && identity !== "-" ? identity : "-";
  return {
    app,
    installed,
    adHoc: sign === "-",
    build: [
      ["cargo", ["build", "--locked", "--release", "-p", WIDGET.executable]],
      ["/bin/rm", ["-rf", app]],
      ["/bin/mkdir", ["-p", join(contents, "MacOS"), join(contents, "Resources")]],
      ["/bin/cp", [join(root, "target/release", WIDGET.executable), join(contents, "MacOS", WIDGET.executable)]],
      ["/bin/cp", [join(WIDGET.sources, "Info.plist"), plist]],
      ["/bin/cp", [join(WIDGET.sources, "icon.icns"), join(contents, "Resources/icon.icns")]],
      ["/usr/bin/plutil", ["-replace", "CFBundleShortVersionString", "-string", version, plist]],
      ["/usr/bin/plutil", ["-replace", "CFBundleVersion", "-string", version, plist]],
      ["/usr/bin/codesign", ["--force", "--options", "runtime", "--sign", sign, app]],
      ["/usr/bin/codesign", ["--verify", "--strict", app]],
    ],
  };
}

function command(program, args, { cwd = native, capture = false } = {}) {
  return new Promise((resolveExit, reject) => {
    let stdout = "";
    const child = spawn(program, args, { cwd, stdio: ["inherit", capture ? "pipe" : "inherit", "inherit"] });
    child.stdout?.on("data", bytes => { stdout += bytes; });
    child.once("error", reject);
    child.once("close", (code, signal) => {
      if (code === 0) resolveExit(stdout.trim());
      else reject(new Error(`${program} ${args.join(" ")} ended with ${signal ?? `exit ${code}`}`));
    });
  });
}

async function runningWidgets(action) {
  const script = runningAppsScript(WIDGET, action);
  const result = await command("/usr/bin/osascript", ["-l", "JavaScript", "-e", script], { capture: true });
  if (!/^\d+$/.test(result)) throw new Error(`Cannot determine whether ${WIDGET.name} is running: ${result}`);
  return Number(result);
}

async function quitRunning() {
  if ((await runningWidgets("count")) === 0) return;
  if (!process.stdin.isTTY || !process.stdout.isTTY) throw new Error(`${WIDGET.name} is running. Use a TTY to confirm Quit, or quit it yourself first.`);
  const tty = createInterface({ input: process.stdin, output: process.stdout });
  let answer;
  try { answer = await tty.question(`Quit running ${WIDGET.name} and replace it? [y/N] `); }
  finally { tty.close(); }
  if (!/^y(es)?$/i.test(answer.trim())) throw new Error("Installation cancelled.");
  await runningWidgets("terminate");
  await quitWithin(() => runningWidgets("count"));
}

export async function quitWithin(count, { deadline = QUIT_DEADLINE_MS, every = QUIT_POLL_MS } = {}) {
  const until = Date.now() + deadline;
  for (;;) {
    const left = await count();
    if (left === 0) return;
    if (Date.now() >= until) throw new Error(`${WIDGET.name} is still running ${deadline} ms after Quit (${left} running). Finish quitting it, then install again.`);
    await new Promise((resolveWait) => setTimeout(resolveWait, every));
  }
}

async function replace(app, installed) {
  const applications = dirname(installed);
  await mkdir(applications, { recursive: true });
  const staging = await mkdtemp(join(applications, ".minicode-widget-install-"));
  const copy = join(staging, `${WIDGET.name}.app`);
  const backup = join(staging, "previous.app");
  let keepBackup = false;
  try {
    await command("/usr/bin/ditto", [app, copy]);
    let previous = false;
    try { await rename(installed, backup); previous = true; }
    catch (error) { if (error.code !== "ENOENT") throw error; }
    try { await rename(copy, installed); }
    catch (error) {
      if (previous) {
        try { await rename(backup, installed); }
        catch (rollback) {
          keepBackup = true;
          throw new Error(`Replacement failed: ${error.message}; restore failed: ${rollback.message}. Previous app kept at ${backup}`);
        }
      }
      throw error;
    }
  } finally {
    if (!keepBackup) await rm(staging, { recursive: true, force: true });
  }
}

export async function installWidget({ dry = false, identity = process.env.MINICODE_CODESIGN_IDENTITY } = {}) {
  if (!dry && process.platform !== "darwin") throw new Error("install:widget requires macOS");
  const plan = widgetPlan({ identity, version: await workspaceVersion() });
  if (plan.adHoc) console.log("Signed ad hoc: set MINICODE_CODESIGN_IDENTITY so macOS keeps this app's login item and permissions across rebuilds.");
  for (const [program, args] of plan.build) {
    console.log(`${program} ${args.join(" ")}`);
    if (!dry) await command(program, args);
  }
  console.log(`Quit a running ${WIDGET.name} after asking, replace ${plan.installed} keeping the previous app until the new one is in place, then open it`);
  if (dry) return plan;
  await quitRunning();
  await replace(plan.app, plan.installed);
  await command("/usr/bin/open", [plan.installed]);
  console.log(`Installed ${plan.installed}`);
  return plan;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({ options: { "dry-run": { type: "boolean", default: false } } });
  installWidget({ dry: values["dry-run"] }).catch(error => {
    console.error(`install-widget: ${error.message}`);
    process.exitCode = 1;
  });
}
