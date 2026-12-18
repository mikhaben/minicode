import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const script = fileURLToPath(new URL("./check-catalog.mjs", import.meta.url));

function fixture(t, workspace, manifest) {
  const root = mkdtempSync(join(tmpdir(), "minicode-catalog-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(join(root, "package.json"), JSON.stringify({ name: "fixture", private: true }));
  writeFileSync(join(root, "pnpm-workspace.yaml"), `packages:\n  - "members/*"\n${workspace}`);
  mkdirSync(join(root, "members/example"), { recursive: true });
  writeFileSync(join(root, "members/example/package.json"), JSON.stringify({ name: "example", ...manifest }));
  return root;
}

function run(root) {
  return spawnSync(process.execPath, [script, root], { encoding: "utf8", timeout: 30_000 });
}

test("reports a hand pin with its manifest path and dependency name", t => {
  const root = fixture(t, "", { dependencies: { react: "19.2.8" } });
  const result = run(root);
  assert.equal(result.status, 1, result.stderr);
  assert.equal(result.stderr.trim(), 'members/example/package.json: react uses "19.2.8", expected a catalog: reference');
});

test("reports an unused named catalog entry", t => {
  const root = fixture(t, 'catalogs:\n  web:\n    react: "19.2.8"\n', {});
  const result = run(root);
  assert.equal(result.status, 1, result.stderr);
  assert.equal(result.stderr.trim(), "pnpm-workspace.yaml: catalog web entry react is used by no package");
});

test("accepts catalog references and exempts workspace references", t => {
  const root = fixture(t, 'catalog:\n  react: "19.2.8"\n', {
    dependencies: { react: "catalog:", fixture: "workspace:*" },
  });
  const result = run(root);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), "catalog: ok (2 packages, 1 entries)");
});
