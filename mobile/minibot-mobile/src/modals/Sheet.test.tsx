import { render } from "@testing-library/react-native";
import { StyleSheet, Text } from "react-native";
import { Sheet } from "./Sheet";

test("a sheet's title and close sit just under the handle, and close keeps a 44 pt target", async () => {
  const view = await render(<Sheet title="Attach"><Text>Photos</Text></Sheet>);
  const head = StyleSheet.flatten(view.getByTestId("sheet-head").props.style);
  const close = view.getByRole("button", { name: "Close" });
  const visual = StyleSheet.flatten(close.props.style), slop = close.props.hitSlop as number;
  expect(head.paddingTop ?? head.paddingVertical ?? head.padding ?? 0).toBe(0);
  expect(visual.height).toBeLessThanOrEqual(32);
  expect(head.paddingBottom).toBeLessThanOrEqual(6);
  expect(visual.width + 2 * slop).toBeGreaterThanOrEqual(44);
  expect(visual.height + 2 * slop).toBeGreaterThanOrEqual(44);
});
