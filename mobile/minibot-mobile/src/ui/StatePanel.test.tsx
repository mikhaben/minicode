import { fireEvent, render } from "@testing-library/react-native";
import { colors } from "../theme/tokens";
import { StatePanel } from "./StatePanel";

// Plan 2026-10-26-minibot-polish, task 6.1 (owner pick 9B): one icon component, full-page, inline and
// error-with-retry. Defects: a failure is not announced or looks like an empty state, Try again does
// nothing, or the inline size fills the page.
it("shows an empty page as a title over an icon tile, filling the page", async () => {
  const view = await render(<StatePanel mood="empty" badge="message-circle" title="No messages yet" />);
  const panel = view.getByLabelText("No messages yet");
  expect(panel).toHaveStyle({ flexGrow: 1, minHeight: 320 });
  expect(view.queryByRole("alert")).toBeNull();
  expect(view.queryByRole("button")).toBeNull();
});
it("sits inline on a card at the compact size", async () => {
  const view = await render(<StatePanel compact surface mood="empty" badge="archive" title="Nothing archived" />);
  expect(view.getByLabelText("Nothing archived")).toHaveStyle({ flexGrow: 0, minHeight: 0, backgroundColor: colors.surface });
});
it("announces a failure and retries from its action", async () => {
  const retry = jest.fn();
  const view = await render(<StatePanel mood="sad" title="Couldn’t load this chat" action={{ label: "Try again", onPress: retry }} />);
  expect(view.getByRole("alert")).toBeTruthy();
  await fireEvent.press(view.getByRole("button", { name: "Try again" }));
  expect(retry).toHaveBeenCalledTimes(1);
});
