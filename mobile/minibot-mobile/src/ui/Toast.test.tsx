import { act, fireEvent, render } from "@testing-library/react-native";
import { Pressable } from "react-native";
import { ToastProvider, useToast } from "./Toast";

function Shows({ text, duration }: { text: string; duration?: number }) {
  const toast = useToast();
  return <Pressable accessibilityRole="button" accessibilityLabel="Show" onPress={() => toast(text, duration)} />;
}

test("a toast leaves after 1.7 s unless it asks for longer", async () => {
  jest.useFakeTimers();
  try {
    const plain = await render(<ToastProvider><Shows text="Copied" /></ToastProvider>);
    await act(async () => { fireEvent.press(plain.getByLabelText("Show")); });
    await act(async () => { jest.advanceTimersByTime(1700); });
    expect(plain.queryByText("Copied")).toBeNull();
    await plain.unmount();
    const long = await render(<ToastProvider><Shows text="Read me" duration={6000} /></ToastProvider>);
    await act(async () => { fireEvent.press(long.getByLabelText("Show")); });
    await act(async () => { jest.advanceTimersByTime(1700); });
    expect(long.getByText("Read me")).toBeOnTheScreen();
    await act(async () => { jest.advanceTimersByTime(4300); });
    expect(long.queryByText("Read me")).toBeNull();
  } finally { jest.useRealTimers(); }
});
