import { FIXTURE } from "./fixtures";
it("keeps usage stats without a runs-out prediction", () => {
  expect(FIXTURE.stage.usage.stats).toEqual([["Heaviest day", "Tue · 21%"], ["Codex", "22%"]]);
});

it("keeps the mock thread order, memory and routine flags", () => {
  expect(FIXTURE.thread.map((i) => i.kind)).toEqual([
    "note",
    "day",
    "card",
    "bot",
    "day",
    "card",
    "user",
    "bot",
    "card",
    "user",
    "task-card",
    "user",
    "trace",
    "bot",
    "file",
    "release",
  ]);
  expect(FIXTURE.thread[1]).toEqual({ kind: "day", text: "Yesterday" });
  expect(FIXTURE.thread[2]).toEqual({ kind: "card", card: "flights" });
  expect(FIXTURE.thread[3]).toMatchObject({
    text: [{ text: expect.stringMatching(/^SAS at €148/) }],
  });
  expect(FIXTURE.thread[4]).toEqual({ kind: "day", text: "Today" });
  expect(FIXTURE.memory.groups.flatMap((g) => g.items)).toHaveLength(7);
  expect(FIXTURE.routines.map((r) => r.on)).toEqual([true, true, false]);
});
