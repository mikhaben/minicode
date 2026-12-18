import { spawn, spawnSync } from "node:child_process";
import { constants } from "node:os";
import { resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";

export const STOP_GRACE_MS = 5_000;
export const KILL_WAIT_MS = 2_000;
const POLL_MS = 20;
const REAP = "--reap";
const here = fileURLToPath(import.meta.url);

export function groupAlive(group) {
  try {
    process.kill(-group, 0);
    return true;
  } catch {
    return false;
  }
}

function signalGroup(group, signal) {
  try {
    process.kill(-group, signal);
  } catch {}
}

export function groupMembers(group) {
  const table = spawnSync("ps", ["-axo", "pid=,ppid=,pgid=,command="], { encoding: "utf8" }).stdout ?? "";
  return table.split("\n").filter((line) => line.trim().split(/\s+/)[2] === String(group)).join("\n");
}

export function launchGroup(program, args, { cwd, env, output = "pipe" } = {}) {
  const child = spawn(process.execPath, [here, REAP, program, ...args], { cwd, env, detached: true, stdio: ["pipe", output, output] });
  const exited = new Promise((resolveExit) => child.once("exit", (code, signal) => resolveExit({ code, signal })));
  const running = () => child.exitCode === null && child.signalCode === null;
  let stopping;
  const stop = () => {
    stopping ??= (async () => {
      child.stdin?.destroy();
      if (child.pid === undefined) return;
      const goneWithin = async (ms) => {
        const deadline = Date.now() + ms;
        while (running() || groupAlive(child.pid)) {
          if (Date.now() >= deadline) return false;
          await sleep(POLL_MS);
        }
        return true;
      };
      signalGroup(child.pid, "SIGTERM");
      if (await goneWithin(STOP_GRACE_MS)) return;
      signalGroup(child.pid, "SIGKILL");
      if (await goneWithin(KILL_WAIT_MS)) return;
      throw new Error(`process group ${child.pid} (${program}) still runs after SIGTERM, STOP_GRACE_MS=${STOP_GRACE_MS}, then SIGKILL, KILL_WAIT_MS=${KILL_WAIT_MS}; left:\n${groupMembers(child.pid)}`);
    })();
    return stopping;
  };
  return { child, group: child.pid, exited, running, stop };
}

export function runGroup(program, args, { cwd, env, timeoutMs, output = "pipe", signal } = {}) {
  const launched = launchGroup(program, args, { cwd, env, output });
  let stdout = "";
  let stderr = "";
  let combined = "";
  launched.child.stdout?.on("data", (chunk) => { stdout += chunk; combined += chunk; });
  launched.child.stderr?.on("data", (chunk) => { stderr += chunk; combined += chunk; });
  let timedOut = false;
  let aborted = false;
  const timer = timeoutMs === undefined ? undefined : setTimeout(() => {
    timedOut = true;
    void launched.stop().catch(() => {});
  }, timeoutMs);
  const abort = () => {
    aborted = true;
    void launched.stop().catch(() => {});
  };
  signal?.addEventListener("abort", abort, { once: true });
  if (signal?.aborted) abort();
  return new Promise((resolveRun, rejectRun) => {
    launched.child.once("error", (error) => {
      clearTimeout(timer);
      rejectRun(error);
    });
    launched.exited.then(async ({ code }) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", abort);
      try {
        await launched.stop();
      } catch (error) {
        rejectRun(error);
        return;
      }
      if (timedOut) stderr += `\n${program} did not finish within ${timeoutMs} ms`;
      resolveRun({ code, stdout, stderr, output: combined, timedOut, aborted, group: launched.group });
    });
  });
}

async function reap(program, args) {
  const group = process.pid;
  const child = spawn(program, args, { stdio: ["ignore", "inherit", "inherit"] });
  let ending = false;
  const endGroup = async () => {
    if (ending) return;
    ending = true;
    signalGroup(group, "SIGTERM");
    const deadline = Date.now() + STOP_GRACE_MS;
    while (child.exitCode === null && child.signalCode === null && Date.now() < deadline) await sleep(POLL_MS);
    signalGroup(group, "SIGKILL");
  };
  for (const name of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(name, () => {});
  process.stdin.once("close", () => void endGroup());
  process.stdin.resume();
  child.once("error", (error) => {
    process.stderr.write(`cannot start ${program}: ${error.message}\n`);
    process.exit(127);
  });
  child.once("exit", (code, signal) => {
    if (!ending) process.exit(code ?? 128 + constants.signals[signal]);
  });
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url && process.argv[2] === REAP) {
  await reap(process.argv[3], process.argv.slice(4));
}
