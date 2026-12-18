import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { runReach } from "./reach.mjs";
import { mockServing, startMockServer } from "./compare.mjs";

test("interrupting mock startup terminates its owned process group", { timeout: 10_000 }, async () => {
  const controller = new AbortController();
  const starting = startMockServer(["--scenario", "demo"], { signal: controller.signal });
  controller.abort(new Error("capture test cancellation"));
  await assert.rejects(starting, /capture test cancellation/);
});

test("the mock server gets the React boot workspace and controlled reminder fixture", () => {
  assert.deepEqual(mockServing({ app: "minicode", url: "/?scenario=demo&view=notifications-demo&fixture=due-reminder" }), { args: ["--scenario", "demo", "--workspace", "files-editor", "--fixture", "due-reminder"] });
  assert.deepEqual(mockServing({ app: "minicode", url: "/?scenario=demo&view=connections-demo&fixture=running" }), { args: ["--scenario", "demo"] });
});

test("end-state captures explicitly onboard without changing the first-run worlds", () => {
  assert.deepEqual(mockServing({ app: "minibot", url: "/?source=host-mock&state=forbidden" }), { args: ["--minibot", "forbidden", "--fixture", "onboarded"] });
  assert.deepEqual(mockServing({ app: "minibot", url: "/?source=host-mock&state=first-run" }), { args: ["--minibot", "first-run"] });
});

test("every current-platform state runs in isolation and a PNG without an expect receipt cannot pass", async () => {
  const out = mkdtempSync(join(tmpdir(), "native-reach-test-"));
  const calls = [];
  const roots = [];
  const stopped = [];
  const states = [
    { id: "silent", app: "minicode", platform: "macos", url: "/?scenario=demo" },
    { id: "stale", app: "minicode", platform: "macos", url: "/?scenario=demo" },
    { id: "good", app: "minibot", platform: "macos", url: "/?source=host-mock&state=home" },
    { id: "demo", app: "minibot", platform: "macos", url: "/?scenario=needs-you" },
    { id: "linux", app: "minicode", platform: "linux", url: "/?scenario=demo" },
  ];
  writeFileSync(join(out, "stale.png"), "previous capture");
  try {
    const report = await runReach({
      states, binaries: { minicode: "mc", minibot: "mb" }, platform: "macos", out,
      startMock: async (args) => ({ url: "ws://127.0.0.1:9", ticket: "ab", stop: () => { stopped.push(args); } }),
      runCapture: async (binary, args) => {
        const value = (key) => args[args.indexOf(key) + 1];
        const id = value("--screenshot");
        calls.push([binary, id]);
        const root = value("--data-root");
        assert.ok(existsSync(root));
        roots.push(root);
        if (id !== "stale") writeFileSync(value("--out"), "synthetic PNG");
        return { code: 0, output: id === "silent" ? "" : `screenshot: state ${id} reached its expect target\n` };
      },
    });
    assert.deepEqual(calls, [["mc", "silent"], ["mc", "stale"], ["mb", "good"], ["mb", "demo"]]);
    assert.equal(new Set(roots).size, 4);
    assert.ok(roots.every((root) => !existsSync(root)));
    assert.equal(stopped.length, 4);
    assert.deepEqual(report.results.map((entry) => entry.result), ["failed", "failed", "reached", "failed", "unavailable"]);
    assert.equal(report.results[0].reason, "capture exited successfully without reaching its expect target");
    assert.equal(report.results[1].reason, "capture reached its expect target but did not create a fresh PNG");
    assert.equal(report.compared, false);
    assert.deepEqual(JSON.parse(readFileSync(join(out, "report.json"), "utf8")), report);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});
