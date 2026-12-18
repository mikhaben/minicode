import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const native = resolve(here, "..");

export const RUST_LAUNCHER = "crates/connection/tests/support/process_group.rs";
export const JS_LAUNCHER = "scripts/process-group.mjs";
const OWN_FIXTURES = "scripts/check-child-processes.test.mjs";
export const SCANNED = ["crates", "apps", "parity", "scripts", "mock-server/src"];
const SKIPPED = new Set(["target", "node_modules", "vendor"]);
const PATTERN = { rust: /\.spawn\(\)|\.process_group\(\s*0\s*\)/, js: /\b(?:spawn|fork)\s*\(|\bdetached\s*:/ };
export const MESSAGE = {
  rust: `starts a child process outside the shared launcher; spawn it with support::process_group::ProcessGroup (${RUST_LAUNCHER}), which gives it a stdin lifeline, a bounded SIGTERM, grace, SIGKILL stop and a runner-death watchdog`,
  js: `starts a child process outside the shared launcher; start it with launchGroup or runGroup from desktop/${JS_LAUNCHER}, which gives it a reaper lifeline and a bounded SIGTERM, grace, SIGKILL stop`,
};

export function loadAllowlist(path = join(here, "check-child-processes-allowlist.json")) {
  const entries = JSON.parse(readFileSync(path, "utf8"));
  for (const entry of entries) {
    if (!entry.file || !entry.literal || !entry.reason?.trim()) throw new Error(`${path}: every entry needs file, literal and reason: ${JSON.stringify(entry)}`);
  }
  return entries;
}

function files(path) {
  if (!existsSync(path)) return [];
  if (statSync(path).isFile()) return [path];
  return readdirSync(path, { withFileTypes: true }).flatMap((entry) => (SKIPPED.has(entry.name) || entry.name.startsWith(".") ? [] : files(join(path, entry.name))));
}

function kind(path) {
  if (path.endsWith(".rs")) return "rust";
  if (/\.(?:mjs|mts|ts|js)$/.test(path) && !path.endsWith(".d.ts")) return "js";
  return undefined;
}

export function findings(root = native, allowlist = loadAllowlist()) {
  const found = [];
  const used = new Set();
  for (const path of SCANNED.flatMap((dir) => files(join(root, dir)))) {
    const language = kind(path);
    const file = relative(root, path);
    if (!language || [RUST_LAUNCHER, JS_LAUNCHER, OWN_FIXTURES].includes(file)) continue;
    const lines = readFileSync(path, "utf8").split("\n");
    lines.forEach((line, index) => {
      if (!PATTERN[language].test(line)) return;
      const allowed = allowlist.findIndex((entry) => `desktop/${file}` === entry.file && line.includes(entry.literal));
      if (allowed >= 0) {
        used.add(allowed);
        return;
      }
      found.push(`desktop/${file}:${index + 1}: ${MESSAGE[language]}: ${line.trim()}`);
    });
  }
  allowlist.forEach((entry, index) => {
    if (!used.has(index)) found.push(`${entry.file}: allowlist entry for ${JSON.stringify(entry.literal)} matches nothing; remove it`);
  });
  return found;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const found = findings();
  if (found.length) {
    for (const line of found) console.error(line);
    console.error(`child-processes: ${found.length} problem(s)`);
    process.exit(1);
  }
  console.log("child-processes: ok");
}
