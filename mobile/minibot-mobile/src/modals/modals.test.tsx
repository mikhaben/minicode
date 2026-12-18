import { act, fireEvent } from "@testing-library/react-native";
import { home } from "../testing/home";
import { modals } from "./modals";
beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());
async function present() {
  await act(async () => jest.advanceTimersByTime(40));
  await act(async () => jest.advanceTimersByTime(200));
}
test("the app confirm sheet resolves true through its real container", async () => {
  const ui = await home();
  let answer!: Promise<true | undefined>;
  await act(async () => {
    answer = modals.open("confirm", {
      title: "Forget this?",
      body: "A memory",
      yes: "Forget",
      danger: true,
    });
  });
  await present();
  await fireEvent.press(ui.getByText("Forget"));
  expect(await answer).toBe(true);
});
test("the app edit-text rejects empty text and resolves the edited value", async () => {
  const ui = await home();
  let answer!: Promise<string | undefined>;
  await act(async () => {
    answer = modals.open("edit-text", {
      title: "Add a memory",
      value: "",
      placeholder: "Memory",
      yes: "Save",
    });
  });
  await present();
  expect(ui.getByText("Save")).toBeDisabled();
  await fireEvent.changeText(ui.getByLabelText("Memory"), "Use pnpm");
  await fireEvent.press(ui.getByText("Save"));
  expect(await answer).toBe("Use pnpm");
});
test("the app choice sheet resolves its selected option", async () => {
  const ui = await home();
  let answer!: Promise<string | undefined>;
  await act(async () => {
    answer = modals.open("choice", {
      title: "Effort",
      options: ["Low", "High"],
      selected: "Low",
    });
  });
  await present();
  await fireEvent.press(ui.getByText("High"));
  expect(await answer).toBe("High");
});
test("D25 the time sheet bounds digits and resolves zero-padded time", async () => {
  const ui = await home();
  let answer!: Promise<string | undefined>;
  await act(async () => {
    answer = modals.open("time", { title: "Time", value: "08:35" });
  });
  await present();
  expect(ui.getByLabelText("Hours").props.value).toBe("08");
  expect(ui.getByLabelText("Minutes").props.value).toBe("35");
  await fireEvent.changeText(ui.getByLabelText("Hours"), "2");
  await fireEvent.changeText(ui.getByLabelText("Hours"), "27");
  expect(ui.getByLabelText("Hours").props.value).toBe("2");
  await fireEvent.changeText(ui.getByLabelText("Hours"), "07");
  expect(ui.getByLabelText("Hours").props.value).toBe("07");
  await fireEvent.changeText(ui.getByLabelText("Minutes"), "6");
  await fireEvent.changeText(ui.getByLabelText("Minutes"), "60");
  expect(ui.getByLabelText("Minutes").props.value).toBe("6");
  await fireEvent.changeText(ui.getByLabelText("Hours"), "24");
  expect(ui.getByLabelText("Hours").props.value).toBe("07");
  await fireEvent.changeText(ui.getByLabelText("Minutes"), "60");
  expect(ui.getByLabelText("Minutes").props.value).toBe("6");
  await fireEvent.changeText(ui.getByLabelText("Hours"), "7");
  await fireEvent.changeText(ui.getByLabelText("Minutes"), "");
  await fireEvent.press(ui.getByText("Done"));
  expect(await answer).toBe("07:00");
});
