import { fireEvent } from "@testing-library/react-native";
import { home } from "../testing/home";
test("opening sequence keeps the approval visible then removes its status pill without saying Up to date", async () => {
  const ui = await home("connecting");
  expect(ui.getByText("Connecting…")).toBeTruthy();
  await ui.advance(1400);
  expect(ui.getByText("Loading chats")).toBeTruthy();
  await ui.advance(1999);
  expect(ui.getByText("Loading chats")).toBeTruthy();
  expect(ui.queryByText("Up to date")).toBeNull();
  await ui.advance(1);
  expect(ui.queryByText("Loading chats")).toBeNull();
  expect(ui.getByText("Rerun the macOS release?")).toBeTruthy();
  ui.source.dispose();
});
test("Allow shows the running steps then the release result", async () => {
  const ui = await home();
  await fireEvent.press(ui.getByText("Allow once"));
  expect(ui.getByText("Waiting for Apple's notary · 4 min")).toBeTruthy();
  await ui.advance(3400);
  expect(
    ui.getByText(
      "Release built and notarized in 11 minutes. I skipped the upload, as the command said.",
    ),
  ).toBeTruthy();
  ui.source.dispose();
});
test("Deny shows its receipt and reply, never the built result", async () => {
  const ui = await home();
  await fireEvent.press(ui.getByText("Deny"));
  expect(ui.getByText(/Denied/)).toBeTruthy();
  expect(
    ui.getByText(
      "OK, I won't run it. The notarize.sh fix is still in place if you want to release later.",
    ),
  ).toBeTruthy();
  await ui.advance(3400);
  expect(ui.queryByText(/Release built and notarized/)).toBeNull();
  ui.source.dispose();
});
test("Send appends the draft, clears it and receives a reply", async () => {
  const ui = await home();
  await fireEvent.changeText(ui.getByLabelText("Message Mini"), "Hello");
  await fireEvent.press(ui.getByLabelText("Send"));
  expect(ui.getByText("Hello")).toBeTruthy();
  expect(ui.getByLabelText("Message Mini").props.value).toBe("");
  await ui.advance(1200);
  expect(ui.getByText("Got it. I'll get back to you here.")).toBeTruthy();
  ui.source.dispose();
});
test("a first-run chip fills without sending", async () => {
  const ui = await home("first-run");
  await fireEvent.press(ui.getByText("Brief me every morning at 8"));
  expect(ui.getByLabelText("Message Mini").props.value).toBe(
    "Brief me every morning at 8",
  );
  expect(ui.source.getState().thread).toHaveLength(0);
  ui.source.dispose();
});
test("offline Retry starts connecting", async () => {
  const ui = await home("offline");
  await fireEvent.press(ui.getByText("Retry"));
  expect(ui.getByText("Connecting…")).toBeTruthy();
  ui.source.dispose();
});
test("C-NOMIC: no mic or dictation control is rendered", async () => {
  const ui = await home();
  expect(ui.queryAllByLabelText(/mic|dictat/i)).toHaveLength(0);
  ui.source.dispose();
});
