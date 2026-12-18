import { act } from "@testing-library/react-native";
import { home } from "../testing/home";
test("C-MTEST-4 the tapped flights card opens on dot 3", async () => {
  const ui = await home();
  await act(async () => ui.navigation.navigate("Cards", { card: "flights" }));
  expect(
    ui.getByLabelText("Card 3: flights").props.accessibilityState.selected,
  ).toBe(true);
  expect(
    ui.getByLabelText("Card 1: usage").props.accessibilityState.selected,
  ).toBe(false);
});
