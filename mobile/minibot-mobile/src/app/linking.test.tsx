import { act } from "@testing-library/react-native";
import { Linking } from "react-native";
import { createMockMinibot } from "@minicode/minibot/demo";
import { stateFromPath } from "./linking";
import { home } from "../testing/home";
import { parseScenario } from "../demo/source";
test("D22 cold links include their ancestor screens and invalid destinations fall back Home", () => {
  const source = createMockMinibot({ scenario: "needs-you" });
  expect(
    stateFromPath("task/notary", source).routes.map((r) => r.name),
  ).toEqual(["Home", "Task"]);
  expect(
    stateFromPath("cards/flights", source).routes.map((r) => r.name),
  ).toEqual(["Home", "Cards"]);
  expect(
    stateFromPath("settings/approvals", source).routes.map((r) => r.name),
  ).toEqual(["Home", "Settings", "SettingsPage"]);
  expect(
    stateFromPath("routine/morning-brief", source).routes.map((r) => r.name),
  ).toEqual(["Home", "Settings", "SettingsPage", "Routine"]);
  expect(
    stateFromPath("task/missing", source).routes.map((r) => r.name),
  ).toEqual(["Home"]);
  expect(
    stateFromPath("task/hotels", source).routes.map((r) => r.name),
  ).toEqual(["Home"]);
  expect(
    stateFromPath("settings/nope", source).routes.map((r) => r.name),
  ).toEqual(["Home"]);
  source.dispose();
});
test("an unknown scenario names its invalid value and every supported value", () => {
  expect(() => parseScenario("nope")).toThrow(
    'minibot scenario: unknown "nope", expected one of long-values, populated, empty, loading, error, permission-denied, needs-you, working, caught-up, connecting, first-run, offline',
  );
});
test("D20 dev links dispose the previous source and mount a fresh scenario", async () => {
  const spy = jest.spyOn(Linking, "addEventListener");
  const ui = await home();
  const dispose = jest.spyOn(ui.source, "dispose");
  await act(async () => {
    for (const [event, callback] of spy.mock.calls)
      if (event === "url")
        callback({ url: "minibot://dev?scenario=first-run" });
  });
  expect(dispose).toHaveBeenCalledTimes(1);
  expect(
    ui.getByText("Hi Alex. What should I take off your plate?"),
  ).toBeTruthy();
  expect(ui.queryByText("Rerun the macOS release?")).toBeNull();
  spy.mockRestore();
});
