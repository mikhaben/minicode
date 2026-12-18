import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rename, rm } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createInterface } from "node:readline/promises";
import { bundlePath } from "./package-macos.mjs";
import { checkAppIdentity } from "./app-identity.mjs";
import { BACKEND } from "./build-payload.mjs";
import { downloadAssets, releaseRepository, validatePackagedPayload, verifyHash } from "./payload.mjs";

const repository = fileURLToPath(new URL("../../", import.meta.url));
const versionPath = app => join(app, "Contents/Resources/host-payload/version.json");

function command(cwd, program, args, env = {}, capture = false) {
  return new Promise((resolveExit, reject) => {
    let stdout = "";
    const child = spawn(program, args, {
      cwd, env: { ...process.env, ...env },
      stdio: ["inherit", capture ? "pipe" : "inherit", "inherit"],
    });
    child.stdout?.on("data", bytes => { stdout += bytes; });
    child.once("error", reject);
    child.once("close", (code, signal) => {
      if (code === 0) resolveExit(stdout.trim());
      else reject(new Error(`${program} ${args.join(" ")} ended with ${signal ?? `exit ${code}`}`));
    });
  });
}

async function buildId(app) {
  const path = versionPath(app);
  const value = JSON.parse(await readFile(path, "utf8"));
  if (typeof value.buildId !== "string" || !value.buildId) throw new Error(`Missing buildId in ${path}`);
  return value.buildId;
}

export async function requireCommittedPayload(path, backend, { allowUnstamped = false } = {}) {
  const { stamp } = JSON.parse(await readFile(path, "utf8"));
  if (!stamp && allowUnstamped) return;
  if (!stamp) throw new Error(`${path} has no build stamp, so the shared daemon can't order it against another app's build. Build the payload from a Git checkout of the backend at ${backend}.`);
  if (stamp.dirty) throw new Error(`The backend payload was built from uncommitted changes in ${backend} on top of ${stamp.commit.slice(0, 8)}. Commit or stash them, then run install:app again.`);
}

export async function downloadAppRelease(app, tag, { gh, root = repository } = {}) {
  const releaseRepo = releaseRepository(root);
  const staging = await mkdtemp(join(tmpdir(), "minicode-release-"));
  try {
    await downloadAssets(releaseRepo, tag, [app.archiveName, "SHA256SUMS"], staging, gh);
    const sums = await readFile(join(staging, "SHA256SUMS"), "utf8");
    const matches = sums.split(/\r?\n/).map(line => /^([a-f0-9]{64}) [ *](.+)$/.exec(line))
      .filter(match => match?.[2] === app.archiveName);
    if (matches.length !== 1) throw new Error(`SHA256SUMS: expected one checksum for ${app.archiveName}, actual ${matches.length}`);
    const archive = join(staging, app.archiveName);
    await verifyHash(archive, matches[0][1]);
    const extracted = join(staging, "extracted");
    await command(staging, "/usr/bin/ditto", ["-x", "-k", archive, extracted]);
    const bundle = join(extracted, `${app.bundleName ?? app.productName}.app`);
    await buildId(bundle);
    return { app: bundle, cleanup: () => rm(staging, { recursive: true, force: true }) };
  } catch (error) {
    await rm(staging, { recursive: true, force: true });
    throw error;
  }
}

export function runningAppsScript(app, action) {
  return `ObjC.import("AppKit");
const apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier($(${JSON.stringify(app.bundleIdentifier)}));
let count = 0;
for (let i = 0; i < apps.count; i++) {
  const app = apps.objectAtIndex(i);
  if (app.executableURL.lastPathComponent.js !== ${JSON.stringify(app.executable)}) continue;
  count++;
  if (${JSON.stringify(action)} === "terminate") app.terminate;
}
String(count);`;
}

export async function installApp(root, releaseApp, args, options = {}) {
  let dry = false, release;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--dry-run") dry = true;
    else if (args[i] === "--release") {
      if (release || !/^v[^\s/]+$/.test(args[i + 1] ?? "")) throw new Error("--release requires one release tag, for example v0.1.0");
      release = args[++i];
    } else throw new Error(`Unknown argument: ${args[i]}`);
  }
  const app = releaseApp;
  const key = app.app;
  const name = app.bundleName ?? app.productName;
  const nativeScripts = join(root, "scripts");
  const nativeOut = join(root, "target/package");
  const builtApp = bundlePath(nativeOut, app);
  const applications = join(options.home ?? homedir(), "Applications");
  const installedApp = join(applications, `${name}.app`);
  const identity = options.identity ?? process.env.MINICODE_CODESIGN_IDENTITY ?? undefined;
  const run = options.run ?? ((program, argv, env, capture) => command(root, program, argv, env, capture));
  const move = options.rename ?? rename;

  async function runningApps(action) {
    const script = runningAppsScript(app, action);
    const result = await run("/usr/bin/osascript", ["-l", "JavaScript", "-e", script], {}, true);
    if (!/^\d+$/.test(result)) throw new Error(`Cannot determine whether ${name} is running: ${result}`);
    return Number(result);
  }
  const running = async () => (await runningApps("count")) > 0;

  async function validateNativeBundle(path) {
    await validatePackagedPayload(join(path, "Contents/Resources/host-payload"), { target: "darwin-arm64", platform: "darwin", run: options.codesign });
    await requireCommittedPayload(versionPath(path), BACKEND, { allowUnstamped: !release });
    await checkAppIdentity(path, { clientIdentifier: app.bundleIdentifier, requireSigned: Boolean(release), run: options.codesign });
  }

  async function install(sourceApp) {
    await mkdir(applications, { recursive: true });
    const staging = await mkdtemp(join(applications, ".minicode-install-"));
    const copy = join(staging, `${name}.app`), backup = join(staging, "previous.app");
    let preserveBackup = false;
    try {
      await run("/usr/bin/ditto", [sourceApp, copy]);
      await buildId(copy);
      await validateNativeBundle(copy);
      if (await running()) throw new Error(`${name} is still running. Finish quitting it, then run install:app again.`);
      let previous = false;
      try { await move(installedApp, backup); previous = true; }
      catch (error) { if (error.code !== "ENOENT") throw error; }
      try { await move(copy, installedApp); }
      catch (error) {
        if (previous) {
          try { await move(backup, installedApp); }
          catch (rollback) {
            preserveBackup = true;
            throw new Error(`Replacement failed: ${error.message}; restore failed: ${rollback.message}. Previous app preserved at ${backup}`);
          }
        }
        throw error;
      }
    } finally {
      if (!preserveBackup) await rm(staging, { recursive: true, force: true });
    }
  }

  if (!dry && process.platform !== "darwin") throw new Error("install:app requires macOS");
  async function build(program, argv, env = {}) {
    const prefix = Object.entries(env).map(([key, value]) => `${key}=${JSON.stringify(value)} `).join("");
    console.log(`${prefix}${program} ${argv.join(" ")} (cwd ${root})`);
    if (!dry) await run(program, argv, env);
  }
  if (!release && !options.built) {
    if (dry) console.log(`package-macos builds the payload from ${BACKEND}, which must have no uncommitted changes.`);
    await build("node", [join(nativeScripts, "package-macos.mjs"), ...(options.apps ?? [key]).flatMap(app => ["--app", app]), "--identity", "release", "--out", nativeOut]);
    if (dry && (!identity || identity === "-")) console.log("Signed ad hoc: macOS will ask for this app's permissions again after each rebuild.");
  }

  if (dry) {
    const sourceApp = release ? `<release staging>/extracted/${name}.app` : builtApp;
    if (release) {
      const releaseRepo = releaseRepository(root);
      console.log(`${process.env.MINICODE_GH_BINARY || "gh"} release download ${release} --repo ${releaseRepo} --pattern ${app.archiveName} --pattern SHA256SUMS --dir <release staging>`);
      console.log(`Verify ${app.archiveName}'s SHA-256 against its unique SHA256SUMS entry; abort on mismatch before extraction or installation.`);
      console.log(`/usr/bin/ditto -x -k <release staging>/${app.archiveName} <release staging>/extracted`);
    }
    console.log(`Validate bundled buildId in ${versionPath(sourceApp)}`);
    console.log(`Validate the packaged payload's manifest, hashes, modes and helper signature in ${sourceApp}/Contents/Resources/host-payload`);
    console.log(`Check that ${sourceApp} and its daemon bundle share one designated requirement; refuse a mismatch${release ? ", refuse ad-hoc signing for release installation" : ", accept both signed ad hoc"}.`);
    console.log(`Check whether ${name} (${app.bundleIdentifier}, executable ${app.executable}) is running; if so, ask on the TTY before requesting Quit. Abort if it stays running.`);
    console.log(`Copy and validate ${sourceApp} with ditto into staging under ${applications}`);
    console.log(`Replace ${installedApp}; keep the previous app until replacement succeeds, restore it on failure, then remove staging.`);
    console.log(`/usr/bin/open ${installedApp}`);
    console.log(`Print installed buildId from ${versionPath(installedApp)}`);
    if (release) console.log("Remove release staging.");
    return;
  }
  const downloaded = release ? await (options.download ?? downloadAppRelease)(app, release) : undefined;
  const sourceApp = downloaded?.app ?? builtApp;
  try {
    await buildId(sourceApp);
    await validateNativeBundle(sourceApp);
    if (await running()) {
      if (!process.stdin.isTTY || !process.stdout.isTTY) throw new Error(`${name} is running. Use a TTY to confirm Quit, or quit it yourself before running install:app.`);
      const tty = createInterface({ input: process.stdin, output: process.stdout });
      let answer;
      try { answer = await tty.question(`Quit running ${name} and replace ${installedApp}? [y/N] `); }
      finally { tty.close(); }
      if (!/^y(es)?$/i.test(answer.trim())) throw new Error("Installation cancelled.");
      await runningApps("terminate");
    }
    await install(sourceApp);
    const installedBuild = await buildId(installedApp);
    await run("/usr/bin/open", [installedApp]);
    console.log(`Installed build ${installedBuild} at ${installedApp}`);
  } finally {
    await downloaded?.cleanup();
  }
}
