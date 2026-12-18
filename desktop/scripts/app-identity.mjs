// Whether a desktop app and the daemon bundle it carries share one code identity (backend D279):
// macOS keys privacy grants on the designated requirement, so only then do the grants a user
// gives Minicode cover what agents run under the daemon, and survive the next build. Both signed
// ad hoc is allowed with a warning: the daemon is then a privacy client of its own (D281).
// The daemon is always the canonical Minicode helper; MiniBot differs from it only by its own
// bundle identifier (D24).
import { readFileSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { copyFile, link, mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

export const DESKTOP_APPS = Object.freeze({
  minicode: Object.freeze({ bundleIdentifier: "com.minicode.desktop", productName: "Minicode", executable: "minicode", archiveName: "Minicode-darwin-arm64.zip" }),
  minibot: Object.freeze({ bundleIdentifier: "com.mikeben.minibot.desktop", productName: "Mini", executable: "minibot-desktop", archiveName: "MiniBot-darwin-arm64.zip" }),
});

const helperIdentifier = DESKTOP_APPS.minicode.bundleIdentifier;

const bundleMembers = [
  ["minicode-host", "Contents/MacOS/minicode-host"],
  ["Info.plist", "Contents/Info.plist"],
  ["CodeResources", "Contents/_CodeSignature/CodeResources"],
];

function codesign(args) {
  const result = spawnSync("/usr/bin/codesign", args, { encoding: "utf8" });
  if (result.error) throw result.error;
  return result;
}

// `codesign -d -r-` prints an implicit requirement, as an ad hoc signature's is, commented out:
// `# designated => cdhash H"…"`.
export function designated(path, run = codesign) {
  const result = run(["-d", "-r-", path]);
  const match = `${result.stdout}\n${result.stderr}`.match(/^(?:# )?designated => (.+)$/m);
  if (result.status !== 0 || !match) throw new Error(`${path} has no designated requirement: ${result.stderr.trim()}`);
  return match[1];
}

// An ad hoc signature's requirement is its own hash, so it changes with every build.
export const adHoc = requirement => requirement.startsWith("cdhash ");

// The daemon bundle as the service puts it back together from the payload's flat files.
export async function daemonRequirement(app, target = "darwin-arm64", run = codesign) {
  return helperRequirement(join(app, "Contents/Resources/host-payload", target), run);
}

export async function helperRequirement(folder, run = codesign) {
  const scratch = await mkdtemp(join(tmpdir(), "minicode-identity-"));
  try {
    const bundle = join(scratch, "Minicode.app");
    for (const [file, member] of bundleMembers) {
      const destination = join(bundle, member);
      await mkdir(dirname(destination), { recursive: true });
      await link(join(folder, file), destination).catch(() => copyFile(join(folder, file), destination));
    }
    const verified = run(["--verify", "--strict", bundle]);
    if (verified.status !== 0) throw new Error(`${folder} doesn't make a validly signed Minicode.app: ${verified.stderr.trim()}`);
    return designated(bundle, run);
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}

// The requirement the helper would have if signed like `app`: another client's own identifier is
// swapped for the helper's, every other clause kept byte for byte.
function asHelper(appRequirement, clientIdentifier) {
  if (clientIdentifier === helperIdentifier) return appRequirement;
  const prefix = `identifier "${clientIdentifier}" and `;
  const clauses = appRequirement.slice(prefix.length);
  const wellFormed = appRequirement.startsWith(prefix) && clauses.trim() !== ""
    && (clauses.match(/"/g) ?? []).length % 2 === 0 && !/\bidentifier\s+"/.test(clauses) && !/[\r\n]/.test(appRequirement);
  if (!wellFormed) {
    throw new Error(`The app's designated requirement doesn't start with its own identifier ${clientIdentifier} followed by signing clauses: ${appRequirement}`);
  }
  return `identifier "${helperIdentifier}" and ${clauses}`;
}

// Throws when the two are signed differently, or, with requireSigned, when either is ad hoc.
// Returns a warning when both are ad hoc.
export async function checkAppIdentity(app, { requireSigned = false, clientIdentifier = helperIdentifier, run = codesign } = {}) {
  const appRequirement = designated(app, run);
  const daemon = await daemonRequirement(app, "darwin-arm64", run);
  if (adHoc(appRequirement) && adHoc(daemon)) {
    const warning = "Signed ad hoc: macOS will ask for this app's permissions again after each rebuild.";
    if (requireSigned) throw new Error(warning);
    return warning;
  }
  if (adHoc(appRequirement) || adHoc(daemon) || asHelper(appRequirement, clientIdentifier) !== daemon) {
    throw new Error(`The app and its daemon are signed as different apps, so grants given to one don't cover the other. Build both with the same MINICODE_CODESIGN_IDENTITY.\napp:    ${appRequirement}\ndaemon: ${daemon}`);
  }
  return undefined;
}

export async function identityMain(args, { bundleIdentifier }) {
  const requireSigned = args.includes("--require-signed");
  const app = args.find(arg => arg !== "--require-signed");
  try {
    if (!app) throw new Error("usage: app-identity.mjs <app> [--require-signed]");
    const warning = await checkAppIdentity(app, { requireSigned, clientIdentifier: bundleIdentifier });
    if (warning) console.warn(`app-identity: ${warning}`);
    else console.log(`app-identity: ${app} and its daemon share one signing identity`);
  } catch (error) {
    console.error(`app-identity: ${error.message}`);
    process.exitCode = 1;
  }
}

export function readAppDescriptor(app, directory = fileURLToPath(new URL("../packaging/apps/", import.meta.url))) {
  if (!["minicode", "minibot"].includes(app)) throw new Error(`--app is minicode or minibot, not ${app}`);
  const base = join(directory, app);
  const path = join(base, "app.json");
  const value = JSON.parse(readFileSync(path, "utf8"));
  const fields = ["displayName", "bundleName", "bundleIdentifier", "executable", "version", "archiveName", "icons", "resources", "category", "payloadTarget", "infoPlist", "entitlements", "linux"];
  for (const key of Object.keys(value)) if (!fields.includes(key)) throw new Error(`${path}: unknown field ${key}`);
  for (const key of fields.filter(key => !["linux", "category", "entitlements"].includes(key))) if (!(key in value)) throw new Error(`${path}: missing field ${key}`);
  if (value.linux) for (const key of Object.keys(value.linux)) if (!["category", "resources"].includes(key)) throw new Error(`${path}: unknown linux field ${key}`);
  for (const key of ["displayName", "bundleName", "bundleIdentifier", "executable", "version", "archiveName", "payloadTarget", "infoPlist"]) if (typeof value[key] !== "string" || !value[key]) throw new Error(`${path}: invalid ${key}`);
  if (!Array.isArray(value.icons) || !value.icons.length) throw new Error(`${path}: icons must not be empty`);
  const assets = [...value.icons, ...Object.keys(value.resources), ...Object.keys(value.linux?.resources ?? {}), value.infoPlist, ...(value.entitlements ? [value.entitlements] : [])];
  for (const asset of assets) if (!statSync(resolve(base, asset), { throwIfNoEntry: false })?.isFile()) throw new Error(`${path}: missing descriptor asset ${asset}`);
  return { ...value, productName: value.displayName };
}
