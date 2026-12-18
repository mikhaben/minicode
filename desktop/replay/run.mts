import { access, cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isDeepStrictEqual, parseArgs } from "node:util";
import { createHash } from "node:crypto";
import type { ProcessPort } from "../../packages/host/wire/daemon.ts";
import { BUILD_WAIT, command, FRONTEND, startTestDaemon, WIRE_TARGET } from "../../packages/host/wire/daemon.ts";
import { launchGroup } from "../scripts/process-group.mjs";
import { ownWindows, prepareWindowProbe } from "../parity/style.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const NATIVE = join(HERE, "..");
const CAPTURE_MS = 180_000;
const TEST = "replay_capture::runs_requested_actions";
const DEFAULT_ACTIONS = join(HERE, "actions.json");
const DRIVER_RECEIPT = join(NATIVE, "target/replay-driver.json");
const LAST_REPORT = join(NATIVE, "target/replay-last-report.json");
const AGENT = { harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" } as const;
const BADGE_PROMPT = "Show the badge";
const BADGE = { key: "role", text: "captain" } as const;
const PLUGIN = { id: "replay", key: "replay.status", text: "plugin ok", prompt: "Show the plugin badge" } as const;
export const CONTRIBUTIONS = {
  key: "replay-badge.status",
  text: "[captain ready]",
  prompt: "Show the configured badge",
  plugins: ["replay-badge", "replay-buttons"],
  buttons: ["toolbar-plugin-replay-buttons.docs", "toolbar-plugin-replay-buttons.paste", "composer-plugin-replay-buttons.paste", "composer-plugin-replay-buttons.docs"],
  settings: { "replay-badge": { pill: "captain", style: "brackets", ready: true } },
} as const;
export const PILLS: Record<string, { key: string; text: string }> = { badge: BADGE, "plugin-badge": PLUGIN, "plugin-contributions": CONTRIBUTIONS };
const CLI_MS = 10_000;
const POLL_MS = 20;
const TARGETS = {
  minicode: ["-p", "minicode-native", "--test", "replay_capture"],
  minibot: ["-p", "minibot-native", "--bin", "minibot-native"],
} as const;

export function scenarioFor(app: string, scenario: string) {
  if (!(app === "minicode" && ["chat", "sessions", "badge", "plugin-badge", "plugin-contributions"].includes(scenario)) && !(app === "minibot" && scenario === "home") && !(["minicode", "minibot"].includes(app) && ["approval-allow", "approval-deny", "approval-stop"].includes(scenario))) {
    throw new Error(`unsupported app/scenario ${app}/${scenario}; supported: minicode/chat, minicode/sessions, minicode/badge, minicode/plugin-badge, minicode/plugin-contributions, minibot/home, both apps/approval-allow|approval-deny|approval-stop`);
  }
  return { app: app as keyof typeof TARGETS, directory: join(HERE, "scenarios", scenario), actions: scenario === "chat" ? DEFAULT_ACTIONS : join(HERE, "scenarios", scenario, `${app}.json`) };
}

export async function prepareScenarios(app: string, scenario: string, out: string) {
  const selected = scenarioFor(app, scenario);
  const scripted = join(out, "scenario");
  await mkdir(scripted, { recursive: true });
  for (const name of ["1.jsonl", "2.jsonl", "default.jsonl"]) await rm(join(scripted, name), { force: true });
  await cp(join(selected.directory, "default.jsonl"), join(scripted, "1.jsonl"));
  if (scenario === "sessions") await cp(join(selected.directory, "default.jsonl"), join(scripted, "2.jsonl"));
  await writeFile(join(scripted, "default.jsonl"), JSON.stringify({ exit: 88 }) + "\n");
  const catalog = [
    { expect_stdin: { type: "control_request", request: { subtype: "initialize" } } },
    { emit: { type: "control_response", response: { subtype: "success", request_id: "mc_catalog_init", response: {} } } },
    { expect_stdin: { type: "control_request", request: { subtype: "list_models" } } },
    { emit: { type: "control_response", response: { subtype: "success", request_id: "mc_list_models", response: { models: [{ value: "claude-sonnet-5", displayName: "Claude Sonnet 5" }] } } } },
  ];
  await writeFile(join(scripted, "catalog.jsonl"), catalog.map(step => JSON.stringify(step)).join("\n") + "\n");
  return scripted;
}

type Grant = { endpoint: string; token: string };
type FakeRecord = { pid?: number; env?: Record<string, string>; stdin?: string; catalog?: boolean; text_run?: boolean };

export function pillId(key: string) {
  return `composer-badge-${key}`;
}

export function heldTurnGrant(log: string, prompt: string): Grant | undefined {
  const records = log.split("\n").slice(0, -1).filter(Boolean).map(line => JSON.parse(line) as FakeRecord);
  for (const start of records) {
    const endpoint = start.env?.MINICODE_CLI_ENDPOINT, token = start.env?.MINICODE_CLI_TOKEN;
    if (!endpoint || !token || start.catalog || start.text_run) continue;
    if (records.some(record => record.pid === start.pid && record.stdin?.includes(prompt))) return { endpoint, token };
  }
  return undefined;
}

export async function pollUntil<T>(probe: () => Promise<T | undefined>, ended: AbortSignal, deadlineMs: number, what: string): Promise<T> {
  const started = performance.now();
  while (!ended.aborted) {
    const found = await probe();
    if (found !== undefined) return found;
    if (performance.now() - started > deadlineMs) throw new Error(`${what} did not happen within ${deadlineMs} ms`);
    await new Promise(next => setTimeout(next, POLL_MS));
  }
  throw new Error(`the driver ended before ${what}`);
}

async function readIfPresent(path: string) {
  return readFile(path, "utf8").catch((error: NodeJS.ErrnoException) => { if (error.code === "ENOENT") return ""; throw error; });
}

export function processPort() {
  const owned = new Set<ReturnType<ProcessPort["launch"]>>();
  const groups: number[] = [];
  const port: ProcessPort = {
    launch(program, args, cwd, env, milliseconds) {
      const launched = launchGroup(program, args, { cwd, env });
      if (launched.group) groups.push(launched.group);
      let stdout = "", stderr = "";
      let timedOut = false;
      const started = performance.now();
      launched.child.stdout?.on("data", chunk => { stdout += String(chunk); });
      launched.child.stderr?.on("data", chunk => { stderr += String(chunk); });
      const timer = setTimeout(() => {
        timedOut = true;
        stderr += `\n${program} took ${Math.round(performance.now() - started)} ms; budget ${milliseconds} ms`;
        void launched.stop().catch(error => { stderr += `\n${error}`; });
      }, milliseconds);
      const current: ReturnType<ProcessPort["launch"]> = {
        child: launched.child,
        exited: launched.exited.then(exit => ({ ...exit, code: timedOut ? 124 : exit.code })),
        output: () => ({ stdout, stderr }),
        async stop() {
          clearTimeout(timer);
          await launched.stop();
          owned.delete(current);
        },
      };
      owned.add(current);
      return current;
    },
  };
  return {
    port, groups,
    async dispose() {
      const results = await Promise.allSettled([...owned].map(current => current.stop()));
      const failed = results.filter(result => result.status === "rejected");
      if (failed.length) throw new Error(`owned-child cleanup failed: ${JSON.stringify(failed)}`);
      return { complete: true, remaining: [...owned].map(current => current.child.pid) };
    },
  };
}

export function executableFromCargo(stdout: string, app = "minicode"): string {
  for (const line of stdout.split("\n")) {
    if (!line.startsWith("{")) continue;
    const message = JSON.parse(line);
    if (message.reason === "compiler-artifact" && message.profile?.test && message.target?.name === (app === "minicode" ? "replay_capture" : "minibot-native") && message.target.kind.includes(app === "minicode" ? "test" : "bin") && message.executable) return message.executable;
  }
  throw new Error("cargo produced no replay_capture test executable");
}

async function build(port: ProcessPort, app: keyof typeof TARGETS, out?: string) {
  const current = port.launch("cargo", ["test", "--locked", "--no-run", "--message-format=json-render-diagnostics", ...TARGETS[app]], NATIVE, { ...process.env, CARGO_INCREMENTAL: "0" }, BUILD_WAIT);
  let stdout: string;
  try {
    const exit = await current.exited;
    const output = current.output();
    stdout = output.stdout;
    if (out) await writeFile(join(out, "build.jsonl"), `${stdout}\n${output.stderr}`);
    if (exit.code !== 0) throw new Error(`capture driver build exited ${exit.code ?? exit.signal}; see build.jsonl: ${output.stderr.slice(-3000)}`);
  } finally { await current.stop(); }
  const executable = executableFromCargo(stdout, app);
  await access(executable);
  const receipt = await readJson(DRIVER_RECEIPT).catch(() => ({}));
  await writeFile(DRIVER_RECEIPT, JSON.stringify({ ...receipt, [app]: executable }));
  return executable;
}

async function readJson(path: string) { return JSON.parse(await readFile(path, "utf8")); }

function texts(session: any, role: string): string[] {
  return (session?.session?.blocks ?? []).filter((block: any) => block.role === role).map((block: any) => block.text);
}

export async function replay(options: { app: string; scenario: string; out: string; actions?: string }) {
  if (!isAbsolute(options.out)) throw new Error("--out must be an absolute path");
  const out = options.out;
  await mkdir(out, { recursive: true });
  const lock = join(out, ".running");
  await writeFile(lock, String(process.pid), { flag: "wx" });
  const owner = processPort();
  let daemon: Awaited<ReturnType<typeof startTestDaemon>> | undefined;
  const report: any = { app: options.app, case: options.scenario, startedAt: new Date().toISOString(), status: "failed", states: ["prepare"], assertions: [], captures: [], snapshots: [], finalArtifacts: { available: false, reason: "renderer not started" } };
  let windows: { polls: number; seen: unknown[] } = { polls: 0, seen: [] };
  let endWindows: (() => Promise<void>) | undefined;
  let error: unknown;
  try {
    for (const name of ["failure.png", "failure-locators.json", "report.json", "capture.png", "locators.json", "session.json", "turn-1.png", "turn-2.png"]) await rm(join(out, name), { force: true });
    const selected = scenarioFor(options.app, options.scenario);
    const scenarios = selected.directory;
    await access(join(scenarios, "default.jsonl"));
    const actions = options.actions ?? selected.actions;
    if (!isAbsolute(actions)) throw new Error("--actions must be an absolute file");
    await access(actions);
    report.source = { revision: (await command("/usr/bin/git", ["rev-parse", "HEAD"], FRONTEND, process.env, 10_000, owner.port)).trim(), dirty: (await command("/usr/bin/git", ["status", "--porcelain"], FRONTEND, process.env, 10_000, owner.port)).trim() !== "" };
    const hash = createHash("sha256").update(await command("/usr/bin/git", ["diff", "HEAD"], FRONTEND, process.env, 10_000, owner.port));
    const untracked = await command("/usr/bin/git", ["ls-files", "--others", "--exclude-standard"], FRONTEND, process.env, 10_000, owner.port);
    for (const path of untracked.trim().split("\n").filter(Boolean).sort()) hash.update(path).update(await readFile(join(FRONTEND, path)));
    report.source.patchSha256 = hash.digest("hex");
    const executable = await build(owner.port, selected.app, out);
    report.driver = executable;
    await command(executable, ["--ignored", "--exact", TEST, "--nocapture", "--test-threads", "1"], NATIVE, { ...process.env, MINICODE_REPLAY_ACTIONS: actions, MINICODE_REPLAY_OUT: out, MINICODE_REPLAY_VALIDATE: "1" }, CAPTURE_MS, owner.port);
    const run = async (program: string, args: string[], settings: any = {}) => {
      const current = owner.port.launch(program, args, settings.cwd ?? NATIVE, settings.env ?? process.env, settings.timeoutMs ?? 10_000);
      try { const exit = await current.exited; return { ...exit, ...current.output() }; } finally { await current.stop(); }
    };
    const { probe } = await prepareWindowProbe(join(out, "window-probe"), { run });
    let stopped = false;
    const watcher = (async () => {
      while (!stopped) {
        const [listed, table] = await Promise.all([run(probe, []), run("/bin/ps", ["-A", "-o", "pid=,ppid="])]);
        if (listed.code !== 0 || table.code !== 0) throw new Error("window probe failed");
        windows.polls++;
        windows.seen.push(...ownWindows(JSON.parse(listed.stdout), table.stdout).filter((window: any) => window.shown));
        await new Promise(done => setTimeout(done, 500));
      }
    })();
    watcher.catch(() => {});
    endWindows = async () => { stopped = true; await watcher; };
    const scripted = await prepareScenarios(selected.app, options.scenario, out);
    const turns = (await readFile(join(scenarios, "default.jsonl"), "utf8")).trim().split("\n").map(line => JSON.parse(line)).filter(step => step.expect_stdin?.type === "user").length;
    const processes: ProcessPort = {
      launch(program, args, cwd, env, milliseconds) {
        return owner.port.launch(program, args, cwd, { ...env, MINICODE_FAKE_CATALOG_SCENARIO_CLAUDE: join(scripted, "catalog.jsonl") }, milliseconds);
      },
    };
    daemon = await startTestDaemon({ lifetimeMs: CAPTURE_MS, evidenceDir: out, scenarioDirectory: scripted, processes });
    report.states.push("daemon-ready");
    const root = daemon.env.MINICODE_TEST_ROOT;
    const project = join(root, "project");
    await mkdir(project);
    await writeFile(join(project, "README.md"), "# Replay project\n");
    for (const args of [["init", "-q"], ["add", "README.md"], ["commit", "-q", "-m", "Replay fixture"]]) await command("/usr/bin/git", args, project, daemon.env, 10_000, owner.port);
    const added = await daemon.api("projects.add", { cwd: project });
    await daemon.api("settings.set", { key: "models.defaults", value: { defaultHarness: "claude", defaultModels: { claude: AGENT.model }, runtimeMode: "supervised" } });
    await command(join(root, "harness-bin/claude"), ["--version"], root, daemon.env, BUILD_WAIT, owner.port);
    let home: { sessionId: string; projectId: string } | undefined;
    if (selected.app === "minibot") {
      home = await daemon.api("minibot.home.ensure", AGENT, { app: "minibot" });
      await daemon.api("minibot.profile.update", { name: "Mini", onboarded: true }, { app: "minibot" });
      report.home = { sessionId: home.sessionId, projectId: home.projectId };
    }
    const contributes = options.scenario === "plugin-contributions";
    const plugins = join(root, "data/plugins");
    const digestOf = async (id: string) => ({ id, digest: createHash("sha256").update(await readFile(join(plugins, id, "minicode-plugin.json"))).digest("hex") });
    for (const id of contributes ? CONTRIBUTIONS.plugins : options.scenario === "plugin-badge" ? [PLUGIN.id] : []) {
      await mkdir(plugins, { recursive: true });
      await cp(join(scenarios, id), join(plugins, id), { recursive: true });
    }
    if (options.scenario === "plugin-badge") await daemon.api("settings.set", { key: "plugins.enabled", value: [await digestOf(PLUGIN.id)] });
    report.states.push("driving");
    const appRoot = join(root, "app");
    await mkdir(appRoot);
    async function drive(actionFile: string, directory: string) {
      for (const name of ["failure.png", "failure-locators.json", "capture.png", "locators.json", "session.json", "driver.log"]) await rm(join(directory, name), { force: true });
      const ticket = (await daemon!.api("auth.ticket", {}, { app: selected.app })).ticket;
      const childEnv = { ...daemon!.env, MINICODE_REPLAY_URL: `ws://127.0.0.1:${daemon!.port}/ws`, MINICODE_REPLAY_TICKET: ticket, MINICODE_REPLAY_DATA_ROOT: appRoot, MINICODE_REPLAY_ACTIONS: actionFile, MINICODE_REPLAY_OUT: directory, MINICODE_REPLAY_CASE: options.scenario, MINICODE_REPLAY_TURNS: String(turns), ...(contributes ? { MINICODE_REPLAY_CLIPBOARD: CONTRIBUTIONS.prompt } : {}) };
      const current = owner.port.launch(executable, ["--ignored", "--exact", TEST, "--nocapture", "--test-threads", "1"], NATIVE, childEnv, CAPTURE_MS);
      try {
        const result = await current.exited;
        await writeFile(join(directory, "driver.log"), JSON.stringify(current.output(), null, 2));
        if (result.code !== 0) {
          const fresh = await Promise.all(["failure.png", "failure-locators.json"].map(name => access(join(directory, name)).then(() => true, () => false)));
          report.finalArtifacts = fresh.every(Boolean) ? { available: true, png: join(directory, "failure.png"), locators: join(directory, "failure-locators.json") } : { available: false, reason: "driver exited or exceeded its 180000 ms budget without a final renderer frame; see driver.log" };
          throw new Error(`case ${selected.app}/${options.scenario} driver exited ${result.code ?? result.signal}: ${current.output().stderr}`);
        }
      } finally { await current.stop(); }
      report.captures.push(join(directory, "capture.png"));
      report.snapshots.push(join(directory, "locators.json"));
      report.actionReceipts ??= [];
      report.actionReceipts.push(join(directory, "driver-actions.json"));
      report.finalArtifacts = { available: true, png: join(directory, "capture.png"), locators: join(directory, "locators.json") };
      return readJson(join(directory, "session.json"));
    }
    async function setBadge(ended: AbortSignal) {
      const log = daemon!.env.MINICODE_FAKE_LOG_CLAUDE;
      const grant = await pollUntil(async () => heldTurnGrant(await readIfPresent(log), BADGE_PROMPT), ended, CAPTURE_MS, "the fake harness logging the held turn's CLI grant (fake.log)");
      await pollUntil(() => access(join(out, "turn-1.png")).then(() => true, () => undefined), ended, CAPTURE_MS, "the driver drawing the held turn's pending request (turn-1.png)");
      const cli = join(root, "data/agent-cli/minicode-cli");
      const env = { ...daemon!.env, MINICODE_CLI_ENDPOINT: grant.endpoint, MINICODE_CLI_TOKEN: grant.token };
      const current = owner.port.launch(cli, ["badge", "set", "--key", BADGE.key, "--text", BADGE.text], root, env, CLI_MS);
      try {
        const exit = await current.exited;
        const { stdout, stderr } = current.output();
        let reply: { ok?: unknown; result?: unknown } | undefined;
        try { reply = JSON.parse(stdout); } catch { reply = undefined; }
        if (exit.code !== 0 || reply?.ok !== true || JSON.stringify(reply.result) !== JSON.stringify(BADGE)) throw new Error(`minicode-cli badge set exited ${exit.code ?? exit.signal}: ${stdout}${stderr}`);
        return reply.result;
      } finally { await current.stop(); }
    }
    const turnEnded = new AbortController();
    const badge = options.scenario === "badge" ? setBadge(turnEnded.signal) : undefined;
    badge?.catch(() => {});
    const pill = PILLS[options.scenario];
    const first = await drive(actions, out).catch(async (caught: unknown) => {
      turnEnded.abort();
      if (!pill) throw caught;
      const cli = badge ? ` (CLI: ${await badge.then(result => `set ${JSON.stringify(result)}`, failure => String(failure))})` : "";
      throw new Error(`${pillId(pill.key)} was not drawn in the real composer${cli}: ${caught}`);
    }).finally(() => turnEnded.abort());
    if (badge) {
      const result = await badge;
      report.assertions.push({ name: "the real minicode-cli sets the badge during the held turn and the open composer draws it without reopening the session", passed: true, id: pillId(BADGE.key), result });
    }
    if (pill) {
      if (first.attributes?.["module:plugins"]?.[pill.key] !== pill.text) throw new Error(`${pillId(pill.key)}: the UI session lacks ${pill.key}=${pill.text}: ${JSON.stringify(first.attributes ?? {})}`);
      if (options.scenario === "plugin-badge") report.assertions.push({ name: "an enabled plugin's command prints the pill text and the real composer draws it", passed: true, id: pillId(pill.key), text: pill.text });
    }
    if (contributes) {
      const steps: unknown[] = await readJson(actions);
      const drawn = async (step: number) => (await readJson(join(out, `step-${step}-locators.json`))).map((located: any) => located.id);
      const [before, after] = [await drawn(1), await drawn(steps.length)];
      const early = before.filter((id: string | null) => id !== null && (CONTRIBUTIONS.buttons as readonly string[]).includes(id));
      const missing = CONTRIBUTIONS.buttons.filter(id => !after.includes(id));
      if (early.length || missing.length) throw new Error(`plugin buttons: drawn before enabling ${JSON.stringify(early)}; missing after enabling ${JSON.stringify(missing)}`);
      report.assertions.push({ name: "both rows draw the plugin's buttons only after the review sheet's Enable", passed: true, ids: CONTRIBUTIONS.buttons });
      const { values } = await daemon.api("settings.get", { keys: ["plugins.enabled", "plugins.settings"] });
      const stored = Object.fromEntries(values.map((change: any) => [change.key, change.value]));
      const wanted = { "plugins.enabled": await Promise.all(CONTRIBUTIONS.plugins.map(digestOf)), "plugins.settings": CONTRIBUTIONS.settings };
      if (!isDeepStrictEqual(stored, wanted)) throw new Error(`the daemon stored ${JSON.stringify(stored)}; the UI chose ${JSON.stringify(wanted)}`);
      report.assertions.push({ name: "the plugin page's settings and the reviewed digests reach the daemon, and the badge command prints those settings", passed: true, stored, text: CONTRIBUTIONS.text });
    }
    const expected = options.scenario === "chat" || options.scenario === "home" ? ["Hello from the replay fixture.", "Second reply from the replay fixture."]
      : options.scenario === "approval-allow" ? ["Two entries."] : options.scenario === "badge" ? ["Badge shown."] : options.scenario === "plugin-badge" ? ["Plugin badge shown."] : contributes ? ["Configured badge shown."] : options.scenario === "approval-deny" ? ["Tool denied by the user."] : options.scenario === "approval-stop" ? [] : ["Hello from the replay fixture."];
    if (options.scenario !== "sessions" && JSON.stringify(texts(first, "assistant")) !== JSON.stringify(expected)) throw new Error(`UI assistant text mismatch: ${JSON.stringify(texts(first, "assistant"))}`);
    const prompts = options.scenario === "chat" || options.scenario === "home" ? ["Say hello", "Say hello again"] : options.scenario.startsWith("approval-") ? ["List the files"] : options.scenario === "badge" ? [BADGE_PROMPT] : options.scenario === "plugin-badge" ? [PLUGIN.prompt] : contributes ? [CONTRIBUTIONS.prompt] : ["First replay session"];
    if (options.scenario !== "sessions") {
      if (JSON.stringify(texts(first, "user")) !== JSON.stringify(prompts)) throw new Error(`real composer prompt mismatch: ${JSON.stringify(texts(first, "user"))}`);
      report.assertions.push({ name: "real composer sends the scripted prompts and observes exact replies", passed: true, texts: expected, prompts });
    }
    const decisions = (value: any) => (value?.session.blocks ?? []).flatMap((block: any) => block.role === "tool" && block.approval ? [block.approval.decided ?? null] : block.role === "approval" ? [block.decided ?? null] : []);
    if (options.scenario.startsWith("approval-")) {
      const wanted = options.scenario === "approval-allow" ? "allow" : options.scenario === "approval-deny" ? "deny" : "cancelled";
      if (first.status !== "idle" || JSON.stringify(decisions(first)) !== JSON.stringify([wanted])) throw new Error(`approval outcome mismatch: ${first.status}, ${JSON.stringify(decisions(first))}; wanted ${wanted}`);
      report.assertions.push({ name: "pending request resolves through the real UI and the turn becomes idle", passed: true, decision: wanted });
    }
    if (options.scenario !== "sessions") {
      const persisted: any = await daemon.firstItem("session", { sessionId: first.session.id }, { app: selected.app });
      await writeFile(join(out, "persisted-session.json"), JSON.stringify(persisted, null, 2));
      if (JSON.stringify(texts(persisted.data.value, "assistant")) !== JSON.stringify(expected)) throw new Error("daemon persistence mismatch");
      if (pill && persisted.data.value.attributes?.["module:plugins"]?.[pill.key] !== pill.text) throw new Error(`${pillId(pill.key)}: the daemon's session lacks ${pill.key}=${pill.text}`);
    }
    const { data: list }: any = await daemon.firstItem("sessions.list", { projectId: home?.projectId ?? added.id }, { app: selected.app });
    if (!Array.isArray(list) || (options.scenario !== "sessions" && !list.some(row => row.id === first.session.id))) throw new Error("persisted session absent from project index");
    let archived: string | undefined;
    if (options.scenario === "sessions") {
      const receipts = await readJson(join(out, "driver-actions.json"));
      const rows = await readJson(join(out, "rows.json"));
      const summary = rows.find((row: any) => row.title.endsWith("Second replay session") && row.archived);
      archived = summary?.id;
      const all = receipts.at(-1)?.allRows;
      if (!archived || all.length !== 2 || !all.some((row: any) => row.title.endsWith("First replay session"))
        || list.length !== 2 || !list.some(row => row.id === archived && row.archived)
        || !receipts.some((step: any) => step.rows.length === 1 && step.rows[0].id === archived && !step.rows[0].archived)
        || !receipts.some((step: any) => step.allRows.some((row: any) => row.id === archived && row.archived) && !step.rows.some((row: any) => row.id === archived))) throw new Error("session creation/filter/archive UI receipts are incomplete");
      report.assertions.push({ name: "two UI-created sessions, archive absence and Archived reappearance", passed: true, archivedSessionId: archived });
    }
    if (selected.app === "minibot") {
      if (first.session.id !== home!.sessionId) throw new Error("UI opened a different home session");
      try {
        const { data }: any = await daemon.firstItem("sessions.list", { projectId: home!.projectId }, { app: "minicode" });
        if (!Array.isArray(data) || data.some(row => row.id === home!.sessionId)) throw new Error("Minicode can see MiniBot's home");
      } catch (error) { if (!/not_found|forbidden/.test(String(error))) throw error; }
      report.assertions.push({ name: "Minicode-scoped query cannot see the MiniBot home", passed: true });
    }
    const relaunch = join(out, "relaunch");
    await mkdir(relaunch, { recursive: true });
    const reopen = join(out, "relaunch-actions.json");
    await writeFile(reopen, JSON.stringify([{ wait_label: selected.app === "minicode" ? "Ask, build," : "Message Mini" }, ...(pill ? [{ wait_id: pillId(pill.key) }] : []), ...(contributes ? CONTRIBUTIONS.buttons.map(id => ({ wait_id: id })) : [])]));
    const second = await drive(reopen, relaunch);
    if (options.scenario !== "sessions" && (second?.session.id !== first.session.id || JSON.stringify(texts(second, "assistant")) !== JSON.stringify(expected))) throw new Error("fresh app instance did not restore the persisted session and second reply");
    if (options.scenario === "sessions" && !(await readJson(join(relaunch, "rows.json"))).some((row: any) => row.id === archived && row.archived)) throw new Error("Archived results did not survive app relaunch");
    if (options.scenario.startsWith("approval-") && JSON.stringify(decisions(second)) !== JSON.stringify(decisions(first))) throw new Error("approval decision did not survive relaunch");
    report.assertions.push({ name: options.scenario === "sessions" ? "fresh app instance restores Archived results" : "fresh app instance restores the same session, replies and decisions", passed: true, sessionId: archived ?? first.session.id });
    report.finalArtifacts = { available: true, png: join(relaunch, "capture.png"), locators: join(relaunch, "locators.json") };
    report.states.push("collecting");
    await endWindows(); endWindows = undefined;
    if (!windows.polls || windows.seen.length) throw new Error(`on-screen windows detected: ${JSON.stringify(windows)}`);
    report.status = "passed";
  } catch (caught) { error = caught; report.error = String(caught); }
  finally {
    for (const cleanup of [endWindows, daemon ? () => daemon!.dispose() : undefined]) {
      try { await cleanup?.(); }
      catch (caught) { error ??= caught; report.error = String(caught); report.status = "failed"; }
    }
    try { report.cleanup = await owner.dispose(); } catch (caught) { error ??= caught; report.error = String(caught); report.status = "failed"; }
    report.windowProbe = windows;
    report.logs = {};
    for (const name of ["daemon", "host", "fake", "driver"]) {
      const path = join(out, `${name}.log`);
      report.logs[name] = { path, available: await access(path).then(() => true, () => false) };
    }
    report.states.push("disposed");
    report.finishedAt = new Date().toISOString();
    await writeFile(join(out, "report.json"), JSON.stringify(report, null, 2));
    await mkdir(dirname(LAST_REPORT), { recursive: true });
    await writeFile(LAST_REPORT, JSON.stringify({ out }));
    await rm(lock, { force: true });
  }
  if (error) throw error;
  return report;
}

async function main() {
  const { positionals, values } = parseArgs({ allowPositionals: true, options: { app: { type: "string", default: "minicode" }, scenario: { type: "string", default: "chat" }, out: { type: "string" }, actions: { type: "string" } } });
  const operation = positionals[0] ?? "replay";
  if (positionals.length > 1) throw new Error("give one operation");
  if (operation === "doctor") {
    const installedLock = await readFile(join(FRONTEND, "node_modules/.pnpm/lock.yaml"), "utf8");
    if (installedLock !== await readFile(join(FRONTEND, "pnpm-lock.yaml"), "utf8")) throw new Error("dependencies are stale; run pnpm install --frozen-lockfile");
    await access(join(WIRE_TARGET, "debug/minicode-host"));
    const driver = await readJson(DRIVER_RECEIPT);
    const lastOut = values.out ?? (await readJson(LAST_REPORT)).out;
    const report = await readJson(join(lastOut, "report.json"));
    await access(driver[report.app]);
    console.log(JSON.stringify({ dependencies: "present", driver: driver[report.app], lastReport: report.status, out: lastOut }));
    if (report.status !== "passed" || !report.cleanup?.complete) throw new Error(`last replay failed or cleanup incomplete: ${lastOut}/report.json`);
    return;
  }
  if (operation === "build") {
    const owner = processPort();
    try {
      const { buildBackend } = await import("../../packages/host/wire/daemon.ts");
      await buildBackend(WIRE_TARGET, {}, owner.port);
      for (const app of ["minicode", "minibot"] as const) console.log(await build(owner.port, app));
    } finally { await owner.dispose(); }
    return;
  }
  if (operation !== "replay" || !values.out) throw new Error("usage: run.mts [replay|build|doctor] --app minicode --scenario chat --out /absolute/path [--actions /absolute/file]");
  const report = await replay({ app: values.app!, scenario: values.scenario!, out: values.out, actions: values.actions });
  console.log(`replay: ${report.status}; ${join(values.out, "report.json")}`);
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  await main().catch(error => { console.error(String(error)); process.exitCode = 1; });
}
