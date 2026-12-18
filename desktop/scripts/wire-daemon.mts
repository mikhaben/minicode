import { access, mkdir, readFile, writeFile } from "node:fs/promises";
import { join, relative, resolve } from "node:path";
import { createInterface } from "node:readline";
import { BACKEND, command, disposeTestDaemons, startTestDaemon, waitForFile } from "../../packages/host/wire/daemon.ts";

const FIRST_RUN = process.argv.includes("--minibot-first-run");
const MINIBOT = FIRST_RUN || process.argv.includes("--minibot");
const GIT_PROJECT = process.argv.includes("--git-project");
const AGENT = { harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" } as const;
const STOP_HELD = "wire.minibot.running";
const BACKGROUND_HELD = "wire.minibot.background";
const FAKE_FIRST_EXEC_WAIT = 120_000;

const say = (line: string) => console.log(`wire-daemon ${line}`);
const requests = createInterface({ input: process.stdin });
let serving = false;
requests.once("close", () => {
  if (serving) return;
  process.stderr.write("wire-daemon: stdin closed before the daemon was ready, so the driver stops\n");
  void disposeTestDaemons().finally(() => process.exit(1));
});
const daemon = await startTestDaemon();
const root = daemon.env.MINICODE_TEST_ROOT;
const pauses = join(root, "pause");
const app = MINIBOT ? { app: "minibot" } : {};
const project = join(root, "project");
await mkdir(project, { recursive: true });
const git = (...args: string[]) => command("/usr/bin/git", ["-C", project, "-c", "user.name=Wire", "-c", "user.email=wire@example.invalid", ...args], root, daemon.env);

async function gitProject(): Promise<string> {
  await mkdir(join(project, "src"), { recursive: true });
  await writeFile(join(project, "src/hello.ts"), "export const hello = 1;\n");
  await git("init", "--quiet");
  await git("add", "src/hello.ts");
  await git("commit", "--quiet", "-m", "hello");
  return ` head=${(await git("rev-parse", "HEAD")).trim()}`;
}

async function scenario(path: string): Promise<string[]> {
  const text = await readFile(join(BACKEND, "server/tests/scenarios", path), "utf8");
  return text.trimEnd().split("\n");
}

function fromUserTurn(lines: string[]): string[] {
  const user = lines.findIndex(line => line.includes('"expect_stdin"') && line.includes('"type": "user"'));
  if (user < 0) throw new Error("the scenario has no user turn");
  return lines.slice(user);
}

function heldWhileRunning(lines: string[]): string[] {
  const running = lines.findIndex(line => line.includes("session_state_changed") && line.includes("running"));
  if (running < 0) throw new Error("the scenario has no running state to hold the turn at");
  return [...lines.slice(0, running + 1), JSON.stringify({ pause: STOP_HELD }), ...lines.slice(running + 1)];
}

async function exists(path: string) {
  return access(path).then(() => true, () => false);
}

async function minibotHome(): Promise<string> {
  await daemon.stop();
  daemon.env.MINICODE_TEST_PAUSE = `${daemon.env.MINICODE_TEST_PAUSE},${STOP_HELD}`;
  const turn = await scenario("flow/turn.jsonl"), approval = await scenario("flow/approval.jsonl");
  const processes = [turn, [...turn, ...fromUserTurn(approval), ...heldWhileRunning(fromUserTurn(turn))]];
  for (const [index, lines] of processes.entries()) {
    await writeFile(join(daemon.env.MINICODE_FAKE_SCENARIO_CLAUDE, `${index + 1}.jsonl`), lines.join("\n") + "\n");
  }
  await daemon.start();
  const home = await daemon.api("minibot.home.ensure", AGENT, app);
  await daemon.api("minibot.profile.update", { name: "Mini", onboarded: true }, app);
  return ` home=${String(home.sessionId)}`;
}

function heldWithBackgroundWork(lines: string[]): string[] {
  const notified = lines.findIndex(line => line.includes('"task_notification"'));
  if (notified < 0) throw new Error("the scenario has no background task notification to hold before");
  const session = JSON.parse(lines[notified]).emit.session_id;
  const idle = { emit: { type: "system", subtype: "session_state_changed", session_id: session, state: "idle" } };
  return [...lines.slice(0, notified), JSON.stringify(idle), JSON.stringify({ pause: BACKGROUND_HELD }), ...lines.slice(notified)];
}

async function minibotFirstRun(): Promise<string> {
  await daemon.stop();
  daemon.env.MINICODE_TEST_PAUSE = `${daemon.env.MINICODE_TEST_PAUSE},${BACKGROUND_HELD}`;
  const background = await scenario("claude/24-background-work.jsonl");
  await writeFile(join(daemon.env.MINICODE_FAKE_SCENARIO_CLAUDE, "1.jsonl"), heldWithBackgroundWork(background).join("\n") + "\n");
  await daemon.start();
  return " home=none";
}

async function waitOutTheFakesFirstExecCheck() {
  await command(join(root, "harness-bin", "claude"), ["--version"], root, daemon.env, FAKE_FIRST_EXEC_WAIT);
}

const home = FIRST_RUN ? await minibotFirstRun() : MINIBOT ? await minibotHome() : "";
const head = GIT_PROJECT ? await gitProject() : "";
await waitOutTheFakesFirstExecCheck();
serving = true;
say(`ready url=ws://127.0.0.1:${daemon.port}/ws port=${daemon.port} project=${project}${home}${head}`);

const answers: Record<string, (argument: string) => Promise<string>> = {
  async ticket() {
    const ticket = (await daemon.api("auth.ticket", {}, app)).ticket;
    if (typeof ticket !== "string" || !ticket) throw new Error("auth.ticket gave no ticket");
    return ticket;
  },
  async stop() { await daemon.stop(); return "stopped"; },
  async start() { await daemon.start(); return String(daemon.port); },
  async arm(point) {
    await daemon.stop();
    daemon.env.MINICODE_TEST_PAUSE = `${daemon.env.MINICODE_TEST_PAUSE},${point}`;
    await daemon.start();
    return "armed";
  },
  async reached(point) {
    await waitForFile(root, `pause/${point}.reached`, async () => (await exists(join(pauses, `${point}.reached`))) || undefined);
    return "reached";
  },
  async release(point) { await writeFile(join(pauses, `${point}.release`), ""); return "released"; },
  async file(path) {
    const inside = relative(project, resolve(project, path));
    if (!path || inside.startsWith("..")) throw new Error(`file ${path} is outside the project ${project}`);
    return (await readFile(join(project, inside))).toString("hex");
  },
  async routines() { return JSON.stringify(await daemon.firstItem("automations", {}, { app: "minibot" })); },
};

for await (const line of requests) {
  const [name, argument = ""] = line.trim().split(" ");
  const answer = answers[name];
  try {
    if (!answer) throw new Error(`unknown request ${name}; known: ${Object.keys(answers).join(", ")}`);
    say(`ok ${await answer(argument)}`);
  } catch (error) {
    say(`error ${String((error as Error).message ?? error).split("\n")[0]}`);
  }
}
await disposeTestDaemons();
say("disposed");
