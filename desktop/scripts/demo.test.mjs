import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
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
  return { app, folder: join(root, "demo"), args: async () => JSON.parse(await readFile(report, "utf8")) };
}
const after = (args, flag) => args[args.indexOf(flag) + 1];

test("the demo opens the app on the seeded mock and leaves no process behind", DEADLINE, async (t) => {
  const { app, folder, args } = await fakeApp(t, "process.exit(0);");
  const said = [];
  let mock;
  await runDemo({ app, folder, seed: "7", say: (line) => said.push(line), startMock: async (...given) => (mock = await startMockServer(...given)) });
  const given = await args();
  assert.equal(after(given, "--mock-url"), mock.url);
  assert.equal(after(given, "--ticket"), mock.ticket);
  assert.equal(mock.showcase.seed, 7);
  assert.ok(mock.showcase.suggestions.length > 0);
  for (const prompt of mock.showcase.suggestions) assert.ok(said.join("\n").includes(prompt), prompt);
  assert.match(said.join("\n"), /pnpm demo --seed 7/);
  assert.equal(after(given, "--data-root"), folder);
  assert.equal(groupAlive(mock.group), false);
});

test("the look and its photos carry over to the next demo while the last one's sessions do not", DEADLINE, async (t) => {
  const { app, folder } = await fakeApp(t, `const { mkdirSync, existsSync, writeFileSync } = require("node:fs");
const root = args[args.indexOf("--data-root") + 1], look = ["preferences/device-settings.json", "backgrounds/photo.png", "project-chat-backgrounds/tide.png"], session = ["device-settings.json", "cache/list.json"];
const there = (paths) => paths.filter((path) => existsSync(root + "/" + path)).length;
const second = there(look) === look.length;
if (there(session) || (!second && there(look))) process.exit(4);
for (const path of [...look, ...session]) { mkdirSync(require("node:path").dirname(root + "/" + path), { recursive: true }); writeFileSync(root + "/" + path, "{}"); }
process.exit(second ? 5 : 0);`);
  await runDemo({ app, folder, seed: "7", say: () => {} });
  await assert.rejects(runDemo({ app, folder, seed: "8", say: () => {} }), /exit 5/);
});

test("stopping the demo closes the app and the mock", DEADLINE, async (t) => {
  const { app, folder, args } = await fakeApp(t, "setInterval(() => {}, 1000);");
  const stopping = new AbortController();
  let mock;
  const running = runDemo({ app, folder, seed: "7", signal: stopping.signal, say: () => {}, startMock: async (...given) => (mock = await startMockServer(...given)) });
  let given;
  while (!given) { await new Promise((next) => setTimeout(next, 20)); given = await args().catch(() => undefined); }
  stopping.abort();
  await running;
  assert.equal(groupAlive(mock.group), false);
});

test("an app that fails to start ends the demo with its exit code", DEADLINE, async (t) => {
  const { app, folder } = await fakeApp(t, "process.exit(3);");
  await assert.rejects(runDemo({ app, folder, seed: "7", say: () => {} }), /Minicode ended with exit 3/);
});

test("a missing app is refused before the mock starts, with the install command", DEADLINE, async () => {
  let started = false;
  await assert.rejects(runDemo({ app: "/nonexistent/Minicode.app", folder: "/nonexistent/demo", say: () => {}, startMock: async () => { started = true; } }), /install:app --app minicode/);
  assert.equal(started, false);
});
