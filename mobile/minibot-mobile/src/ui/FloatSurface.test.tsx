import { act, fireEvent, render } from "@testing-library/react-native";
import { Pressable, StyleSheet, Text } from "react-native";
import { DockSurface } from "../composer/DockSurface";
import { HeaderChrome } from "../home/HeaderChrome";
import { PageHeader } from "../settings/PageHeader";
import { colors, setThemeMode, shadows } from "../theme/tokens";
import { ToastProvider, useToast } from "./Toast";

afterEach(() => { setThemeMode("dark"); });

type Node = ReturnType<Awaited<ReturnType<typeof render>>["getByText"]>;
const fill = (node: Node) => StyleSheet.flatten(node.props.style)?.backgroundColor;
function surfaceOf(node: Node) {
  let current = node.parent;
  while (current && !fill(current)) current = current.parent;
  return StyleSheet.flatten(current?.props.style);
}
function surfaceIn(node: Node): ReturnType<typeof StyleSheet.flatten> | undefined {
  for (const child of node.children) if (typeof child !== "string") return fill(child) ? StyleSheet.flatten(child.props.style) : surfaceIn(child);
  return undefined;
}
function CopyButton() {
  const toast = useToast();
  return <Pressable accessibilityRole="button" accessibilityLabel="Copy" onPress={() => toast("Copied")} />;
}

describe.each(["dark", "light"] as const)("in the %s theme", theme => {
  beforeEach(() => { setThemeMode(theme); });

  it("lays the header pills on the opaque raised surface with the shared float shadow, not see-through glass", async () => {
    const view = await render(<HeaderChrome name="Mini" face={<Text>face</Text>} taskCount={2} attention={false} onSettings={() => {}} onTasks={() => {}} />);
    for (const label of ["Settings", "Side chats, 2"]) expect(surfaceOf(view.getByLabelText(label))).toMatchObject({ backgroundColor: colors.raised, ...shadows.float });
  });

  it("draws Jump to latest and the toast on the same flat surface", async () => {
    const dock = await render(<DockSurface showJump onJump={() => {}} onHeight={() => {}}><Text>composer</Text></DockSurface>);
    expect(surfaceIn(dock.getByLabelText("Jump to latest"))).toMatchObject({ backgroundColor: colors.raised, ...shadows.float });
    const toast = await render(<ToastProvider><CopyButton /></ToastProvider>);
    await act(async () => { fireEvent.press(toast.getByLabelText("Copy")); });
    expect(surfaceOf(toast.getByText("Copied"))).toMatchObject({ backgroundColor: colors.raised, ...shadows.float });
  });

  it("blends a page title's band into the page with no divider, and fades scrolled content out under it", async () => {
    const view = await render(<PageHeader title="Memory" />);
    const band = StyleSheet.flatten(view.getByTestId("page-header-band").props.style);
    expect(band.backgroundColor).toBe(colors.bg);
    for (const divider of ["borderBottomWidth", "borderBottomColor", "borderWidth", "shadowColor", "shadowOpacity", "elevation", "boxShadow"] as const) expect(band[divider]).toBeUndefined();
    const fade = StyleSheet.flatten(view.getByTestId("page-header-fade").props.style);
    expect(fade).toMatchObject({ top: band.height, experimental_backgroundImage: `linear-gradient(${colors.bg}, transparent)` });
  });
});
