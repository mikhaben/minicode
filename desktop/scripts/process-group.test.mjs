import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { groupAlive, launchGroup, runGroup, STOP_GRACE_MS } from "./process-group.mjs";

const scratch = mkdtempSync(join(tmpdir(), "native-process-group-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
const GONE_MS = 10_000;
const IGNORES_TERM = `trap "" TERM; echo $$ > "$0"; sleep 120 & wait; wait`;
const LAUNCHER = pathToFileURL(join(import.meta.dirname, "process-group.mjs")).href;

async function assertGroupGone(group, what) {
  const deadline = Date.now() + GONE_MS;
  while (groupAlive(group)) {
    if (Date.now() >= deadline) {
      try { process.kill(-group, "SIGKILL"); } catch {}
      assert.fail(`${what}: process group ${group} still runs ${GONE_MS} ms later`);
    }
    await sleep(20);
  }
}

async function written(file) {
  const deadline = Date.now() + GONE_MS;
  for (;;) {
    try {
      const text = readFileSync(file, "utf8").trim();
      if (text) return text;
    } catch {}
    assert.ok(Date.now() < deadline, `nothing written to ${file} within ${GONE_MS} ms`);
    await sleep(20);
  }
}

test("a finished command returns its code and output and leaves no group behind", { timeout: 30_000 }, async () => {
  const result = await runGroup("sh", ["-c", "echo out; echo err >&2; exit 4"]);
  assert.equal(result.code, 4);
  assert.equal(result.stdout, "out\n");
  assert.equal(result.stderr, "err\n");
  assert.match(result.output, /out\n/);
  assert.equal(result.timedOut, false);
  await assertGroupGone(result.group, "a finished command");
});

test("a command past its deadline is stopped with its whole group, even when it ignores SIGTERM", { timeout: 30_000 }, async () => {
  const file = join(scratch, "deadline");
  const started = Date.now();
  const result = await runGroup("sh", ["-c", IGNORES_TERM, file], { timeoutMs: 300 });
  assert.equal(result.timedOut, true);
  assert.match(result.stderr, /did not finish within 300 ms/);
  assert.ok(Date.now() - started >= STOP_GRACE_MS, "SIGTERM was ignored, so only SIGKILL after the grace ends the group");
  await assertGroupGone(result.group, "a command past its deadline");
});

test("stop ends a launched group that ignores SIGTERM", { timeout: 30_000 }, async () => {
  const file = join(scratch, "stop");
  const launched = launchGroup("sh", ["-c", IGNORES_TERM, file]);
  await written(file);
  await launched.stop();
  await assertGroupGone(launched.group, "a stopped group");
});

test("an abort signal stops a running command", { timeout: 30_000 }, async () => {
  const controller = new AbortController();
  const running = runGroup("sleep", ["120"], { signal: controller.signal });
  controller.abort();
  const result = await running;
  assert.equal(result.aborted, true);
  await assertGroupGone(result.group, "an aborted command");
});

test("a parent killed with SIGKILL leaves no child behind, even one that ignores SIGTERM", { timeout: 30_000 }, async () => {
  const file = join(scratch, "orphan");
  const holder = `const { launchGroup } = await import(${JSON.stringify(LAUNCHER)}); const inner = launchGroup("sh", ["-c", ${JSON.stringify(IGNORES_TERM)}, ${JSON.stringify(file)}]); console.log(process.pid, inner.group); setInterval(() => {}, 1000);`;
  const parent = launchGroup(process.execPath, ["--input-type=module", "-e", holder]);
  const said = await new Promise((resolveSaid, rejectSaid) => {
    let output = "";
    parent.child.stdout.on("data", (chunk) => { output += chunk; if (output.includes("\n")) resolveSaid(output.trim()); });
    parent.exited.then(({ code }) => rejectSaid(new Error(`the holding parent exited ${code} before it launched its child`)));
  });
  const [holderPid, group] = said.split(" ").map(Number);
  await written(file);
  assert.ok(groupAlive(group));
  process.kill(holderPid, "SIGKILL");
  await assertGroupGone(group, "the child of a parent killed with SIGKILL");
  await parent.stop();
});
