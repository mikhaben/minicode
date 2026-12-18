import { expect, test } from "vitest";
import { MACHINE_HISTORY, machineEventTitle, withMachineEvent, type MachineEvent } from "./machineHistory";

// Defect: a long-lived pairing grows its saved history without bound, or an event lands at the wrong end.
test("the newest event comes first and the oldest falls off past the limit", () => {
  let history: readonly MachineEvent[] = [];
  for (let at = 0; at < MACHINE_HISTORY + 3; at++) history = withMachineEvent(history, { event: "paired", at });
  expect(history).toHaveLength(MACHINE_HISTORY);
  expect(history[0]?.at).toBe(MACHINE_HISTORY + 2);
  expect(history.at(-1)?.at).toBe(3);
});
// Defect: a disconnect blames the wrong side.
test("a disconnect names who ended it", () => {
  expect(machineEventTitle({ event: "disconnected", actor: "this", at: 0 }, "Atlas", "this iPhone")).toBe("Disconnected by this iPhone");
  expect(machineEventTitle({ event: "disconnected", actor: "machine", at: 0 }, "Atlas", "this phone")).toBe("Disconnected by Atlas");
  expect(machineEventTitle({ event: "accessEnded", at: 0 }, "Atlas", "this iPhone")).toBe("Access ended");
  expect(machineEventTitle({ event: "paired", at: 0 }, "Atlas", "this iPhone")).toBe("Paired");
});
