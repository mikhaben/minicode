import { act, fireEvent, within } from "@testing-library/react-native";
import { NEW_ROUTINE_REQUEST } from "@minicode/minibot";
import { home } from "../testing/home";
test("C-MTEST-5 settings summaries are live source values", async () => {
  const ui = await home();
  await fireEvent.press(ui.getByLabelText("Settings"));
  for (const value of [
    "7",
    "2 on",
    "2 allowed",
    "3 on",
    "3 archived",
    "Opus 5.5 · High",
    "2",
  ])
    expect(ui.getByText(value)).toBeTruthy();
});
test("C-MTEST-5 forgetting everything asks with the count and updates root summary", async () => {
  const ui = await home();
  await fireEvent.press(ui.getByLabelText("Settings"));
  await fireEvent.press(ui.getByLabelText("Memory"));
  await fireEvent.press(ui.getByText("Forget everything"));
  expect(
    await ui.findByText(
      "Mini forgets all 7 things it remembers. Your chats stay.",
    ),
  ).toBeTruthy();
  await fireEvent.press(
    within(ui.getByTestId("sheet-actions")).getByRole("button", {
      name: "Forget everything",
    }),
  );
  expect(
    await ui.findByText(
      "Mini doesn't remember anything yet. It learns as you talk, or you can add things yourself.",
    ),
  ).toBeTruthy();
  await act(async () => ui.navigation.goBack());
  expect(ui.getByText("0")).toBeTruthy();
});
test("C-MTEST-5 a routine's page shows its schedule as text with no picker, field or Save that edits it", async () => {
  const ui = await home();
  await act(async () =>
    ui.navigation.navigate("Routine", { id: "usage-report" }),
  );
  expect(ui.getByText("Mondays at 09:00")).toBeTruthy();
  expect(ui.queryByLabelText("Repeats: Weekly")).toBeNull();
  expect(ui.queryByLabelText("Time: 09:00")).toBeNull();
  expect(ui.queryByLabelText("Routine name")).toBeNull();
  expect(ui.queryByText("Save")).toBeNull();
  expect(ui.getAllByRole("switch").map((item) => item.props.accessibilityLabel)).toEqual(["Paused"]);
});
test("C-MTEST-5 New routine returns to Mini with the request after what was typed, sending nothing", async () => {
  const ui = await home();
  await fireEvent.changeText(ui.getByLabelText("Message Mini"), "Buy milk");
  const count = ui.source.getState().routines.length;
  await fireEvent.press(ui.getByLabelText("Settings"));
  await fireEvent.press(ui.getByLabelText("Routines"));
  await fireEvent.press(ui.getByLabelText("New routine"));
  expect(ui.navigation.getCurrentRoute()?.name).toBe("Home");
  expect(ui.getByLabelText("Message Mini").props.value).toBe(`Buy milk\n\n${NEW_ROUTINE_REQUEST}`);
  expect(ui.queryByText(NEW_ROUTINE_REQUEST)).toBeNull();
  expect(ui.source.getState().routines).toHaveLength(count);
});
test("C-MTEST-5 Ask Mini to change returns to Mini with the routine named in the composer, sending nothing", async () => {
  const ui = await home();
  await act(async () =>
    ui.navigation.navigate("Routine", { id: "usage-report" }),
  );
  await fireEvent.press(ui.getByText("Ask Mini to change"));
  expect(ui.navigation.getCurrentRoute()?.name).toBe("Home");
  expect(ui.getByLabelText("Message Mini").props.value).toBe("Change my routine \u201cUsage report\u201d so that ");
});
test("C-MTEST-5 the Pill shape control updates Mini", async () => {
  const ui = await home();
  await act(async () =>
    ui.navigation.navigate("SettingsPage", { page: "mini" }),
  );
  await fireEvent.press(ui.getByLabelText("Pill"));
  expect(ui.source.getState().mini.shape).toBe("pill");
  expect(ui.getByLabelText("Pill").props.accessibilityState.selected).toBe(
    true,
  );
});
