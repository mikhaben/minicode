import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { findings, JS_LAUNCHER, RUST_LAUNCHER } from "./check-child-processes.mjs";

const scratch = mkdtempSync(join(tmpdir(), "native-child-guard-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

function tree(name, files) {
  const root = join(scratch, name);
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  }
  return root;
}

test("a test that spawns its own long-lived child, or its own process group, fails the guard", () => {
  const root = tree("rust", {
    "apps/minibot/tests/driver.rs": 'let child = Command::new("node")\n    .process_group(0)\n    .spawn()\n    .expect("driver");\n',
    "crates/connection/tests/quick.rs": 'let ok = Command::new("kill").args(["-0", "1"]).status();\nlet group = server.process_group();\n',
  });
  const found = findings(root, []);
  assert.equal(found.length, 2, found.join("\n"));
  assert.match(found[0], /^desktop\/apps\/minibot\/tests\/driver\.rs:2: starts a child process outside the shared launcher; spawn it with support::process_group::ProcessGroup/);
  assert.match(found[1], /^desktop\/apps\/minibot\/tests\/driver\.rs:3: /);
});

test("a script that spawns a detached or plain child fails the guard, and the shared launchers do not", () => {
  const root = tree("js", {
    "parity/tool.mjs": 'const child = spawn("pnpm", ["exec", "vite"], { detached: true });\nconst match = MOCK_LINE.exec(line);\n',
    [JS_LAUNCHER]: 'const child = spawn(process.execPath, [here], { detached: true });\n',
    [RUST_LAUNCHER]: "let leader = command.process_group(0).spawn()?;\n",
  });
  const found = findings(root, []);
  assert.deepEqual(found.map((line) => line.split(": ")[0]), ["desktop/parity/tool.mjs:1"]);
  assert.match(found[0], /start it with launchGroup or runGroup from desktop\/scripts\/process-group\.mjs/);
});

test("an allowlisted line passes, and an entry that matches nothing is reported", () => {
  const root = tree("allowed", { "crates/platform/src/editor.rs": "command.spawn().map(|_| ())\n" });
  const allowlist = [
    { file: "desktop/crates/platform/src/editor.rs", literal: "command.spawn()", reason: "the editor outlives the app" },
    { file: "desktop/crates/platform/src/gone.rs", literal: ".spawn()", reason: "stale" },
  ];
  assert.deepEqual(findings(root, allowlist), ['desktop/crates/platform/src/gone.rs: allowlist entry for ".spawn()" matches nothing; remove it']);
});
