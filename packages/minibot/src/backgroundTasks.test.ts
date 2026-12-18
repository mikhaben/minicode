import type { Block, HostSession, NativeAgent } from "@minicode/protocol";
import { turnsOfSession } from "@minicode/core";
import { backgroundCommandRows, backgroundOutput, turnActivity, sessionAgentStatus } from "./index";

const command = (id: string, extra: object = {}): Block => ({ id, role: "tool", kind: "execute", title: "cat /synthetic/out.json", background: true, status: "in_progress", ...extra });
const value = (blocks: Block[]): HostSession => ({ projectId: "p", revision: 1, createdAt: 0, updatedAt: 0, status: "idle", session: { id: "s", title: "Mini", cwd: "/synthetic", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", blocks } });
const ask = { id: "u", role: "user" as const, text: "Go", turn: { runId: "r", state: "settled" as const } };

test("equal command titles keep distinct block IDs and never include native or classified agents", () => {
  const native: NativeAgent = { id: "n", name: "Native", profile: "read_only", availability: "addressable", sourceCallIds: ["native-call"] };
  const blocks = [command("one"), command("two"), command("helper", { kind: "agent" }), command("run", { agentRun: { name: "Helper", steps: [] } }), command("native", { callId: "native-call" })];
  expect(backgroundCommandRows(blocks, [native]).map(row => [row.id, row.state])).toEqual([["one", "pending"], ["two", "pending"]]);
});

test("selected equal-title output is block-addressed, raw and deduplicated without chat JSON filtering", () => {
  const raw = '  {"planted":"one"}\n';
  const home = value([command("one", { preview: { kind: "shell", path: "/synthetic/out.json", fileName: "out.json", output: raw }, detail: raw }), command("two", { detail: '{"planted":"two"}' })]);
  const output = backgroundOutput(home, "one")!;
  expect(output).toMatchObject({ id: "one", hasOutput: true, output: raw });
  expect(output.detail).toBe(`/synthetic/out.json\n\nout.json\n\ncat /synthetic/out.json\n\n${raw}`);
  expect(backgroundOutput(home, "two")!.detail).toContain('"two"');
  expect(output.detail).not.toContain('"two"');
});

test("missing selected block differs from present empty output, including input-only context", () => {
  const home = value([command("empty", { preview: { kind: "shell", path: "/synthetic/out.json", output: "" } })]);
  expect(backgroundOutput(home, "missing")).toBeUndefined();
  expect(backgroundOutput(home, "empty")).toMatchObject({ id: "empty", hasOutput: false });
});

test("marked history stays in its original turn after completion and a foreground wake without a duplicate batch", () => {
  const home = value([ask, { id: "a", role: "assistant", text: "Left it running." }, command("bg", { status: "completed" }),
    { id: "wake", role: "user", text: "Finished", wake: { reason: "background", summary: "The command finished" }, turn: { runId: "next", state: "running" } },
    { id: "answer", role: "assistant", text: "Checking the result", streaming: true }]);
  home.session.busy = true;
  const turns = turnsOfSession(home.session).filter(turn => turn.kind === "agent");
  const first = turnActivity(turns[0]);
  expect(first.entries.map(entry => entry.kind)).toEqual(["part", "background"]);
  expect(first.entries[1]).toMatchObject({ kind: "background", row: { id: "bg", state: "accepted" } });
  expect(turnActivity(turns[1]).entries.some(entry => entry.kind === "background")).toBe(false);
});

test("only the last idle turn owns title fallback and side-session background transitions keep the shared vocabulary", () => {
  const home = value([ask, { id: "a", role: "assistant", text: "First" }, { ...ask, id: "u2" }, { id: "b", role: "assistant", text: "Second" }]);
  home.session.backgroundTasks = ["notarytool wait"];
  const turns = turnsOfSession(home.session).filter(turn => turn.kind === "agent");
  expect(turnActivity(turns[0]).status.work.label).not.toContain("Background");
  expect(turnActivity(turns[1]).status.work.label).toBe("Background command · notarytool wait…");
  expect(sessionAgentStatus({ backgroundTasks: 1 }, home.session).tone).toBe("background");
  expect(sessionAgentStatus({ latestTurn: { runId: "r", state: "failed" } }, home.session).tone).toBe("failed");
});
