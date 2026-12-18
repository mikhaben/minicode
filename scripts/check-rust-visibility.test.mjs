import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { BASELINE_FILE, CARGO_ARGS, LINT, NEW_SITE_MESSAGE, checkRustVisibility, compareBaseline, countSites, scanCargoJson } from "./check-rust-visibility.mjs";

const ROOT = "/repo";

function diagnostic(file, line, column, { code = LINT, level = "warning", primary = true } = {}) {
  return JSON.stringify({
    reason: "compiler-message",
    message: {
      code: code ? { code } : null,
      level,
      message: `${code} at ${file}`,
      rendered: `${level}: ${code} at ${file}:${line}:${column}`,
      spans: [{ file_name: file, line_start: line, column_start: column, is_primary: primary }],
    },
  });
}

const finished = (success) => JSON.stringify({ reason: "build-finished", success });

test("counts each lint site once although the lib and test builds both report it", () => {
  const text = [
    diagnostic("crates/a/src/lib.rs", 4, 1),
    diagnostic("crates/a/src/lib.rs", 4, 1),
    diagnostic("crates/a/src/lib.rs", 9, 5),
    diagnostic("crates/a/src/lib.rs", 12, 1, { code: "dead_code" }),
    diagnostic("crates/a/src/lib.rs", 14, 1, { code: null }),
    finished(true),
  ].join("\n");
  const { sites, failures } = scanCargoJson(text, "desktop", ROOT);
  assert.deepEqual(failures, []);
  assert.deepEqual(countSites(sites), { "desktop/crates/a/src/lib.rs": 2 });
});

test("files reached through a #[path] module resolve to one repository path", () => {
  const text = [
    diagnostic("apps/minicode/src/../../../crates/connection/tests/support/proxy.rs", 11, 1),
    diagnostic("crates/connection/tests/support/proxy.rs", 11, 1),
  ].join("\n");
  const { sites } = scanCargoJson(text, "desktop", ROOT);
  assert.deepEqual(countSites(sites), { "desktop/crates/connection/tests/support/proxy.rs": 1 });
});

test("a compile error or failed build is a failure, not a clean scan", () => {
  const text = [diagnostic("src/lib.rs", 1, 1, { code: "E0425", level: "error" }), finished(false)].join("\n");
  const { failures } = scanCargoJson(text, "backend", ROOT);
  assert.equal(failures.length, 2);
  assert.match(failures[0], /E0425/);
  assert.match(failures[1], /failed build/);
});

test("a lint diagnostic without a primary span fails instead of being dropped", () => {
  const { failures } = scanCargoJson(diagnostic("src/lib.rs", 1, 1, { primary: false }), "backend", ROOT);
  assert.equal(failures.length, 1);
});

test("a new site above the frozen count fails and lists the file's sites", () => {
  const { sites } = scanCargoJson([diagnostic("src/a.rs", 3, 1), diagnostic("src/a.rs", 1, 5)].join("\n"), "backend", ROOT);
  const findings = compareBaseline({ backend: { "backend/src/a.rs": 1 } }, new Map([["backend", { sites }]]));
  assert.equal(findings.length, 1);
  assert.ok(findings[0].includes(NEW_SITE_MESSAGE));
  assert.ok(findings[0].includes("2 unreachable_pub sites, 1 frozen"));
  assert.ok(findings[0].indexOf("backend/src/a.rs:1:5") < findings[0].indexOf("backend/src/a.rs:3:1"));
});

test("a site in a file with no frozen count fails", () => {
  const { sites } = scanCargoJson(diagnostic("src/new.rs", 2, 1), "desktop", ROOT);
  const findings = compareBaseline({ desktop: {} }, new Map([["desktop", { sites }]]));
  assert.equal(findings.length, 1);
  assert.match(findings[0], /^desktop\/src\/new\.rs: 1 unreachable_pub sites, 0 frozen/);
});

test("a frozen count above the sites found is stale and names the replacement", () => {
  const { sites } = scanCargoJson(diagnostic("src/a.rs", 2, 1), "backend", ROOT);
  const findings = compareBaseline({ backend: { "backend/src/a.rs": 3, "backend/src/gone.rs": 1 } }, new Map([["backend", { sites }]]));
  assert.deepEqual(findings, [
    `backend/src/a.rs: 1 unreachable_pub sites, 3 frozen in ${BASELINE_FILE}; the frozen count is stale, lower its backend count to 1`,
    `backend/src/gone.rs: 0 unreachable_pub sites, 1 frozen in ${BASELINE_FILE}; the frozen count is stale, delete its backend entry`,
  ]);
});

test("baseline entries must be positive counts under a known workspace", () => {
  const empty = new Map([["backend", { sites: new Map() }]]);
  const findings = compareBaseline({ backend: { "backend/src/a.rs": 0 }, mobile: {} }, empty);
  assert.equal(findings.length, 2);
  assert.match(findings[0], /unknown workspace mobile/);
  assert.match(findings[1], /must be a positive integer count, not 0/);
});

test("matching counts pass and a nonzero cargo exit fails the check", async () => {
  const root = mkdtempSync(join(tmpdir(), "rust-visibility-"));
  try {
    mkdirSync(join(root, "scripts"));
    writeFileSync(join(root, BASELINE_FILE), JSON.stringify({ backend: { "backend/src/a.rs": 1 } }));
    const calls = [];
    const clean = async (workspace, cwdRoot) => {
      calls.push([workspace, cwdRoot]);
      return { code: 0, stdout: workspace === "backend" ? diagnostic("src/a.rs", 1, 1) : finished(true) };
    };
    const passed = await checkRustVisibility(root, clean);
    assert.deepEqual(passed.findings, []);
    assert.deepEqual(calls, [["backend", root], ["desktop", root]]);
    const broken = async (workspace) => ({ code: workspace === "desktop" ? 101 : 0, stdout: diagnostic("src/a.rs", 1, 1) });
    const failed = await checkRustVisibility(root, broken);
    assert.deepEqual(failed.findings, [`desktop: cargo ${CARGO_ARGS.join(" ")} exited with code 101`]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
