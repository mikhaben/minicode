import { afterEach, expect, it } from "vitest";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { command, startTestDaemon } from "../../packages/host/wire/daemon.ts";
import { CONTRIBUTIONS, executableFromCargo, heldTurnGrant, PILLS, pillId, pollUntil, prepareScenarios, processPort, replay, scenarioFor } from "./run.mts";
import { groupAlive } from "../scripts/process-group.mjs";

const roots: string[] = [];
const owners: ReturnType<typeof processPort>[] = [];
afterEach(async () => {
  for (const owner of owners.splice(0)) await owner.dispose();
  for (const root of roots.splice(0)) await rm(root, { recursive: true, force: true });
});
async function scratch() {
  const root = await mkdtemp(join(tmpdir(), "replay-unit-")); roots.push(root); return root;
}
function owner() { const owned = processPort(); owners.push(owned); return owned; }

it("stages each app's actual conversation at process 1 without a synthetic startup fixture", async () => {
  for (const [app, cases] of [
    ["minicode", ["chat", "sessions", "badge", "plugin-badge", "plugin-contributions", "approval-allow", "approval-deny", "approval-stop"]],
    ["minibot", ["home", "approval-allow", "approval-deny", "approval-stop"]],
  ] as const) {
    for (const scenario of cases) {
      const root = await scratch();
      const directory = await prepareScenarios(app, scenario, root);
      const expected = await readFile(join(scenarioFor(app, scenario).directory, "default.jsonl"), "utf8");
      expect(await readFile(join(directory, "1.jsonl"), "utf8")).toBe(expected);
      if (scenario === "sessions") expect(await readFile(join(directory, "2.jsonl"), "utf8")).toBe(expected);
      else await expect(readFile(join(directory, "2.jsonl"), "utf8")).rejects.toMatchObject({ code: "ENOENT" });
    }
  }
});

it("discovers the real test executable rather than guessing a hashed binary", () => {
  const stdout = [
    { reason: "compiler-artifact", profile: { test: false }, target: { name: "replay_capture", kind: ["test"] }, executable: "/wrong" },
    { reason: "compiler-artifact", profile: { test: true }, target: { name: "replay_capture", kind: ["test"] }, executable: "/actual" },
    { reason: "compiler-artifact", profile: { test: true }, target: { name: "minibot-native", kind: ["bin"] }, executable: "/minibot-test" },
  ].map(message => JSON.stringify(message)).join("\n");
  expect(executableFromCargo(stdout)).toBe("/actual");
  expect(executableFromCargo(stdout, "minibot")).toBe("/minibot-test");
  expect(() => executableFromCargo("")).toThrow("no replay_capture");
});

it("rejects cross-app and empty cases rather than passing an empty selection", () => {
  for (const [app, scenario] of [["minicode", "home"], ["minibot", "chat"], ["minibot", "sessions"], ["minibot", "badge"], ["minibot", "plugin-badge"], ["minibot", "plugin-contributions"], ["unknown", "approval-allow"], ["minicode", ""]]) {
    expect(() => scenarioFor(app, scenario)).toThrow(`unsupported app/scenario ${app}/${scenario}`);
  }
});

it("takes the CLI grant only from the session process the held prompt was handed to", () => {
  const line = (record: object) => JSON.stringify(record) + "\n";
  const endpoint = "/tmp/mcw-unit/data/server/host.sock";
  const catalog = line({ pid: 1, args: [], env: { MINICODE_CLI_ENDPOINT: endpoint, MINICODE_CLI_TOKEN: "grant-of-catalog" }, catalog: true }) + line({ pid: 1, stdin: "Show the badge" });
  const other = line({ pid: 2, args: [], env: { MINICODE_CLI_ENDPOINT: endpoint, MINICODE_CLI_TOKEN: "grant-of-other" } });
  const started = line({ pid: 3, args: [], env: { MINICODE_CLI_ENDPOINT: endpoint, MINICODE_CLI_TOKEN: "grant-of-held" } });
  const handed = line({ pid: 3, stdin: JSON.stringify({ type: "user", message: { role: "user", content: [{ type: "text", text: "Show the badge" }] } }) });
  expect(heldTurnGrant(catalog + other + started, "Show the badge")).toBeUndefined();
  expect(heldTurnGrant(catalog + other + started + handed.slice(0, 20), "Show the badge")).toBeUndefined();
  expect(heldTurnGrant(catalog + other + started + handed, "Show the badge")).toEqual({ endpoint, token: "grant-of-held" });
});

it("the seeded plugin's command prints the pill the case waits for", async () => {
  const folder = join(scenarioFor("minicode", "plugin-badge").directory, "replay");
  const manifest = JSON.parse(await readFile(join(folder, "minicode-plugin.json"), "utf8"));
  expect(manifest.schemaVersion).toBe(1);
  expect(manifest.id).toBe("replay");
  expect(manifest.badges).toHaveLength(1);
  const [badge] = manifest.badges;
  const key = `${manifest.id}.${badge.key}`;
  const current = owner();
  const printed = current.port.launch(badge.command[0], badge.command.slice(1), folder, { PATH: "/usr/bin:/bin" }, 10_000);
  const exit = await printed.exited;
  await printed.stop();
  expect(exit.code).toBe(0);
  expect(PILLS["plugin-badge"]).toEqual({ key, text: printed.output().stdout.split("\n")[0], prompt: expect.any(String), id: manifest.id });
  const actions = JSON.parse(await readFile(scenarioFor("minicode", "plugin-badge").actions, "utf8"));
  expect(actions.at(-1)).toEqual({ wait_id: pillId(key) });
});

it("the configured plugin's command prints the pill its settings choose and the case presses buttons its manifest places", async () => {
  const { directory, actions } = scenarioFor("minicode", "plugin-contributions");
  const read = async (id: string) => JSON.parse(await readFile(join(directory, id, "minicode-plugin.json"), "utf8"));
  const [badge, buttons] = await Promise.all(CONTRIBUTIONS.plugins.map(read));
  expect([badge.id, buttons.id]).toEqual(CONTRIBUTIONS.plugins);
  expect(`${badge.id}.${badge.badges[0].key}`).toBe(CONTRIBUTIONS.key);
  const chosen = CONTRIBUTIONS.settings["replay-badge"];
  expect(badge.settings.map((setting: { id: string }) => setting.id).sort()).toEqual(Object.keys(chosen).sort());
  expect(badge.settings.filter((setting: { id: keyof typeof chosen; default: unknown }) => setting.default === chosen[setting.id])).toEqual([]);
  const turn = JSON.stringify({ event: "turn_started", badge: { key: "status" }, settings: chosen });
  const current = owner();
  const printed = current.port.launch("/bin/sh", ["-c", 'printf "%s\\n" "$1" | "$2"', "sh", turn, badge.badges[0].command[0]], join(directory, badge.id), { PATH: "/usr/bin:/bin" }, 10_000);
  const exit = await printed.exited;
  await printed.stop();
  expect(exit.code).toBe(0);
  expect(printed.output().stdout).toBe(`${CONTRIBUTIONS.text}\n`);
  const placed = [["toolbar", "session.toolbar"], ["composer", "composer.actions"]].flatMap(([row, slot]) =>
    buttons.contributes[slot!].map((command: string) => `${row}-plugin-${buttons.id}.${command}`));
  expect(placed).toEqual(CONTRIBUTIONS.buttons);
  const steps: { wait_id?: string; click_id?: string }[] = JSON.parse(await readFile(actions, "utf8"));
  expect(CONTRIBUTIONS.buttons.filter(id => !steps.some(step => step.wait_id === id || step.click_id === id))).toEqual([]);
  expect(steps.at(-1)).toEqual({ wait_id: pillId(CONTRIBUTIONS.key) });
});

it("a grant wait that the driver's end interrupts names what never happened", async () => {
  const ended = new AbortController();
  const waiting = pollUntil(async () => undefined, ended.signal, 60_000, "the fake harness logging the held turn's CLI grant (fake.log)");
  ended.abort();
  await expect(waiting).rejects.toThrow("the driver ended before the fake harness logging the held turn's CLI grant (fake.log)");
});

it("rejects unsupported and missing scenarios before starting a renderer and reconciles cleanup", async () => {
  const out = await scratch();
  await expect(replay({ app: "minicode", scenario: "missing", out })).rejects.toThrow("unsupported app/scenario");
  const report = JSON.parse(await readFile(join(out, "report.json"), "utf8"));
  expect(report.status).toBe("failed");
  expect(report.states).toEqual(["prepare", "disposed"]);
  expect(report.cleanup).toEqual({ complete: true, remaining: [] });
  expect(report.finalArtifacts).toEqual({ available: false, reason: "renderer not started" });
});

it("rejects concurrent ownership of an output directory without changing its owner", async () => {
  const out = await scratch();
  await writeFile(join(out, ".running"), "synthetic owner");
  await expect(replay({ app: "minicode", scenario: "chat", out })).rejects.toThrow("EEXIST");
  expect(await readFile(join(out, ".running"), "utf8")).toBe("synthetic owner");
});

it("CLI failure keeps the real exit diagnostic and reaps its process group", async () => {
  const current = owner();
  await expect(command(process.execPath, ["-e", "process.stderr.write('fake exited before reply'); process.exit(9)"], await scratch(), process.env, 10_000, current.port)).rejects.toThrow(/exited 9[\s\S]*fake exited before reply/);
  expect(current.groups.every(group => !groupAlive(group))).toBe(true);
});

it("a real fake-harness exit before reply fails the turn and disposes every owned child", async () => {
  const root = await scratch();
  const scenarios = join(root, "scenarios");
  const { mkdir } = await import("node:fs/promises");
  await mkdir(scenarios);
  const fixture = (await readFile(new URL("./scenarios/chat/default.jsonl", import.meta.url), "utf8")).split("\n").slice(0, 3);
  await writeFile(join(scenarios, "default.jsonl"), [...fixture, JSON.stringify({ exit: 9 })].join("\n") + "\n");
  const current = owner();
  const evidence = await scratch();
  const daemon = await startTestDaemon({ scenarioDirectory: scenarios, evidenceDir: evidence, lifetimeMs: 180_000, processes: current.port });
  try {
    const project = await daemon.api("projects.add", { cwd: root });
    const created = await daemon.api("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised", initialMessage: { text: "No scripted reply" } });
    await expect.poll(async () => {
      const snapshot: any = await daemon.firstItem("session", { sessionId: created.sessionId });
      return snapshot.data.value.session.blocks.some((block: any) => block.role === "user" && block.turn?.state === "failed");
    }, { timeout: 15_000, interval: 20 }).toBe(true);
  } finally { await daemon.dispose(); }
  expect(current.groups.every(group => !groupAlive(group))).toBe(true);
  expect(await readFile(join(evidence, "fake.log"), "utf8")).toContain("No scripted reply");
}, 650_000);

it("a daemon exit before readiness preserves evidence and reaps the owned command", async () => {
  const current = owner();
  const evidence = await scratch();
  const synthetic: ReturnType<import("../../packages/host/wire/daemon.ts").ProcessPort["launch"]> = {
    child: undefined as unknown as import("node:child_process").ChildProcess,
    exited: Promise.resolve({ code: 0, signal: null }),
    output: () => ({ stdout: "", stderr: "" }),
    stop: async () => {},
  };
  const processes: import("../../packages/host/wire/daemon.ts").ProcessPort = {
    launch(program, args, cwd, env, milliseconds) {
      if (program === "cargo" || args.includes("--version")) return synthetic;
      return args.at(-1) === "serve"
        ? current.port.launch(process.execPath, ["-e", "process.stderr.write('controlled readiness failure'); process.exit(7)"], cwd, env, milliseconds)
        : current.port.launch(program, args, cwd, env, milliseconds);
    },
  };
  await expect(startTestDaemon({ processes, evidenceDir: evidence })).rejects.toThrow(/Daemon exited 7 before readiness[\s\S]*controlled readiness failure/);
  expect(current.groups.every(group => !groupAlive(group))).toBe(true);
  expect(await readFile(join(evidence, "daemon.log"), "utf8")).toContain("controlled readiness failure");
}, 15_000);

it("an action deadline ends a CLI's descendant as well as the direct child", async () => {
  const current = owner();
  const root = await scratch();
  const result = current.port.launch("/bin/sh", ["-c", "sleep 120 & wait"], root, process.env, 100);
  const exit = await result.exited;
  await result.stop();
  expect(exit.code).toBe(124);
  expect(result.output().stderr).toContain("budget 100 ms");
  expect(current.groups.every(group => !groupAlive(group))).toBe(true);
}, 15_000);

it("a killed runner reaps a descendant inside an in-flight CLI/build invocation", async () => {
  const root = await scratch();
  const script = join(root, "parent.mts");
  const receipt = join(root, "group.json");
  const runner = new URL("./run.mts", import.meta.url).href;
  await writeFile(script, `import { processPort } from ${JSON.stringify(runner)};
import { writeFile } from 'node:fs/promises';
const owner = processPort();
const child = owner.port.launch('/bin/sh', ['-c', 'sleep 120 & wait'], ${JSON.stringify(root)}, process.env, 10000);
await writeFile(${JSON.stringify(receipt)}, JSON.stringify(owner.groups));
process.kill(process.pid, 'SIGKILL');
`);
  const current = owner();
  const parent = current.port.launch(process.execPath, ["--import", "tsx", script], join(import.meta.dirname), process.env, 10_000);
  await parent.exited;
  await parent.stop();
  const groups = JSON.parse(await readFile(receipt, "utf8")) as number[];
  await expect.poll(() => groups.every(group => !groupAlive(group)), { timeout: 10_000, interval: 20 }).toBe(true);
  expect(groups.length).toBe(1);
  expect(groups.every(group => !groupAlive(group))).toBe(true);
}, 15_000);
