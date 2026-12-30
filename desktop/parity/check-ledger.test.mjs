import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { acceptedFromReports, checkLedger, checkSource, needsTestList } from "./check-ledger.mjs";
import { parseTables } from "./toml.mjs";
import { loadStates } from "./capture-baseline.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "../..");
const recordedSources = new Set(readFileSync(join(here, "baseline-sources.txt"), "utf8").trim().split("\n"));
const verifySource = source => {
  const object = typeof source === "string" ? source.split(":", 2).join(":") : "";
  if (!recordedSources.has(object)) return `source ${object} is not in the recorded baseline`;
};

test("source provenance requires an immutable commit and an existing file in that commit", () => {
  const rev = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8", timeout: 5000 }).trim();
  assert.equal(checkSource(`${rev}:package.json`, root), undefined);
  assert.match(checkSource("HEAD:package.json", root), /immutable/);
  assert.match(checkSource(`${rev}:desktop`, root), /not a file/);
  assert.match(checkSource(`${rev}:missing-file.ts`, root), /does not exist/);
  assert.match(checkSource(`${"0".repeat(40)}:package.json`, root), /does not exist/);
});

const ledger = (status, { states = '["minicode-demo"]', behavior = "[]", id = "minicode-shell" } = {}) => `[[row]]
id = "${id}"
app = "minicode"
area = "Shell"
source = "2480398f687a780d56f9f025c1c43c9c87454e66:apps/minicode-pc/src/app/App.tsx"
state_ids = ${states}
behavior = ${behavior}
native = "${status}"
`;

const check = (text, { approved = [], accepted = {}, tests = [] } = {}) =>
  checkLedger({
    rows: parseTables(text, "row"),
    stateIds: new Set(["minicode-demo", "minicode-empty"]),
    acceptedPhases: new Map([...approved.map((state) => [state, 5]), ...Object.entries(accepted)]),
    listedTests: new Set(tests),
    verifySource,
  });

test("a done row whose state has no approved parity result is rejected by id", () => {
  assert.deepEqual(check(ledger("done")), ["minicode-shell: done for phase 5, but the latest C-PARITY report accepts state minicode-demo only through phase 0"]);
});

test("a done row naming a test nextest does not list is rejected", () => {
  const errors = check(ledger("done", { behavior: '["minicode-shell app::tests::opens"]' }), { approved: ["minicode-demo"], tests: ["minicode-shell app::tests::closes"] });
  assert.deepEqual(errors, ['minicode-shell: behavior test "minicode-shell app::tests::opens" is not listed by cargo nextest list --workspace']);
});

test("a wip row naming a renamed test is rejected", () => {
  const errors = check(ledger("wip", { behavior: '["minicode-native transcript::tests::opens"]' }), { tests: ["minicode-native transcript::tests::work::opens"] });
  assert.deepEqual(errors, ['minicode-shell: behavior test "minicode-native transcript::tests::opens" is not listed by cargo nextest list --workspace']);
});

test("a state id missing from states.json is rejected", () => {
  assert.deepEqual(check(ledger("todo", { states: '["minicode-nowhere"]' })), ["minicode-shell: state id minicode-nowhere is not in states.json"]);
});

test("a ledger row cannot cite an unrecorded baseline file", () => {
  const text = ledger("todo").replace("src/app/App.tsx", "src/app/missing.tsx");
  const source = ["2480398f687a780d56f9f025c1c43c9c87454e66:apps", "minicode-pc", "src/app/missing.tsx"].join("/");
  assert.deepEqual(check(text), [`minicode-shell: source ${source} is not in the recorded baseline`]);
});

test("a duplicate row id is rejected", () => {
  assert.deepEqual(check(ledger("todo") + "\n" + ledger("todo")), ["minicode-shell: duplicate id"]);
});

test("a row may carry notes as a list, and a bare string is rejected", () => {
  assert.deepEqual(check(`${ledger("todo")}notes = ["minicode-demo recaptured with onboarding done"]\n`), []);
  assert.deepEqual(check(`${ledger("todo")}notes = "recaptured"\n`), ["minicode-shell: notes must be a list"]);
});

test("a done row with approved states and listed tests passes", () => {
  const text = ledger("done", { behavior: '["minicode-shell app::tests::opens"]' }) + "\n" + ledger("wip", { id: "minicode-empty", states: '["minicode-empty"]' });
  assert.deepEqual(check(text, { approved: ["minicode-demo"], tests: ["minicode-shell app::tests::opens"] }), []);
});

test("the latest report decides a state, so a newer unapproved result revokes an older approval", () => {
  const accepted = acceptedFromReports([
    { generated_at: "2026-11-05T10:00:00Z", results: [{ state: "minicode-demo", result: "approved", accepted_through: 5 }, { state: "minicode-empty", result: "unapproved", accepted_through: 0 }] },
    { generated_at: "2026-11-05T11:00:00Z", results: [{ state: "minicode-demo", result: "unapproved", accepted_through: 0 }, { state: "minicode-empty", result: "same", accepted_through: 5 }] },
  ]);
  assert.deepEqual([...accepted], [["minicode-demo", 0], ["minicode-empty", 5]]);
});

test("a report written before regions counts same or approved as every phase and anything else as none", () => {
  const accepted = acceptedFromReports([{ generated_at: "2026-11-05T10:00:00Z", results: [{ state: "minicode-demo", result: "approved" }, { state: "minicode-empty", result: "unapproved" }] }]);
  assert.deepEqual([...accepted], [["minicode-demo", 5], ["minicode-empty", 0]]);
});

test("a done row for phase 1 passes on a state accepted through phase 1, and the same row without a phase needs the whole window", () => {
  const text = ledger("done").replace('native = "done"', 'native = "done"\nphase = 1');
  assert.deepEqual(check(text, { accepted: { "minicode-demo": 1 } }), []);
  assert.deepEqual(check(ledger("done"), { accepted: { "minicode-demo": 1 } }), ["minicode-shell: done for phase 5, but the latest C-PARITY report accepts state minicode-demo only through phase 1"]);
  assert.deepEqual(check(text.replace("phase = 1", "phase = 2"), { accepted: { "minicode-demo": 1 } }), ["minicode-shell: done for phase 2, but the latest C-PARITY report accepts state minicode-demo only through phase 1"]);
});

test("a row phase outside 1 to 5 is rejected", () => {
  assert.deepEqual(check(`${ledger("todo")}phase = 6\n`), ["minicode-shell: phase must be a whole number from 1 to 5"]);
  assert.deepEqual(check(`${ledger("todo")}phase = "1"\n`), ["minicode-shell: phase must be a whole number from 1 to 5"]);
});

test("the test list is needed whenever any row names behavior tests", () => {
  assert.equal(needsTestList(parseTables(ledger("wip"), "row")), false);
  assert.equal(needsTestList(parseTables(ledger("wip", { behavior: '["x y"]' }), "row")), true);
});

test("the TOML reader rejects keys outside the expected table", () => {
  assert.throws(() => parseTables('[[approval]]\nstate = "x"\n', "row", "f.toml"), /f\.toml:1: expected \[\[row\]\]/);
  assert.throws(() => parseTables('[[row]]\nid = 3.5\n', "row", "f.toml"), /f\.toml:2: values are strings, arrays of strings or whole numbers/);
  assert.deepEqual(parseTables('[[row]]\nphase = 2\n', "row", "f.toml"), [{ phase: 2 }]);
});

test("the checked-in ledger schema, state ids and sources pass against the checked-in states", () => {
  const rows = parseTables(readFileSync(join(here, "ledger.toml"), "utf8"), "row", "ledger.toml");
  for (const row of rows) {
    assert.ok(Array.isArray(row.behavior), `${row.id}: behavior must be a list`);
    for (const name of row.behavior) assert.equal(typeof name, "string");
  }
  const withoutBehavior = rows.map((row) => ({ ...row, behavior: [] }));
  const errors = checkLedger({ rows: withoutBehavior, stateIds: new Set(loadStates().map((state) => state.id)), acceptedPhases: new Map(), verifySource });
  assert.deepEqual(errors, []);
  assert.equal(rows.filter((row) => row.native === "done").length, 0);
});
