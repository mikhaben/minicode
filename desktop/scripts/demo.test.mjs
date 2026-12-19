import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runDemo } from "./demo.mjs";
import { groupAlive } from "./process-group.mjs";
import { startMockServer } from "../parity/compare.mjs";

const DEADLINE = { timeout: 60_000 };

async function fakeApp(t, body) {
  const root = await mkdtemp(join(tmpdir(), "minicode-demo-test-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const app = join(root, "Minicode.app"), program = join(app, "Contents/MacOS/minicode"), report = join(root, "args.json");
  await mkdir(join(app, "Contents/MacOS"), { recursive: true });
  await writeFile(program, `#!/usr/bin/env node\nconst args = process.argv.slice(2);require("node:fs").writeFileSync(${JSON.stringify(report)}, JSON.stringify(args));\n${body}\n`);
  await chmod(program, 0o755);
  return { app, args: async () => JSON.parse(await readFile(report, "utf8")) };
}
const after = (args, flag) => args[args.indexOf(flag) + 1];

test("the demo opens the app on the seeded mock with throwaway data and leaves nothing behind", DEADLINE, async (t) => {
  const { app, args } = await fakeApp(t, "process.exit(0);");
  const said = [];
  let mock;
  await runDemo({ app, seed: "7", say: (line) => said.push(line), startMock: async (...given) => (mock = await startMockServer(...given)) });
  const given = await args();
  assert.equal(after(given, "--mock-url"), mock.url);
  assert.equal(after(given, "--ticket"), mock.ticket);
  assert.equal(mock.showcase.seed, 7);
  assert.ok(mock.showcase.suggestions.length > 0);
  for (const prompt of mock.showcase.suggestions) assert.ok(said.join("\n").includes(prompt), prompt);
  assert.match(said.join("\n"), /pnpm demo --seed 7/);
  await assert.rejects(stat(after(given, "--data-root")), { code: "ENOENT" });
  assert.equal(groupAlive(mock.group), false);
});

test("stopping the demo closes the app, the mock and the data", DEADLINE, async (t) => {
  const { app, args } = await fakeApp(t, "setInterval(() => {}, 1000);");
  const stopping = new AbortController();
  let mock;
  const running = runDemo({ app, seed: "7", signal: stopping.signal, say: () => {}, startMock: async (...given) => (mock = await startMockServer(...given)) });
  let given;
  while (!given) { await new Promise((next) => setTimeout(next, 20)); given = await args().catch(() => undefined); }
  stopping.abort();
  await running;
  await assert.rejects(stat(after(given, "--data-root")), { code: "ENOENT" });
  assert.equal(groupAlive(mock.group), false);
});

test("an app that fails to start ends the demo with its exit code", DEADLINE, async (t) => {
  const { app } = await fakeApp(t, "process.exit(3);");
  await assert.rejects(runDemo({ app, seed: "7", say: () => {} }), /Minicode ended with exit 3/);
});

test("a missing app is refused before the mock starts, with the install command", DEADLINE, async () => {
  let started = false;
  await assert.rejects(runDemo({ app: "/nonexistent/Minicode.app", say: () => {}, startMock: async () => { started = true; } }), /install:app --app minicode/);
  assert.equal(started, false);
});
