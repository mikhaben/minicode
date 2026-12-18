import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export const LINT = "unreachable_pub";
const WORKSPACES = ["backend", "desktop"];
export const BASELINE_FILE = "scripts/rust-visibility-baseline.json";
export const CARGO_ARGS = ["clippy", "--workspace", "--locked", "--all-targets", "--message-format=json", "--", "-W", LINT];
export const NEW_SITE_MESSAGE = "a `pub` item no other crate can reach; narrow it to pub(crate), pub(super) or private, or re-export it from a public path when it is the crate's API";
const FORWARDED = ["SIGINT", "SIGTERM", "SIGHUP"];

export function scanCargoJson(text, workspace, root = repository) {
  const sites = new Map();
  const failures = [];
  for (const line of text.split("\n")) {
    if (!line.startsWith("{")) continue;
    const record = JSON.parse(line);
    if (record.reason === "build-finished" && !record.success) failures.push(`${workspace}: cargo clippy reported a failed build`);
    if (record.reason !== "compiler-message") continue;
    const { message } = record;
    if (message.level === "error") failures.push(`${workspace}: ${message.rendered ?? message.message}`);
    if (message.code?.code !== LINT) continue;
    const span = message.spans.find((candidate) => candidate.is_primary);
    if (!span) {
      failures.push(`${workspace}: ${LINT} diagnostic without a primary span: ${message.message}`);
      continue;
    }
    const file = relative(root, resolve(root, workspace, span.file_name)).split(sep).join("/");
    if (!sites.has(file)) sites.set(file, new Set());
    sites.get(file).add(`${span.line_start}:${span.column_start}`);
  }
  return { sites, failures };
}

export function countSites(sites) {
  return Object.fromEntries([...sites].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([file, set]) => [file, set.size]));
}

function sortedSites(set) {
  return [...set].map((site) => site.split(":").map(Number)).sort((a, b) => a[0] - b[0] || a[1] - b[1]);
}

function compareWorkspace(workspace, allowed = {}, sites) {
  const findings = [];
  const files = new Set([...Object.keys(allowed), ...sites.keys()]);
  for (const file of [...files].sort()) {
    const found = sites.get(file)?.size ?? 0;
    const limit = allowed[file] ?? 0;
    if (file in allowed && (!Number.isInteger(limit) || limit <= 0)) {
      findings.push(`${BASELINE_FILE}: ${workspace} entry for ${file} must be a positive integer count, not ${JSON.stringify(allowed[file])}`);
      continue;
    }
    if (found > limit) {
      const locations = sortedSites(sites.get(file)).map(([line, column]) => `${file}:${line}:${column}`);
      findings.push(`${file}: ${found} ${LINT} sites, ${limit} frozen in ${BASELINE_FILE}; ${NEW_SITE_MESSAGE}. Sites:\n  ${locations.join("\n  ")}`);
    } else if (found < limit) {
      const fix = found === 0 ? `delete its ${workspace} entry` : `lower its ${workspace} count to ${found}`;
      findings.push(`${file}: ${found} ${LINT} sites, ${limit} frozen in ${BASELINE_FILE}; the frozen count is stale, ${fix}`);
    }
  }
  return findings;
}

export function compareBaseline(baseline, scans) {
  const findings = [];
  for (const workspace of Object.keys(baseline)) {
    if (!WORKSPACES.includes(workspace)) findings.push(`${BASELINE_FILE}: unknown workspace ${workspace}; expected one of ${WORKSPACES.join(", ")}`);
  }
  for (const [workspace, { sites }] of scans) findings.push(...compareWorkspace(workspace, baseline[workspace], sites));
  return findings;
}

function runCargo(workspace, root) {
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn("cargo", CARGO_ARGS, { cwd: join(root, workspace), stdio: ["ignore", "pipe", "inherit"] });
    const chunks = [];
    const forward = (signal) => child.kill(signal);
    for (const signal of FORWARDED) process.on(signal, forward);
    child.stdout.on("data", (chunk) => chunks.push(chunk));
    child.on("error", (error) => {
      for (const signal of FORWARDED) process.off(signal, forward);
      rejectRun(new Error(`${workspace}: could not start cargo: ${error.message}`));
    });
    child.on("close", (code, signal) => {
      for (const signal of FORWARDED) process.off(signal, forward);
      resolveRun({ code, signal, stdout: Buffer.concat(chunks).toString("utf8") });
    });
  });
}

export async function checkRustVisibility(root = repository, run = runCargo) {
  const baseline = JSON.parse(readFileSync(join(root, BASELINE_FILE), "utf8"));
  const scans = new Map();
  const failures = [];
  for (const workspace of WORKSPACES) {
    const { code, signal, stdout } = await run(workspace, root);
    const scan = scanCargoJson(stdout, workspace, root);
    failures.push(...scan.failures);
    if (code !== 0 || signal) failures.push(`${workspace}: cargo ${CARGO_ARGS.join(" ")} exited with ${signal ?? `code ${code}`}`);
    scans.set(workspace, scan);
  }
  if (failures.length) return { scans, findings: failures };
  return { scans, findings: compareBaseline(baseline, scans) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const { scans, findings } = await checkRustVisibility();
  if (findings.length) {
    console.error(findings.join("\n"));
    console.error(`rust-visibility: ${findings.length} findings; rustc's ${LINT} lint may only lose sites, and ${BASELINE_FILE} freezes each file's count exactly`);
    process.exit(1);
  }
  const summary = [...scans].map(([workspace, { sites }]) => `${workspace} ${[...sites.values()].reduce((total, set) => total + set.size, 0)} frozen sites`);
  console.log(`rust-visibility: ok (${summary.join(", ")})`);
}
