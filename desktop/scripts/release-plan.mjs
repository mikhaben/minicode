import { readFile, readdir, writeFile } from "node:fs/promises";
import { realpathSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { readAppDescriptor } from "./app-identity.mjs";
import { BACKEND } from "./build-payload.mjs";
import { backendRevision, requirePayloadFrom } from "./package-macos.mjs";
import { sha256 } from "./payload.mjs";

const NOTICES = { LICENSE: fileURLToPath(new URL("../../LICENSE", import.meta.url)), "crates.NOTICE": fileURLToPath(new URL("../../backend/crates.NOTICE", import.meta.url)) };
export const DAEMON_ASSETS = ["manifest.json", "version.json", "LICENSE", "crates.NOTICE", "minicode-host-darwin-arm64", "Info.plist-darwin-arm64", "CodeResources-darwin-arm64", "minicode-host-linux-x64", "minicode-host-linux-arm64"];
export const DESKTOP_ASSETS = ["Minicode-darwin-arm64.zip", "MiniBot-darwin-arm64.zip", ...["x64", "arm64"].flatMap(arch => ["deb", "rpm", "AppImage"].map(format => `Minicode-linux-${arch}.${format}`))];

export function releasePlan() {
  return [
    { job: "daemon", target: "darwin-arm64,linux-x64,linux-arm64", assets: DAEMON_ASSETS, command: ["cargo", "xtask", "payload", "--all-available", "--out", "payload"] },
    ...["minicode", "minibot"].map(app => ({ job: "macos", app, target: "darwin-arm64", assets: [readAppDescriptor(app).archiveName], command: ["node", "desktop/scripts/package-macos.mjs", "--app", app, "--identity", "release", "--payload", "<prepared-payload>", "--out", "<out>", "--demo"] })),
    ...["x64", "arm64"].map(arch => ({ job: "linux", app: "minicode", target: `linux-${arch}`, assets: ["deb", "rpm", "AppImage"].map(format => `Minicode-linux-${arch}.${format}`), command: ["node", "desktop/scripts/package-linux.mjs", "--arch", arch, "--identity", "release", "--payload", "<prepared-payload>", "--out", "<out>"] })),
  ];
}

export function validateReleasePlan(jobs) {
  const expected = [...DAEMON_ASSETS, ...DESKTOP_ASSETS].sort();
  const actual = jobs.flatMap(job => job.assets).sort();
  if (JSON.stringify(actual) !== JSON.stringify(expected)) throw new Error(`Incomplete release matrix: expected ${expected.join(", ")}; actual ${actual.join(", ")}`);
  const keys = jobs.map(job => `${job.job}/${job.app ?? "host"}/${job.target}`).sort();
  const required = ["daemon/host/darwin-arm64,linux-x64,linux-arm64", "macos/minicode/darwin-arm64", "macos/minibot/darwin-arm64", "linux/minicode/linux-x64", "linux/minicode/linux-arm64"].sort();
  if (JSON.stringify(keys) !== JSON.stringify(required)) throw new Error(`Invalid release jobs: expected ${required.join(", ")}; actual ${keys.join(", ")}`);
  for (const job of jobs.filter(job => job.job !== "daemon")) {
    if (!job.command.includes("--payload") || !job.command.includes("release") || /tauri|build:web|minicode-backend/.test(job.command.join(" "))) throw new Error(`Invalid native release command: ${job.command.join(" ")}`);
  }
  return jobs;
}

export async function validateReleaseAssets(dir, notices = NOTICES) {
  const expected = [...DAEMON_ASSETS, ...DESKTOP_ASSETS].sort();
  const actual = (await readdir(dir)).filter(name => name !== "SHA256SUMS").sort();
  if (JSON.stringify(actual) !== JSON.stringify(expected)) throw new Error(`${dir}: expected assets ${expected.join(", ")}; actual ${actual.join(", ")}`);
  for (const [name, source] of Object.entries(notices)) {
    if (!(await readFile(join(dir, name))).equals(await readFile(source))) throw new Error(`${join(dir, name)} differs from ${source}; the daemon assets must carry this release's notices`);
  }
  const sums = [];
  for (const name of expected) sums.push(`${await sha256(join(dir, name))}  ${name}`);
  return `${sums.join("\n")}\n`;
}

export async function validateReleaseVersion(payload, { tag, descriptors = ["minicode", "minibot"].map(app => readAppDescriptor(app)) } = {}) {
  const path = join(payload, "version.json");
  const version = JSON.parse(await readFile(path, "utf8")).version;
  for (const app of descriptors) if (app.version !== version) throw new Error(`${app.displayName} descriptor version: expected payload ${version}, actual ${app.version}`);
  if (tag && (version.includes("-") || tag !== `v${version}`)) throw new Error(`Release tag: expected v${version} without a development suffix, actual ${tag}`);
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { "dry-run": { type: "boolean" }, assets: { type: "string" }, payload: { type: "string" }, tag: { type: "string" } } });
  for (const job of validateReleasePlan(releasePlan())) console.log(`${job.job} ${job.app ?? "host"} ${job.target}: ${job.assets.join(", ")}\n  ${job.command.join(" ")}`);
  console.log("publish: SHA256SUMS over all 17 assets; tag push only");
  if (values["dry-run"]) return;
  if (values.payload) {
    await requirePayloadFrom(values.payload, backendRevision(BACKEND));
    await validateReleaseVersion(values.payload, { tag: values.tag });
  }
  if (values.assets) await writeFile(join(values.assets, "SHA256SUMS"), await validateReleaseAssets(values.assets));
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch(error => { console.error(`release-plan: ${error.message}`); process.exitCode = 1; });
}
