import { useImperativeHandle, useState } from "react";
import { Text, Pressable } from "react-native";
import { act, fireEvent, render } from "@testing-library/react-native";
import { createMockMinibot } from "@minicode/minibot/demo";
import { MinibotProvider, useMinibot } from "@minicode/minibot/demoReact";
import type { ContainerProps, ModalContentProps } from "@minicode/modals";
import {
  modals,
  type MobileModalConfig,
  type MobileModalDefs,
} from "../modals/modals";
function Reader() {
  const name = useMinibot((s) => s.mini.name);
  return <Text>{name}</Text>;
}
function Container({
  handle,
  onOpened,
  onDismiss,
  children,
}: ContainerProps<MobileModalConfig>) {
  const [visible, setVisible] = useState(false);
  useImperativeHandle(handle, () => ({
    present() {
      setVisible(true);
      onOpened();
    },
    dismiss() {
      setVisible(false);
      onDismiss();
    },
  }));
  return visible ? <>{children}</> : null;
}
function Confirm({ resolve }: ModalContentProps<MobileModalDefs["confirm"]>) {
  return (
    <Pressable onPress={() => resolve(true)}>
      <Text>Confirm</Text>
    </Pressable>
  );
}
const Empty = () => null;
test("shared React identity and the app modal instance resolve a confirm", async () => {
  const source = createMockMinibot({ scenario: "needs-you" });
  const entries = {
    confirm: { component: Confirm },
    "edit-text": { component: Empty },
    choice: { component: Empty },
    time: { component: Empty },
    "side-tasks": { component: Empty },
    "new-task": { component: Empty },
    attach: { component: Empty },
    "message-menu": { component: Empty },
    "archived-chat": { component: Empty },
  };
  const ui = await render(
    <MinibotProvider source={source}>
      <modals.Provider
        entries={entries}
        Container={Container}
        maxStack={2}
        defer={() => Promise.resolve()}
      >
        <Reader />
      </modals.Provider>
    </MinibotProvider>,
  );
  expect(ui.getByText("Mini")).toBeTruthy();
  let answer: Promise<true | undefined>;
  await act(async () => {
    answer = modals.open("confirm", {
      title: "Continue?",
      body: "Confirm this action",
      yes: "Confirm",
    });
  });
  await fireEvent.press(ui.getByText("Confirm"));
  expect(await answer!).toBe(true);
  source.dispose();
});
