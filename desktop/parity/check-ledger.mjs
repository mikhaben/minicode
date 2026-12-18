import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { FINAL_PHASE, loadStates } from "./capture-baseline.mjs";
import { parseTables } from "./toml.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const LEDGER_PATH = join(here, "ledger.toml");
const NATIVE_DIR = join(here, "..");
const APPS = ["minicode", "minibot"];
const STATUSES = ["todo", "wip", "done"];
const APPROVED_RESULTS = ["same", "approved"];
const LIST_FIELDS = ["state_ids", "behavior"];
const STRING_FIELDS = ["id", "app", "area", "source", "native"];
const OPTIONAL_LIST_FIELDS = ["notes"];
const OPTIONAL_PHASE_FIELD = "phase";
const provenance = new Map();

export function checkSource(source, root = join(here, "../..")) {
  if (typeof source !== "string") return "source must be immutable Git-qualified provenance";
  const match = /^([a-f0-9]{40}):([^\s:]+)(?::.*)?$/.exec(source);
  if (!match) return "source must be immutable Git-qualified provenance";
  const object = `${match[1]}:${match[2]}`;
  const key = `${root}:${object}`;
  if (!provenance.has(key)) {
    try {
      const type = execFileSync("git", ["cat-file", "-t", object], { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 5000 }).trim();
      provenance.set(key, type === "blob" ? undefined : `source ${object} is not a file`);
    } catch {
      provenance.set(key, `source ${object} does not exist in Git history`);
    }
  }
  return provenance.get(key);
}

function acceptedThrough(entry) {
  if (entry.accepted_through !== undefined) return entry.accepted_through;
  return APPROVED_RESULTS.includes(entry.result) ? FINAL_PHASE : 0;
}

export function acceptedFromReports(reports) {
  const latest = new Map();
  for (const report of reports) {
    const at = Date.parse(report.generated_at);
    if (!Number.isFinite(at)) throw new Error(`a C-PARITY report has no valid generated_at: ${JSON.stringify(report.generated_at)}`);
    for (const entry of report.results) {
      const previous = latest.get(entry.state);
      if (!previous || previous.at < at) latest.set(entry.state, { at, phase: acceptedThrough(entry) });
    }
  }
  return new Map([...latest].map(([state, entry]) => [state, entry.phase]));
}

export function needsTestList(rows) {
  return rows.some((row) => Array.isArray(row.behavior) && row.behavior.length > 0);
}

export function checkLedger({ rows, stateIds, acceptedPhases, listedTests, verifySource = checkSource }) {
  const errors = [];
  const seen = new Set();
  for (const [index, row] of rows.entries()) {
    const name = typeof row.id === "string" ? row.id : `row ${index + 1}`;
    for (const field of STRING_FIELDS) if (typeof row[field] !== "string" || !row[field]) errors.push(`${name}: ${field} must be a non-empty string`);
    const sourceError = verifySource(row.source);
    if (sourceError) errors.push(`${name}: ${sourceError}`);
    for (const field of LIST_FIELDS) if (!Array.isArray(row[field])) errors.push(`${name}: ${field} must be a list`);
    for (const field of OPTIONAL_LIST_FIELDS) if (field in row && !Array.isArray(row[field])) errors.push(`${name}: ${field} must be a list`);
    if (OPTIONAL_PHASE_FIELD in row && (!Number.isInteger(row.phase) || row.phase < 1 || row.phase > FINAL_PHASE)) errors.push(`${name}: phase must be a whole number from 1 to ${FINAL_PHASE}`);
    const unknownFields = Object.keys(row).filter((field) => !STRING_FIELDS.includes(field) && !LIST_FIELDS.includes(field) && !OPTIONAL_LIST_FIELDS.includes(field) && field !== OPTIONAL_PHASE_FIELD);
    if (unknownFields.length) errors.push(`${name}: unknown fields ${unknownFields.join(", ")}`);
    if (typeof row.id === "string") {
      if (seen.has(row.id)) errors.push(`${name}: duplicate id`);
      seen.add(row.id);
    }
    if (typeof row.app === "string" && !APPS.includes(row.app)) errors.push(`${name}: app must be one of ${APPS.join(", ")}`);
    if (typeof row.native === "string" && !STATUSES.includes(row.native)) errors.push(`${name}: native must be one of ${STATUSES.join(", ")}`);
    const states = Array.isArray(row.state_ids) ? row.state_ids : [];
    for (const state of states) if (!stateIds.has(state)) errors.push(`${name}: state id ${state} is not in states.json`);
    for (const test of Array.isArray(row.behavior) ? row.behavior : []) if (!listedTests?.has(test)) errors.push(`${name}: behavior test "${test}" is not listed by cargo nextest list --workspace`);
    if (row.native !== "done") continue;
    const phase = row.phase ?? FINAL_PHASE;
    for (const state of states) if (stateIds.has(state) && (acceptedPhases.get(state) ?? 0) < phase) errors.push(`${name}: done for phase ${phase}, but the latest C-PARITY report accepts state ${state} only through phase ${acceptedPhases.get(state) ?? 0}`);
  }
  return errors;
}

function listNativeTests() {
  if (!existsSync(join(NATIVE_DIR, "Cargo.toml"))) throw new Error(`${join(NATIVE_DIR, "Cargo.toml")} is missing, so the ledger's behavior tests cannot be listed`);
  const output = execFileSync("cargo", ["nextest", "list", "--workspace", "--locked", "--message-format", "json"], { cwd: NATIVE_DIR, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 256 * 1024 * 1024 });
  const suites = JSON.parse(output)["rust-suites"];
  return new Set(Object.values(suites).flatMap((suite) => Object.keys(suite.testcases).map((test) => `${suite["binary-id"]} ${test}`)));
}

function main(argv) {
  const { values } = parseArgs({ args: argv, options: { report: { type: "string", multiple: true } } });
  const rows = parseTables(readFileSync(LEDGER_PATH, "utf8"), "row", "ledger.toml");
  const stateIds = new Set(loadStates().map((state) => state.id));
  const acceptedPhases = acceptedFromReports((values.report ?? []).map((path) => JSON.parse(readFileSync(path, "utf8"))));
  const listedTests = needsTestList(rows) ? listNativeTests() : undefined;
  const errors = checkLedger({ rows, stateIds, acceptedPhases, listedTests });
  if (errors.length) {
    for (const error of errors) console.error(`ledger: ${error}`);
    process.exit(1);
  }
  console.log(`ledger: ${rows.length} rows ok (${rows.filter((row) => row.native === "done").length} done)`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(`check-ledger: ${error.message}`);
    process.exit(1);
  }
}
