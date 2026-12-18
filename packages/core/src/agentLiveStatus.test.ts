import { expect, it } from "vitest";
import { agentLiveStatus, workStatus } from "./index";

it("uses a followed child's real activity instead of the starting fallback", () => {
  const row = { status: "running" as const };
  expect(agentLiveStatus(row).work.label).toBe("Thinking…");
  const turn = workStatus([{ id: "read", type: "call", call: { title: "Read", kind: "read" } }], { live: true });
  expect(agentLiveStatus(row, { turn }).work).toEqual(turn);
});

it("keeps waiting authoritative over a followed running turn", () => {
  const view = agentLiveStatus({ status: "running", needsInput: true }, { turn: workStatus([], { live: true }) });
  expect(view).toMatchObject({ state: { kind: "waiting" }, work: { label: "Waiting for approval…", live: false, wave: false } });
});

it("uses titled background work when present and row counts until it arrives", () => {
  expect(agentLiveStatus({ backgroundTasks: 1 }).work.label).toBe("Background command…");
  expect(agentLiveStatus({ backgroundTasks: 1 }, { background: { tasks: ["pnpm dev"] } }).work.label).toBe("Background command · pnpm dev…");
});

it("does not collapse done, stopped, failed or sending into the same outcome", () => {
  expect(["settled", "stopped", "failed"].map(state => agentLiveStatus({ latestTurn: { runId: "r", state: state as "settled" | "stopped" | "failed" } }).work.label)).toEqual(["Done", "Stopped", "Failed"]);
  expect(agentLiveStatus({ sending: true })).toMatchObject({ state: { kind: "sending" }, work: { label: "Sending…", wave: false } });
});
