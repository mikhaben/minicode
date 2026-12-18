import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const { appRelease } = createRequire(import.meta.url)("../../scripts/app-release.cjs");

// Defects: a release that hides uncommitted changes, or a build outside git that fails instead of naming its version.
test("the release names the version, the commit and uncommitted changes", t => {
  const dir = mkdtempSync(join(tmpdir(), "app-release-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  assert.deepEqual(appRelease("0.1.0", dir), { version: "0.1.0" });
  const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t.test", ...args], { cwd: dir, encoding: "utf8", env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" } }).trim();
  git("init");
  writeFileSync(join(dir, "file"), "one");
  git("add", "file");
  git("commit", "-m", "one");
  const commit = git("rev-parse", "HEAD"), committedAt = Number(git("log", "-1", "--format=%ct"));
  assert.deepEqual(appRelease("0.1.0", dir), { version: "0.1.0", stamp: { committedAt, commit, dirty: false } });
  writeFileSync(join(dir, "file"), "two");
  assert.deepEqual(appRelease("0.1.0", dir), { version: "0.1.0", stamp: { committedAt, commit, dirty: true } });
});
