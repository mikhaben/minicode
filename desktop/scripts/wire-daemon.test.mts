import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { access } from "node:fs/promises";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("wire-daemon.mts", import.meta.url));
const FRONTEND = fileURLToPath(new URL("../../", import.meta.url));
const BUILD_AND_START_WAIT = 900_000;
const ANSWER_WAIT = 30_000;
const PREFIX = "wire-daemon ";

test("the git-project driver names its head, serves committed bytes and removes its root when stdin closes", { timeout: BUILD_AND_START_WAIT + 2 * ANSWER_WAIT }, async () => {
  const driver = spawn("node", [SCRIPT, "--git-project"], { cwd: FRONTEND, stdio: ["pipe", "pipe", "inherit"], detached: true });
  const exited = once(driver, "exit");
  const said: string[] = [];
  const waiting: ((line: string) => void)[] = [];
  createInterface({ input: driver.stdout! }).on("line", line => {
    if (!line.startsWith(PREFIX)) return;
    const next = waiting.shift();
    if (next) next(line.slice(PREFIX.length)); else said.push(line.slice(PREFIX.length));
  });
  const line = (wait: number, expect: string) => new Promise<string>((yes, no) => {
    const timer = setTimeout(() => no(new Error(`the driver said nothing within ${wait} ms, expected \`${expect}…\``)), wait);
    const take = (text: string) => { clearTimeout(timer); if (text.startsWith(expect)) yes(text); else no(new Error(`the driver said \`${text}\`, expected \`${expect}…\``)); };
    const early = said.shift();
    if (early !== undefined) take(early); else waiting.push(take);
  });
  try {
    const ready = await line(BUILD_AND_START_WAIT, "ready");
    const fields = new Map(ready.split(" ").slice(1).map(field => field.split("=", 2) as [string, string]));
    assert.match(fields.get("head") ?? "", /^[0-9a-f]{40}$/);
    const project = fields.get("project")!;
    driver.stdin!.write("file src/hello.ts\n");
    const answer = await line(ANSWER_WAIT, "ok");
    assert.equal(Buffer.from(answer.slice("ok ".length), "hex").toString("utf8"), "export const hello = 1;\n");
    driver.stdin!.end();
    assert.equal(await line(ANSWER_WAIT, "disposed"), "disposed");
    const [code] = await exited;
    assert.equal(code, 0);
    await assert.rejects(access(dirname(project)), { code: "ENOENT" });
    await assert.rejects(access(join(dirname(project), "data")), { code: "ENOENT" });
  } finally {
    if (driver.exitCode === null && driver.signalCode === null) process.kill(-driver.pid!, "SIGKILL");
  }
});
