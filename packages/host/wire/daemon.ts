import { spawn } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { watch } from "node:fs";
import { cp, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { basename, join } from "node:path";
import type { MethodName, Methods } from "@minicode/protocol";

export const FRONTEND = fileURLToPath(new URL("../../../", import.meta.url));
export const BACKEND = join(FRONTEND, "backend");
export const WIRE_TARGET = join(FRONTEND, ".wire-target");
// BE support/daemon.rs DAEMON_WAIT: start, shutdown and individual wire observations.
export const DAEMON_WAIT = 10_000;
const MEASURED_WARM_START_P95_MS = 77;
// Task 1.5 cold builds take minutes; operational build deadline, not a product timeout.
export const BUILD_WAIT = 600_000;
const TIMEOUT = "/opt/homebrew/bin/gtimeout";
const disposers = new Set<() => Promise<void>>();
const builds = new Map<string, Promise<void>>();

export function launched(program: string, args: string[], cwd: string, env: NodeJS.ProcessEnv, milliseconds: number) {
  // gtimeout owns a process group and a deadline independent of the Vitest worker's lifetime.
  const child = spawn(TIMEOUT, ["-k", String(DAEMON_WAIT / 1000), String(milliseconds / 1000), program, ...args], { cwd, env, stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", data => { stdout += String(data); });
  child.stderr.on("data", data => { stderr += String(data); });
  const exited = new Promise<{ code: number | null; signal: string | null }>((yes, no) => {
    child.once("error", no);
    child.once("close", (code, signal) => yes({ code, signal }));
  });
  return { child, exited, output: () => ({ stdout, stderr }) };
}

export interface ProcessPort {
  launch(program: string, args: string[], cwd: string, env: NodeJS.ProcessEnv, milliseconds: number): {
    child: ChildProcess;
    exited: Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
    output(): { stdout: string; stderr: string };
    stop(): Promise<void>;
  };
}

const defaultProcesses: ProcessPort = {
  launch(...args) {
    const current = launched(...args);
    return {
      ...current,
      exited: current.exited as Promise<{ code: number | null; signal: NodeJS.Signals | null }>,
      async stop() {
        const timer = setTimeout(() => killGroup(current.child, "SIGKILL"), DAEMON_WAIT);
        killGroup(current.child, "SIGTERM");
        try { await current.exited; } finally { clearTimeout(timer); }
      },
    };
  },
};

export async function command(program: string, args: string[], cwd: string, env: NodeJS.ProcessEnv, milliseconds = DAEMON_WAIT, processes: ProcessPort = defaultProcesses): Promise<string> {
  const current = processes.launch(program, args, cwd, env, milliseconds);
  try {
    const { code, signal } = await current.exited;
    const { stdout, stderr } = current.output();
    if (code !== 0) throw new Error(`${program} ${args.join(" ")} exited ${code ?? signal}\n${stdout}${stderr}`);
    return stdout;
  } finally { await current.stop(); }
}

export function waitForFile<T>(root: string, path: string, read: () => Promise<T | undefined>, signal?: AbortSignal): Promise<T> {
  return new Promise((yes, no) => {
    const watcher = watch(root, { recursive: true }, () => { void check(); });
    const started = performance.now();
    const timer = setTimeout(() => finish(new Error(`${path} not ready within DAEMON_WAIT=${DAEMON_WAIT} ms: waited ${Math.round(performance.now() - started)} ms, where a warm daemon start measured p95 ${MEASURED_WARM_START_P95_MS} ms; the first exec of a newly built binary is warmed in the build step`)), DAEMON_WAIT);
    let finished = false;
    function finish(error?: Error, value?: T) {
      if (finished) return;
      finished = true; clearTimeout(timer); watcher.close();
      signal?.removeEventListener("abort", aborted);
      if (error) no(error); else yes(value!);
    }
    async function check() { try { const value = await read(); if (value !== undefined) finish(undefined, value); } catch (error) { finish(error as Error); } }
    function aborted() { finish(new Error(`${path}: readiness cancelled`)); }
    signal?.addEventListener("abort", aborted, { once: true });
    if (signal?.aborted) aborted();
    watcher.on("error", finish);
    void check();
  });
}

const GROUP_ALREADY_EXITED = new Set(["ESRCH", "EPERM"]);

export function killGroup(child: ChildProcess, signal: NodeJS.Signals) {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  try { process.kill(-child.pid, signal); } catch (error) {
    if (!GROUP_ALREADY_EXITED.has((error as NodeJS.ErrnoException).code ?? "")) throw error;
    child.kill(signal);
  }
}

export async function disposeTestDaemons() { for (const dispose of [...disposers]) await dispose(); }

export async function buildBackend(target: string, buildEnv: Record<string, string> = {}, processes?: ProcessPort): Promise<void> {
  const key = JSON.stringify([target, buildEnv]);
  const build = async () => {
    const output = await command("cargo", ["build", "--locked", "-p", "minicode-host", "--bins"], BACKEND,
      { ...process.env, PATH: `/opt/homebrew/opt/rustup/bin:${process.env.PATH}`, CARGO_NET_OFFLINE: "true", CARGO_TARGET_DIR: target, ...buildEnv }, BUILD_WAIT, processes);
    console.log(output);
    await command(join(target, "debug/minicode-host"), ["--version"], FRONTEND, process.env, BUILD_WAIT, processes);
  };
  if (processes) return build();
  if (!builds.has(key)) builds.set(key, build());
  await builds.get(key);
}

export async function isolatedEnv(root: string, fake: string): Promise<Record<string, string>> {
  for (const name of ["home", "tmp", "harness-bin", "git-isolation/hooks", "git-isolation/templates", "fake/claude/scenario"]) await mkdir(join(root, name), { recursive: true });
  const links = [];
  for (const harness of ["claude", "codex", "opencode", "pi", "fake-shell"]) {
    const link = join(root, "harness-bin", harness); await symlink(fake, link);
    if (harness !== "fake-shell") links.push(`${harness}=${link}`);
  }
  const config = join(root, "git-isolation/gitconfig"); await writeFile(config, "");
  const env: Record<string, string> = {
    HOME: join(root, "home"), TMPDIR: join(root, "tmp"), PATH: "/usr/bin:/bin", SHELL: "/bin/sh", LANG: "C.UTF-8",
    MINICODE_TEST: "1", MINICODE_TEST_ROOT: root, MINICODE_HARNESS_BINARIES: links.join(","),
    MINICODE_FAKE_SCENARIO_CLAUDE: join(root, "fake/claude/scenario"), MINICODE_FAKE_LOG_CLAUDE: join(root, "fake/claude/fake.log"),
    MINICODE_FAKE_LOG_ENV: "MINICODE_CLI_ENDPOINT,MINICODE_CLI_TOKEN",
    MINICODE_TERMINAL_SHELL: join(root, "harness-bin/fake-shell"),
    MINICODE_FAKE_SHELL_LOG: join(root, "shell.log"), MINICODE_GIT_BINARY: "/usr/bin/git",
    GIT_CONFIG_GLOBAL: config, GIT_CONFIG_SYSTEM: config, GIT_CONFIG_NOSYSTEM: "1", GIT_TEMPLATE_DIR: join(root, "git-isolation/templates"), GIT_ALLOW_PROTOCOL: "file",
    GIT_AUTHOR_NAME: "Wire fixture", GIT_AUTHOR_EMAIL: "wire@example.invalid", GIT_COMMITTER_NAME: "Wire fixture", GIT_COMMITTER_EMAIL: "wire@example.invalid",
  };
  const settings = { "core.hooksPath": join(root, "git-isolation/hooks"), "commit.gpgSign": "false", "tag.gpgSign": "false", "credential.helper": "", "protocol.allow": "never", "protocol.file.allow": "always", "init.defaultBranch": "main" };
  env.GIT_CONFIG_COUNT = String(Object.keys(settings).length);
  Object.entries(settings).forEach(([key, value], index) => { env[`GIT_CONFIG_KEY_${index}`] = key; env[`GIT_CONFIG_VALUE_${index}`] = value; });
  return env;
}

export async function freePort() {
  const listener = createServer();
  await new Promise<void>((yes, no) => { listener.once("error", no); listener.listen(0, "127.0.0.1", yes); });
  const address = listener.address();
  const chosen = typeof address === "object" && address ? address.port : 0;
  await new Promise<void>((yes, no) => listener.close(error => error ? no(error) : yes()));
  if (!chosen || chosen === 3784 || chosen === 3785) throw new Error(`Refusing daemon port ${chosen}`);
  return chosen;
}

export async function startTestDaemon(options: { lifetimeMs?: number; evidenceDir?: string; scenarioDirectory?: string; processes?: ProcessPort } = {}): Promise<{ port: number; api<M extends MethodName>(method: M, params: Methods[M]["params"], options?: { app?: string }): Promise<Methods[M]["result"]>; firstItem(topic: string, params: unknown, options?: { app?: string }): Promise<unknown>; mintTicket(): Promise<string>; stop(): Promise<void>; start(): Promise<void>; dispose(): Promise<void>; env: Record<string, string> }> {
  await buildBackend(WIRE_TARGET, {}, options.processes);
  const processes = options.processes ?? defaultProcesses;
  // BE Sandbox uses /tmp to fit the macOS 104-byte Unix-socket path limit.
  const root = await realpath(await mkdtemp("/tmp/mcw-"));
  const data = join(root, "data");
  const binary = join(WIRE_TARGET, "debug/minicode-host");
  const env = await isolatedEnv(root, join(WIRE_TARGET, "debug/fake-harness"));
  env.MINICODE_TEST_PAUSE = "wire.append.first,wire.append.second";
  const args = ["--namespace", "dev", "--data-dir", data];
  let running: ReturnType<ProcessPort["launch"]> | undefined;
  let port = 0;
  let history = "";
  async function stop() {
    if (!running) return;
    const current = running; running = undefined;
    try { await current.stop(); } finally { history += JSON.stringify(current.output()) + "\n"; }
  }
  async function start() {
    if (running) throw new Error("Test daemon already running");
    // Task 1.5 permits three starts only for the free-port handoff race (exit 78).
    for (let attempt = 0; attempt < 3; attempt++) {
      if (!port) port = await freePort();
      const current = processes.launch(binary, [...args, "--port", String(port), "serve"], root, env, options.lifetimeMs ?? 8 * DAEMON_WAIT);
      running = current;
      const readiness = new AbortController();
      const ready = waitForFile(root, "server/endpoint.json", async () => {
        try {
          const endpoint = JSON.parse(await readFile(join(data, "server/endpoint.json"), "utf8"));
          return endpoint.port === port && endpoint.pid !== undefined ? endpoint : undefined;
        } catch (error) { if ((error as NodeJS.ErrnoException).code === "ENOENT" || error instanceof SyntaxError) return; throw error; }
      }, readiness.signal);
      try {
        const result = await Promise.race([ready.then(() => ({ ready: true as const })), current.exited.then(exit => ({ ready: false as const, ...exit }))]);
        if (result.ready) return;
        history += JSON.stringify(current.output()) + "\n";
        await current.stop(); running = undefined;
        if (result.code === 78) { port = 0; continue; }
        throw new Error(`Daemon exited ${result.code ?? result.signal} before readiness\n${history}`);
      } catch (error) { await stop(); throw error; }
      finally { readiness.abort(); }
    }
    throw new Error("port_in_use after max_start_attempts=3");
  }
  let disposal: Promise<void> | undefined;
  function dispose(): Promise<void> {
    disposal ??= (async () => {
      await stop();
      const evidence = options.evidenceDir ?? join("/tmp", `${basename(root)}-evidence`);
      await mkdir(evidence, { recursive: true });
      for (const [name, path] of [["host", join(data, "logs/host.log")], ["fake", env.MINICODE_FAKE_LOG_CLAUDE], ["shell", env.MINICODE_FAKE_SHELL_LOG]]) {
        try {
          const log = await readFile(path, "utf8");
          history += `--- ${name === "host" ? "daemon" : name} ---\n${log}\n`;
          await writeFile(join(evidence, `${name}.log`), log);
        } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error; }
      }
      await writeFile(join(evidence, "daemon.log"), history);
      await rm(root, { recursive: true, force: true }); disposers.delete(dispose);
    })();
    return disposal;
  }
  disposers.add(dispose);
  try {
    if (options.scenarioDirectory) await cp(options.scenarioDirectory, env.MINICODE_FAKE_SCENARIO_CLAUDE, { recursive: true });
    await start();
  } catch (error) { await dispose(); throw error; }
  // The CLI acts for app `minicode` unless told otherwise (backend D323).
  async function api<M extends MethodName>(method: M, params: Methods[M]["params"], options: { app?: string } = {}): Promise<Methods[M]["result"]> {
    return JSON.parse(await command(binary, [...args, "api", "call", ...(options.app ? ["--app", options.app] : []), method, JSON.stringify(params)], root, env, DAEMON_WAIT, processes));
  }
  async function firstItem(topic: string, params: unknown, options: { app?: string } = {}): Promise<unknown> {
    const current = processes.launch(binary, [...args, "api", "sub", ...(options.app ? ["--app", options.app] : []), topic, JSON.stringify(params)], root, env, DAEMON_WAIT);
    try {
      const lines = createInterface({ input: current.child.stdout! });
      const line = await Promise.race([
        new Promise<string>(yes => lines.once("line", yes)),
        current.exited.then(({ code, signal }) => { throw new Error(`api sub ${topic} exited ${code ?? signal} before its first item\n${current.output().stderr}`); }),
      ]);
      return JSON.parse(line);
    } finally {
      await current.stop();
    }
  }
  return {
    get port() { return port; }, api, firstItem, env, stop, start, dispose,
    async mintTicket() {
      const ticket: unknown = (await api("auth.ticket", {})).ticket;
      if (typeof ticket !== "string" || !ticket) throw new Error("Invalid auth.ticket response");
      return ticket;
    },
  };
}
