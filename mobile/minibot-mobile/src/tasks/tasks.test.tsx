import { act, fireEvent } from "@testing-library/react-native";
import { home } from "../testing/home";
test("C-MTEST-3 attention follows the unanswered photo question even after the release is caught up", async () => {
  const ui = await home("caught-up");
  expect(ui.getByLabelText("Side chats, 3")).toBeTruthy();
  expect(ui.getByTestId("tasks-attention")).toBeTruthy();
  await act(async () => ui.navigation.navigate("Task", { id: "porto" }));
  await fireEvent.press(
    ui.getByLabelText("Answer 1: 2026-09-14 Lighthouse 001.heic"),
  );
  expect(ui.getByText("2026-09-14 Lighthouse 001.heic")).toBeTruthy();
  expect(ui.getByText("Renaming all 212 now, oldest first.")).toBeTruthy();
  expect(ui.queryByTestId("tasks-attention")).toBeNull();
});
test("C-MTEST-3 needs-you has three tasks and attention; creating pushes the fourth task", async () => {
  const ui = await home();
  expect(ui.getByLabelText("Side chats, 3")).toBeTruthy();
  expect(ui.getByTestId("tasks-attention")).toBeTruthy();
  await fireEvent.press(ui.getByLabelText("Side chats, 3"));
  await fireEvent.press(await ui.findByText("New side chat"));
  await fireEvent.changeText(
    await ui.findByLabelText("What should it do?"),
    "Find a dentist near Alfama",
  );
  await fireEvent.press(ui.getByText("Start side chat"));
  expect(
    await ui.findAllByText("Find a dentist near Alfama", { exact: true }),
  ).toHaveLength(2);
  expect(ui.navigation.getCurrentRoute()?.name).toBe("Task");
  expect(ui.getByLabelText("Side chats, 4")).toBeTruthy();
});
