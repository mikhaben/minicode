import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { checkMonorepoLayout, REQUIRED_ROOTS, RETIRED_ROOTS } from "./check-monorepo-layout.mjs";

const deletedApp = ["apps", "minicode-pc"].join("/");
const formerNative = name => ["native", name].join("/");
const climbToApps = ["..", "apps"].join("/");
function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "monorepo-layout-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const path of REQUIRED_ROOTS) mkdirSync(join(root, path));
  return { root, write(path, text) { mkdirSync(dirname(join(root, path)), { recursive: true }); writeFileSync(join(root, path), text); } };
}

test("requires each final repository root", t => {
  const { root } = fixture(t);
  assert.deepEqual(checkMonorepoLayout(root).errors, []);
  for (const path of REQUIRED_ROOTS) {
    rmSync(join(root, path), { recursive: true });
    assert.ok(checkMonorepoLayout(root).errors.includes(`missing required root ${path}`));
    mkdirSync(join(root, path));
  }
});

test("rejects a restored retired app or shared package directory", t => {
  const { root } = fixture(t);
  for (const path of RETIRED_ROOTS) {
    mkdirSync(join(root, path, ...(path === "apps" ? ["minicode-pc"] : [])), { recursive: true });
    assert.ok(checkMonorepoLayout(root).errors.includes(`retired directory ${path} must not exist`));
    rmSync(join(root, path), { recursive: true });
  }
});

test("rejects active imports and operational docs, tests and dotfiles", t => {
  const { root, write } = fixture(t);
  for (const path of ["packages/core/src/index.ts", "packages/core/src/import.test.ts", "docs/current.md", ".config.json"]) {
    write(path, `import "../../../${deletedApp}/src/App";`);
    assert.ok(checkMonorepoLayout(root).errors.some(error => error.startsWith(`${path}:1: operational reference`)));
  }
});

test("distinguishes immutable provenance from live references on the same line", t => {
  const { root, write } = fixture(t);
  const source = `${"a".repeat(40)}:${deletedApp}/src/App.tsx`;
  write("docs/current.md", `Source: ${source}`);
  assert.deepEqual(checkMonorepoLayout(root).errors, []);
  write("docs/current.md", `Source: ${source}; run ${deletedApp}/dev`);
  assert.equal(checkMonorepoLayout(root).errors.length, 1);
  write("docs/plans/history.md", `Historical input: ${deletedApp}`);
  assert.equal(checkMonorepoLayout(root).classified.length, 1);
  write("packages/core/src/live.ts", `import "${source}";`);
  assert.ok(checkMonorepoLayout(root).errors.some(error => error.startsWith("packages/core/src/live.ts:1: operational reference")));
});

test("accepts only commit-qualified old paths in the desktop parity source manifest", t => {
  const { root, write } = fixture(t);
  const path = "desktop/parity/baseline-sources.txt";
  const source = `${"a".repeat(40)}:${deletedApp}/src/App.tsx`;
  write(path, `${source}\n`);
  assert.deepEqual(checkMonorepoLayout(root).errors, []);
  write(path, `${source} extra\n${deletedApp}/src/App.tsx\n`);
  assert.equal(checkMonorepoLayout(root).errors.length, 2);
});

test("rejects a repository-relative join even when the app folder is a variable", t => {
  const { root, write } = fixture(t);
  write("desktop/installer.test.mjs", `const cli = join(repository, '${"app" + "s"}', folder, 'scripts/install-app.mjs');`);
  assert.ok(checkMonorepoLayout(root).errors.some(error => error.includes("operational join into retired apps root")));
});

test("rejects commands under the former native root but not names that end in native", t => {
  const { root, write } = fixture(t);
  write("desktop/crates/platform/tests/fixtures/dates.tsv", `# regenerate with node ${formerNative("scripts")}/intl-date-vectors.mjs\n`);
  assert.ok(checkMonorepoLayout(root).errors.some(error => error.startsWith("desktop/crates/platform/tests/fixtures/dates.tsv:1: operational reference")));
  write("desktop/crates/platform/tests/fixtures/dates.tsv", "# regenerate with node desktop/scripts/intl-date-vectors.mjs\n");
  write("packages/core/src/native.ts", `import "@minicode/platform-native/src/push";\nconst ui = "packages/ui-native/src/markdown/";\n`);
  write("desktop/parity/corpus/code/commit.sample", `#\tmodified:   ${formerNative("vendor")}/gpui-pre/src/lib.rs\n`);
  assert.deepEqual(checkMonorepoLayout(root).errors, []);
});

test("resolves a relative climb from its own folder before calling it a retired root", t => {
  const { root, write } = fixture(t);
  write("backend/AGENTS.md", `The React desktops live in \`${climbToApps}\` (\`../AGENTS.md\`).\n`);
  assert.ok(checkMonorepoLayout(root).errors.includes(`backend/AGENTS.md:1: relative reference to retired root apps: The React desktops live in \`${climbToApps}\` (\`../AGENTS.md\`).`));
  write("backend/AGENTS.md", "The native clients live in `../desktop`.\n");
  write("desktop/scripts/input-origins.json", `{ "${climbToApps}/minicode/src/settings/contract.txt": [] }\n`);
  assert.deepEqual(checkMonorepoLayout(root).errors, []);
});
