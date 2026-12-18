import { createMockMinibot } from "./mock";
import { manualScheduler } from "./testing";
import { settingsSummary, routineName, routineWhen } from "./summary";
test("settings summaries count live state rather than fixture constants", () => {
  const source = createMockMinibot({
    scenario: "needs-you",
    scheduler: manualScheduler(),
  });
  expect(settingsSummary(source.getState())).toEqual({
    memory: "7",
    routines: "2 on",
    connectors: "2 allowed",
    plugins: "3 on",
    chats: "3 archived",
    engine: "Opus 5.5 · High",
    machines: "2",
  });
  source.dispatch({ type: "memory-forget-all" });
  source.dispatch({ type: "delete-all-archived" });
  source.dispatch({
    type: "routine",
    id: "morning-brief",
    patch: { on: false },
  });
  source.dispatch({ type: "connector", id: "connector-0", allowed: false });
  source.dispatch({ type: "plugin", id: "plugin-1", on: false });
  source.dispatch({
    type: "engine",
    patch: { model: "Claude Sonnet 5.5", effort: "Low" },
  });
  source.dispatch({ type: "machine-remove", id: "air" });
  expect(settingsSummary(source.getState())).toEqual({
    memory: "0",
    routines: "1 on",
    connectors: "1 allowed",
    plugins: "2 on",
    chats: "0 archived",
    engine: "Sonnet 5.5 · Low",
    machines: "1",
  });
});
test.each([
  ["Hourly", "Every hour"],
  ["Daily", "Every day at 09:00"],
  ["Weekdays", "Weekdays at 09:00"],
  ["Weekly", "Mondays at 09:00"],
] as const)(
  "%s has the specified copy",
  (sched, copy) => {
    expect(routineWhen({ sched, day: "Monday", time: "09:00" })).toBe(copy);
  },
);
test("a blank routine name reads as New routine", () => {
  expect(routineName({ name: "  " })).toBe("New routine");
  expect(routineName({ name: "Morning brief" })).toBe("Morning brief");
});
