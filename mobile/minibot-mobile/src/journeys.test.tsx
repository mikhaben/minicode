import { StackActions } from "@react-navigation/native";
import * as ImagePicker from "expo-image-picker";
import * as DocumentPicker from "expo-document-picker";
import * as Clipboard from "expo-clipboard";
import * as Haptics from "expo-haptics";
import { Keyboard, Linking, Share } from "react-native";
import { act, fireEvent, within, waitFor } from "@testing-library/react-native";
import { home } from "./testing/home";
import { modals } from "./modals/modals";
test("J1.1 opening shows content before online and completes both steps without saying Up to date", async () => {
  const ui = await home("connecting");
  expect(ui.getByText("Rerun the macOS release?")).toBeTruthy();
  expect(ui.getByText("Connecting…")).toBeTruthy();
  await ui.advance(1400);
  expect(ui.getByText("Loading chats")).toBeTruthy();
  await ui.advance(2000);
  expect(ui.queryByText("Loading chats")).toBeNull();
  expect(ui.queryByText("Up to date")).toBeNull();
});
test.each(["connecting", "offline"] as const)(
  "J1.2 %s keeps approval and Send disabled while retaining a typed draft",
  async (scenario) => {
    const ui = await home(scenario);
    expect(ui.getByRole("button", { name: "Allow once" })).toBeDisabled();
    const input = ui.getByLabelText("Message Mini");
    expect(input.props.placeholder).toBe(
      scenario === "connecting" ? "Connecting…" : "Desk Mac is offline",
    );
    await fireEvent.changeText(input, "Keep this draft");
    await fireEvent.press(ui.getByLabelText("Send"));
    expect(ui.getByLabelText("Send")).toBeDisabled();
    if (scenario === "offline") await fireEvent.press(ui.getByText("Retry"));
    await ui.advance(3400);
    expect(ui.getByLabelText("Message Mini").props.value).toBe(
      "Keep this draft",
    );
    expect(ui.getByLabelText("Send")).not.toBeDisabled();
  },
);
test("J1.3 Retry is hidden while connecting and a double press starts one sequence", async () => {
  const ui = await home("offline");
  const retry = ui.getByText("Retry");
  await fireEvent.press(retry);
  await fireEvent.press(retry);
  expect(ui.queryByText("Retry")).toBeNull();
  await ui.advance(1400);
  expect(ui.getByText("Loading chats")).toBeTruthy();
  await ui.advance(2000);
  expect(ui.queryByText("Connecting…")).toBeNull();
});
test("J1.4 first run shows hello, chips fill without sending, and the tasks sheet is empty", async () => {
  const ui = await home("first-run");
  expect(
    ui.getByText("Hi Alex. What should I take off your plate?"),
  ).toBeTruthy();
  await fireEvent.press(ui.getByText("Watch my GitHub builds"));
  expect(ui.getByLabelText("Message Mini").props.value).toBe(
    "Watch my GitHub builds and tell me when one breaks",
  );
  expect(ui.source.getState().thread).toHaveLength(0);
  await fireEvent.press(ui.getByLabelText("Side chats, 0"));
  expect(await ui.findByText("No side chats yet.")).toBeTruthy();
});
test.each(["Allow once", "Always for Field Notes", "Deny"])(
  "J2.1 %s replaces the approval so it cannot act twice",
  async (label) => {
    const ui = await home();
    const button = ui.getByText(label);
    await fireEvent.press(button);
    expect(ui.queryByRole("button", { name: label })).toBeNull();
    const state = ui.source.getState();
    await fireEvent.press(button);
    expect(ui.source.getState()).toBe(state);
    const receipt = { "Allow once": "Allowed once", "Always for Field Notes": "Always allowed in Field Notes", Deny: "Denied" }[label]!;
    expect(ui.getByText(new RegExp("^" + receipt))).toBeTruthy();
  },
);
test("J2.2 Always for Field Notes is the first rule in Settings Approvals", async () => {
  const ui = await home();
  await fireEvent.press(ui.getByText("Always for Field Notes"));
  await fireEvent.press(ui.getByLabelText("Settings"));
  await fireEvent.press(ui.getByText("Approvals"));
  expect(ui.getByText("Always allowed")).toBeTruthy();
  expect(ui.getByText("pnpm release:mac --skip-upload")).toBeTruthy();
  expect(ui.source.getState().alwaysAllowed[0].where).toBe("In Field Notes");
});
test("J2.3 Stop exists only while running and the stopped release never completes", async () => {
  const ui = await home();
  expect(ui.queryByLabelText("Stop")).toBeNull();
  await fireEvent.press(ui.getByText("Allow once"));
  await fireEvent.press(ui.getByLabelText("Stop"));
  expect(
    ui.getByText("Stopped the release before notarization finished."),
  ).toBeTruthy();
  expect(ui.queryByLabelText("Stop")).toBeNull();
  await ui.advance(10000);
  expect(ui.queryByText(/Release built and notarized/)).toBeNull();
});
test("J2.4 leaving a running release and returning shows the source current state", async () => {
  const ui = await home();
  await fireEvent.press(ui.getByText("Allow once"));
  await fireEvent.press(ui.getByLabelText("Settings"));
  await ui.advance(3400);
  await act(async () => ui.navigation.goBack());
  expect(
    ui.getByText(
      "Release built and notarized in 11 minutes. I skipped the upload, as the command said.",
    ),
  ).toBeTruthy();
});
test("J3.1 whitespace cannot send by button or submit", async () => {
  const ui = await home();
  const count = ui.source.getState().thread.length;
  const input = ui.getByLabelText("Message Mini");
  await fireEvent.changeText(input, " \n ");
  expect(ui.getByLabelText("Send")).toBeDisabled();
  await fireEvent(input, "submitEditing", { nativeEvent: { text: " \n " } });
  expect(ui.source.getState().thread).toHaveLength(count);
});
test("J3.2 composing text never submits and the phone Return remains multiline", async () => {
  const ui = await home();
  const input = ui.getByLabelText("Message Mini");
  await fireEvent.changeText(input, "未確定");
  await fireEvent(input, "submitEditing", {
    nativeEvent: { text: "未確定", isComposing: true },
  });
  expect(ui.getByLabelText("Message Mini").props.value).toBe("未確定");
  expect(ui.getByLabelText("Message Mini").props.submitBehavior).toBe(
    "newline",
  );
});
test("J3.4 quick sends receive one reply each in send order", async () => {
  const ui = await home("first-run");
  for (const text of ["One", "Two", "Three"]) {
    await fireEvent.changeText(ui.getByLabelText("Message Mini"), text);
    await fireEvent.press(ui.getByLabelText("Send"));
  }
  await ui.advance(1200);
  expect(ui.getAllByText("Got it. I'll get back to you here.")).toHaveLength(3);
  expect(
    ui.source
      .getState()
      .thread.filter((i) => i.kind === "user")
      .map((i) => i.text),
  ).toEqual(["One", "Two", "Three"]);
});
test("J3.5 a side-chat send and reply stay out of the main thread", async () => {
  const ui = await home();
  const before = ui.source.getState().thread;
  await act(async () => ui.navigation.navigate("Task", { id: "notary" }));
  await fireEvent.changeText(
    ui.getByLabelText("Message this side chat"),
    "Only for this task",
  );
  await fireEvent.press(ui.getByLabelText("Send"));
  await ui.advance(1200);
  expect(ui.getByText("Only for this task")).toBeTruthy();
  expect(ui.getByText("On it.")).toBeTruthy();
  expect(ui.source.getState().thread).toBe(before);
});

test("J4.1 reopening the current task leaves the native stack unchanged", async () => {
  const ui = await home();
  await act(async () => ui.navigation.navigate("Task", { id: "porto" }));
  const before = ui.navigation.getRootState()?.routes.length;
  expect(before).toBeGreaterThan(0);
  await fireEvent.press(ui.getByLabelText("Side chats, 3"));
  await fireEvent.press(await ui.findByLabelText("Rename lighthouse photos"));
  expect(ui.navigation.getRootState()?.routes.length).toBe(before);
  expect(ui.navigation.getCurrentRoute()?.params).toEqual({ id: "porto" });
});
test("J4.2 answering a question removes its choices and appends one answer", async () => {
  const ui = await home();
  await act(async () => ui.navigation.navigate("Task", { id: "porto" }));
  const answer = ui.getByLabelText("Answer 1: 2026-09-14 Lighthouse 001.heic");
  await fireEvent.press(answer);
  await fireEvent.press(answer);
  expect(ui.queryByLabelText("Answer 2: Lighthouse 2026-09-14 001.heic")).toBeNull();
  expect(ui.getAllByText("2026-09-14 Lighthouse 001.heic")).toHaveLength(1);
  expect(ui.getByText("Renaming all 212 now, oldest first.")).toBeTruthy();
});
test.each(["hotels", "missing"])(
  "J4.4 unavailable task %s returns Home instead of a blank task",
  async (id) => {
    const ui = await home();
    await act(async () => ui.navigation.navigate("Task", { id }));
    expect(ui.navigation.getCurrentRoute()?.name).toBe("Home");
    expect(ui.getByLabelText("Settings")).toBeTruthy();
  },
);
test("J4.5 new task keeps a cancelled draft, rejects whitespace and clears after starting", async () => {
  const ui = await home();
  async function open() {
    await fireEvent.press(
      ui.getByLabelText(
        "Side chats, " +
          ui.source.getState().tasks.filter((t) => !t.archived && !t.deleted)
            .length,
      ),
    );
    await fireEvent.press(await ui.findByText("New side chat"));
    return ui.findByLabelText("What should it do?");
  }
  await fireEvent.changeText(await open(), "   ");
  expect(ui.getByText("Start side chat")).toBeDisabled();
  await fireEvent.changeText(
    ui.getByLabelText("What should it do?"),
    "Saved task draft",
  );
  await act(async () => modals.close());
  expect((await open()).props.value).toBe("Saved task draft");
  await fireEvent.press(ui.getByText("Start side chat"));
  expect(await ui.findAllByText("Saved task draft")).toHaveLength(2);
  expect((await open()).props.value).toBe("");
});

test("J3.6 sending from Cards posts to the main thread and pops Home without a toast", async () => {
  const ui = await home("caught-up");
  await act(async () => ui.navigation.navigate("Cards", { card: "brief" }));
  await fireEvent.changeText(
    ui.getByLabelText("Ask about this card"),
    "Explain this card",
  );
  await fireEvent.press(ui.getByLabelText("Send"));
  expect(ui.navigation.getCurrentRoute()?.name).toBe("Home");
  expect(ui.getByText("Explain this card")).toBeTruthy();
  expect(ui.source.getState().thread.at(-1)).toMatchObject({
    kind: "user",
    text: "Explain this card",
  });
});
test("J5.1 the pager opens at the tapped card and dots follow bounded paging", async () => {
  const ui = await home();
  await act(async () => ui.navigation.navigate("Cards", { card: "flights" }));
  expect(
    ui.getByLabelText("Card 3: flights").props.accessibilityState.selected,
  ).toBe(true);
  await fireEvent(ui.getByTestId("cards-pager"), "momentumScrollEnd", {
    nativeEvent: { contentOffset: { x: 0, y: 0 } },
  });
  expect(
    ui.getByLabelText("Card 1: usage").props.accessibilityState.selected,
  ).toBe(true);
  expect(ui.getByTestId("cards-pager").props.bounces).toBe(false);
});

async function page(ui: Awaited<ReturnType<typeof home>>, name: string) {
  await act(async () => ui.navigation.navigate("SettingsPage", { page: name }));
}
async function yes(ui: Awaited<ReturnType<typeof home>>, label: string) {
  const dialog = await ui.findByTestId("sheet-actions");
  await fireEvent.press(
    await within(dialog).findByRole("button", { name: label }),
  );
  await waitFor(() =>
    expect(
      ui.queryByTestId("sheet-actions", { includeHiddenElements: true }),
    ).toBeNull(),
  );
}
async function restoreArchived(ui: Awaited<ReturnType<typeof home>>, row: ReturnType<Awaited<ReturnType<typeof home>>["getByTestId"]>) {
  await fireEvent(row, "longPress");
  const sheet = await ui.findByTestId("archived-chat-actions");
  await fireEvent.press(await within(sheet).findByRole("button", { name: "Restore" }));
  await waitFor(() => expect(ui.queryByTestId("archived-chat-actions", { includeHiddenElements: true })).toBeNull());
}
test("J4.3 only done tasks archive, leave the task page and restore from Chats", async () => {
  const ui = await home();
  await act(async () => ui.navigation.navigate("Task", { id: "notary" }));
  expect(ui.queryByText("Archive")).toBeNull();
  await act(async () => ui.navigation.navigate("Task", { id: "lisbon" }));
  await fireEvent.press(ui.getByText("Archive"));
  expect(ui.navigation.getCurrentRoute()?.name).toBe("Home");
  await page(ui, "chats");
  expect(ui.getByText("Bergen flights, 14–18 Nov")).toBeTruthy();
  await fireEvent.press(ui.getByText("Bergen flights, 14–18 Nov"));
  expect(ui.source.getState().tasks.find((t) => t.id === "lisbon")?.archived).toBe(true);
  await restoreArchived(ui, ui.getByLabelText(/^Bergen flights, 14–18 Nov, /));
  await act(async () => ui.navigation.dispatch(StackActions.popTo("Home")));
  await fireEvent.press(ui.getByLabelText("Side chats, 3"));
  expect(await ui.findByLabelText("Bergen flights, 14–18 Nov")).toBeTruthy();
});
test("J6.1 controls apply live", async () => {
  const ui = await home();
  await page(ui, "plugins");
  await fireEvent.press(ui.getByRole("switch", { name: "Computer use" }));
  expect(ui.source.getState().plugins[0].on).toBe(true);
});
test("J6.2 Mini name applies live, rejects over 24 characters and restores the last name after empty blur", async () => {
  const ui = await home();
  await page(ui, "mini");
  await fireEvent.changeText(
    ui.getByLabelText("Name"),
    "123456789012345678901234567",
  );
  expect(ui.source.getState().mini.name).toBe("123456789012345678901234");
  await fireEvent(ui.getByLabelText("Name"), "focus");
  await fireEvent.changeText(ui.getByLabelText("Name"), "");
  await fireEvent(ui.getByLabelText("Name"), "blur");
  expect(ui.getByLabelText("Name").props.value).toBe(
    "123456789012345678901234",
  );
  await act(async () => ui.navigation.dispatch(StackActions.popTo("Home")));
  expect(ui.getByText("123456789012345678901234")).toBeTruthy();
  expect(ui.getByLabelText("Message 123456789012345678901234")).toBeTruthy();
});
test("J6.3 memory search, last-item groups and empty Save follow actual memory state", async () => {
  const ui = await home();
  await page(ui, "memory");
  await fireEvent.changeText(
    ui.getByLabelText("Search memory"),
    "no matching memory",
  );
  expect(ui.getByText("Nothing matches.")).toBeTruthy();
  await fireEvent.changeText(ui.getByLabelText("Search memory"), "");
  await fireEvent.press(
    ui.getByLabelText("Forget Prefers a direct flight if the price is close"),
  );
  await yes(ui, "Forget");
  expect(ui.queryByText("Travel")).toBeNull();
  await fireEvent.press(ui.getByText("Add"));
  expect(
    await within(await ui.findByTestId("sheet-actions")).findByText("Save"),
  ).toBeDisabled();
  await fireEvent.press(ui.getByText("Cancel"));
  await waitFor(() =>
    expect(
      ui.queryByTestId("sheet-actions", { includeHiddenElements: true }),
    ).toBeNull(),
  );
  await fireEvent.press(ui.getByText("Forget everything"));
  await yes(ui, "Forget everything");
  expect(ui.queryByLabelText("Search memory")).toBeNull();
  expect(ui.queryByText("Forget everything")).toBeNull();
  await act(async () => ui.navigation.navigate("Settings"));
  expect(ui.queryByTestId("memory-suggestion-dot")).toBeNull();
});
test("J6.4 routine switches have their own hit area; Run now disables and Delete pops", async () => {
  const ui = await home();
  await page(ui, "routines");
  await fireEvent.press(ui.getByRole("switch", { name: "Morning brief" }));
  expect(ui.navigation.getCurrentRoute()?.name).toBe("SettingsPage");
  await fireEvent.press(ui.getByRole("button", { name: "Morning brief" }));
  await fireEvent.press(ui.getByText("Run now"));
  expect(ui.getByText("Running…")).toBeDisabled();
  await fireEvent.press(ui.getByText("Delete routine"));
  await yes(ui, "Delete");
  expect(ui.navigation.getCurrentRoute()?.name).toBe("SettingsPage");
  expect(ui.queryByText("Morning brief")).toBeNull();
});
test("J6.5 deleting archives shows the empty state; fresh thread retains tasks and restores its archive", async () => {
  const ui = await home();
  await page(ui, "chats");
  await fireEvent.press(ui.getByRole("button", { name: "Delete all archived" }));
  await yes(ui, "Delete all");
  expect(ui.getByText("Nothing archived.")).toBeTruthy();
  expect(ui.queryByRole("button", { name: "Delete all archived" })).toBeNull();
  const threadId = ui.source.getState().threadId;
  await fireEvent.press(ui.getByText("Start a fresh main thread"));
  await yes(ui, "Start fresh");
  expect(ui.source.getState().threadId).not.toBe(threadId);
  expect(
    ui.source.getState().tasks.filter((t) => !t.archived && !t.deleted),
  ).toHaveLength(3);
  await act(async () => ui.navigation.dispatch(StackActions.popTo("Home")));
  expect(
    ui.getByText("Hi Alex. What should I take off your plate?"),
  ).toBeTruthy();
  await page(ui, "chats");
  await restoreArchived(ui, ui.getByTestId("archived-chat"));
  expect(ui.source.getState().threadId).toBe(threadId);
  await act(async () => ui.navigation.dispatch(StackActions.popTo("Home")));
  expect(ui.getByText("Rerun the macOS release?")).toBeTruthy();
});
test("J6.6 Reconnect hides during its running attempt and finishes online", async () => {
  const ui = await home();
  await page(ui, "machines");
  await fireEvent.press(ui.getByText("Reconnect"));
  expect(ui.queryByText("Reconnect")).toBeNull();
  expect(ui.getByText("Connecting…")).toBeTruthy();
  await ui.advance(1400);
  expect(ui.getByText("Over SSH · online")).toBeTruthy();
});
test("J6.7 paired-device revokes confirm and digits-only pairing input stays editable", async () => {
  const ui = await home();
  await page(ui, "devices");
  while (ui.queryAllByText("Revoke").length) {
    await fireEvent.press(ui.getAllByText("Revoke")[0]);
    await yes(ui, "Revoke");
  }
  expect(ui.getByText("No paired devices.")).toBeTruthy();
  await fireEvent.press(ui.getByText("Pair with another Mac"));
  await fireEvent.changeText(ui.getByLabelText("Pairing code"), "a41 b82!07");
  expect(ui.getByLabelText("Pairing code").props.value).toBe("418207");
  expect(ui.getByLabelText("Pairing code").props.maxLength).toBe(6);
  await fireEvent.changeText(ui.getByLabelText("Pairing code"), "41820");
  expect(ui.getByRole("button", { name: "Pair" }).props.accessibilityState.disabled).toBe(true);
});
test("J6.8 connector and pairing errors clear on edit and successful forms close", async () => {
  const ui = await home();
  await page(ui, "connectors");
  await fireEvent.press(ui.getByText("Add an MCP server by URL"));
  await fireEvent.changeText(
    ui.getByLabelText("Server URL"),
    "http://example.com",
  );
  await fireEvent.press(ui.getByText("Add"));
  expect(ui.getByText("Enter a full https:// address")).toBeTruthy();
  await fireEvent.changeText(
    ui.getByLabelText("Server URL"),
    "https://example.com/sse",
  );
  expect(ui.queryByText("Enter a full https:// address")).toBeNull();
  await fireEvent.press(ui.getByText("Add"));
  expect(ui.getByText("example.com")).toBeTruthy();
  expect(ui.queryByLabelText("Server URL")).toBeNull();
  await page(ui, "devices");
  await fireEvent.press(ui.getByText("Pair with another Mac"));
  await fireEvent.changeText(ui.getByLabelText("Pairing code"), "000000");
  await fireEvent.press(ui.getByText("Pair"));
  expect(
    ui.getByText("That code didn't work. Check it on the Mac and try again."),
  ).toBeTruthy();
  await fireEvent.changeText(ui.getByLabelText("Pairing code"), "418207");
  expect(
    ui.queryByText("That code didn't work. Check it on the Mac and try again."),
  ).toBeNull();
  await fireEvent.press(ui.getByText("Pair"));
  expect(ui.queryByLabelText("Pairing code")).toBeNull();
  await page(ui, "machines");
  expect(ui.getByText("Studio Mac")).toBeTruthy();
});
test.each(["Cancel", "Close"])(
  "J7.1 %s leaves memory unchanged",
  async (label) => {
    const ui = await home();
    await page(ui, "memory");
    const before = ui.source.getState();
    await fireEvent.press(ui.getByText("Forget everything"));
    await fireEvent.press(
      await ui.findByRole("button", { name: label }),
    );
    expect(ui.source.getState()).toBe(before);
  },
);
test("J7.2 double-opening a picker presents one sheet", async () => {
  const ui = await home();
  await page(ui, "engine");
  const opener = ui.getByLabelText("Effort: High");
  await fireEvent.press(opener);
  await fireEvent.press(opener);
  expect(await ui.findAllByText("Max")).toHaveLength(1);
  await fireEvent.press(ui.getByText("Low"));
  expect(ui.source.getState().engine.effort).toBe("Low");
});
test("J7.2 a double-tapped fresh-thread opener archives exactly once", async () => {
  const ui = await home();
  await page(ui, "chats");
  const archives = ui.source.getState().archives.length;
  const opener = ui.getByText("Start a fresh main thread");
  await fireEvent.press(opener);
  await fireEvent.press(opener);
  await yes(ui, "Start fresh");
  expect(ui.source.getState().archives).toHaveLength(archives + 1);
});
test("J8.1 task thread touches dismiss the keyboard and sheet cancel preserves the task", async () => {
  const ui = await home();
  await act(async () => ui.navigation.navigate("Task", { id: "porto" }));
  await fireEvent.press(ui.getByLabelText("Side chats, 3"));
  expect(await ui.findByText("Side chats")).toBeTruthy();

  await act(async () => modals.close());
  expect(ui.getByLabelText("Home")).toBeTruthy();
  const dismiss = jest.spyOn(Keyboard, "dismiss");
  await fireEvent(ui.getByTestId("task-thread"), "touchEnd");
  expect(dismiss).toHaveBeenCalledTimes(1);
  dismiss.mockRestore();
});

afterEach(() => jest.clearAllMocks());
const images = [0, 1].map(i => ({ uri: `file:///synthetic/photo${i}.png`, fileName: `photo${i}.png`, mimeType: "image/png", fileSize: 24 }));

test("J9.1 C-MTEST-6 sample tiles and removal match the attachment sent without opening native pickers", async () => {
  const ui = await home("first-run");
  await pick(ui, "Photos");
  expect(await ui.findByLabelText("Remove sample-landscape.png")).toBeTruthy();
  await pick(ui, "Files");
  expect(await ui.findByLabelText("Remove sample-notes.txt")).toBeTruthy();
  await fireEvent.press(ui.getByLabelText("Remove sample-notes.txt"));
  await fireEvent.changeText(ui.getByLabelText("Message Mini"), "Look at this");
  await fireEvent.press(ui.getByLabelText("Send"));
  expect(ui.source.getState().thread.at(-1)).toMatchObject({ kind: "user", text: "Look at this", attachments: [{ uri: expect.stringMatching(/^data:image/), name: "sample-landscape.png", mimeType: "image/png", size: 1024 }] });
  expect(ui.queryByLabelText("Remove sample-landscape.png")).toBeNull();
  expect(ImagePicker.launchImageLibraryAsync).not.toHaveBeenCalled();
  expect(DocumentPicker.getDocumentAsync).not.toHaveBeenCalled();
});
test("J9.8 C-MTEST-6 demo Copy is labelled as a preview and never writes the clipboard", async () => {
  const ui = await home("first-run");
  const text = "Copy this entire message. ".repeat(80);
  await act(async () => ui.source.dispatch({ type: "send", text }));
  await fireEvent(ui.getByText(text.trim()), "longPress");
  await fireEvent.press(await ui.findByText("Copy"));
  expect(await ui.findByText("Copy preview · no system action")).toBeTruthy();
  expect(Clipboard.setStringAsync).not.toHaveBeenCalled();
});

test("J9.10 C-MTEST-6 sent photo opens Photo at the selected image index", async () => {
  const ui = await home("first-run");
  await act(async () => ui.source.dispatch({ type: "send", text: "", attachments: images.map(i => ({ uri: i.uri, name: i.fileName, mimeType: i.mimeType })) }));
  await fireEvent.press(ui.getByRole("button", { name: "View photo1.png" }));
  expect(ui.navigation.getCurrentRoute()).toMatchObject({ name: "Photo", params: { index: 1, images: expect.arrayContaining([{ uri: images[1].uri, name: "photo1.png", mimeType: "image/png" }]) } });
  expect(await ui.findByText("2 of 2")).toBeTruthy();
});
async function pick(ui: Awaited<ReturnType<typeof home>>, label: string) {
  await fireEvent.press(ui.getByLabelText("Attach"));
  await fireEvent.press(await ui.findByText(label));
}
test("J9.2 cancelling the demo Attach sheet preserves draft and tiles", async () => {
  const ui = await home("first-run");
  await fireEvent.changeText(ui.getByLabelText("Message Mini"), "Keep me");
  await pick(ui, "Files");
  expect(await ui.findByLabelText("Remove sample-notes.txt")).toBeTruthy();
  await fireEvent.press(ui.getByLabelText("Attach"));
  await fireEvent.press(await ui.findByLabelText("Close"));
  expect(ui.getByLabelText("Message Mini")).toHaveDisplayValue("Keep me");
  expect(ui.getByLabelText("Remove sample-notes.txt")).toBeTruthy();
  expect(ui.source.getState().thread).toHaveLength(0);
  expect(DocumentPicker.getDocumentAsync).not.toHaveBeenCalled();
});
test("J9.3 demo camera denial and Open Settings stay inside the preview", async () => {
  const ui = await home("permission-denied");
  const settings = jest.spyOn(Linking, "openSettings").mockResolvedValue();
  try {
    await pick(ui, "Camera");
    expect(await ui.findByText("Allow camera access in Settings")).toBeTruthy();
    await fireEvent.press(ui.getByLabelText("Open Settings"));
    expect(await ui.findByText("System settings are not opened in previews.")).toBeTruthy();
    expect(settings).not.toHaveBeenCalled();
    expect(ImagePicker.requestCameraPermissionsAsync).not.toHaveBeenCalled();
    expect(ImagePicker.launchCameraAsync).not.toHaveBeenCalled();
  } finally { settings.mockRestore(); }
});

test("J9.5 offline Photos draft survives reconnect and is sent online", async () => {
  const ui = await home("offline");
  await pick(ui, "Photos");
  await waitFor(() => expect(ui.getByLabelText("Remove sample-landscape.png")).toBeTruthy());
  expect(ui.getByLabelText("Send")).toBeDisabled();
  await fireEvent.press(ui.getByText("Retry"));
  expect(ui.getByLabelText("Send")).toBeDisabled();
  await ui.advance(3400);
  expect(ui.getByLabelText("Send")).toBeEnabled();
  await fireEvent.press(ui.getByLabelText("Send"));
  expect(ui.source.getState().thread.at(-1)).toMatchObject({ kind: "user", text: "", attachments: expect.any(Array) });
});
test("J9.6 attachment-only sends, dedupes and per-thread drafts survive navigation", async () => {
  const ui = await home("first-run");
  await pick(ui, "Photos");
  await waitFor(() => expect(ui.getByLabelText("Remove sample-landscape.png")).toBeTruthy());
  await pick(ui, "Photos");
  expect(ImagePicker.launchImageLibraryAsync).not.toHaveBeenCalled();
  expect(ui.getAllByLabelText("Remove sample-landscape.png")).toHaveLength(1);
  expect(ui.getByLabelText("Send")).toBeEnabled();
  await fireEvent.press(ui.getByLabelText("Remove sample-landscape.png"));
  expect(ui.getByLabelText("Send")).toBeDisabled();
  await pick(ui, "Photos");
  await waitFor(() => expect(ui.getByLabelText("Remove sample-landscape.png")).toBeTruthy());
  // First-run has no fixture tasks, so create one through the source.
  await act(async () => ui.source.dispatch({ type: "new-task", text: "Read draft isolation", withContext: false }));
  const id = ui.source.getState().tasks[0].id;
  await act(async () => ui.navigation.navigate("Task", { id }));
  expect(ui.queryByLabelText("Remove sample-landscape.png")).toBeNull();
  await fireEvent.changeText(ui.getByLabelText("Message this side chat"), "Task only");
  await fireEvent.press(ui.getByLabelText("Home"));
  expect(ui.getByLabelText("Remove sample-landscape.png")).toBeTruthy();
  expect(ui.getByLabelText("Message Mini")).toHaveDisplayValue("");
  await fireEvent.press(ui.getByLabelText("Send"));
  expect(ui.source.getState().thread.at(-1)).toMatchObject({ kind: "user", text: "", attachments: expect.any(Array) });
  await act(async () => ui.navigation.navigate("Task", { id }));
  expect(ui.getByLabelText("Message this side chat")).toHaveDisplayValue("Task only");
});
test.each(["Allow once", "Always for Field Notes", "Deny"])("J9.9 %s fires one light impact", async label => {
  const ui = await home();
  await fireEvent.press(ui.getByText(label));
  expect(Haptics.impactAsync).toHaveBeenCalledTimes(1);
  expect(Haptics.impactAsync).toHaveBeenCalledWith(Haptics.ImpactFeedbackStyle.Light);
});
test("J9.9 Send, porto answer and long press have the specified haptic, and demo Share stays local", async () => {
  const ui = await home();
  await fireEvent.changeText(ui.getByLabelText("Message Mini"), "Share my whole message");
  await fireEvent.press(ui.getByLabelText("Send"));
  expect(Haptics.impactAsync).toHaveBeenCalledTimes(1);
  expect(Haptics.impactAsync).toHaveBeenLastCalledWith(Haptics.ImpactFeedbackStyle.Light);
  await fireEvent(ui.getByText("Share my whole message"), "longPress");
  expect(Haptics.impactAsync).toHaveBeenCalledTimes(2);
  expect(Haptics.impactAsync).toHaveBeenLastCalledWith(Haptics.ImpactFeedbackStyle.Medium);
  const share = jest.spyOn(Share, "share").mockResolvedValue({ action: Share.sharedAction });
  try {
    await fireEvent.press(await ui.findByText("Share"));
    expect(await ui.findByText("Share preview · no system action")).toBeTruthy();
    expect(share).not.toHaveBeenCalled();
  } finally { share.mockRestore(); }
  await act(async () => ui.navigation.navigate("Task", { id: "porto" }));
  await fireEvent.press(ui.getByLabelText(/^Answer 1:/));
  expect(Haptics.impactAsync).toHaveBeenCalledTimes(3);
  expect(Haptics.impactAsync).toHaveBeenLastCalledWith(Haptics.ImpactFeedbackStyle.Light);
});
test("J9.10 task Photo close returns to the same reading position", async () => {
  const ui = await home();
  await act(async () => {
    ui.source.dispatch({ type: "send", taskId: "porto", text: "", attachments: images.map(i => ({ uri: i.uri, name: i.fileName, mimeType: i.mimeType })) });
    ui.navigation.navigate("Task", { id: "porto" });
  });
  const list = ui.getByTestId("task-thread");
  await fireEvent(list, "scrollBeginDrag", { nativeEvent: {} });
  await fireEvent.scroll(list, { nativeEvent: { contentOffset: { y: 100 }, layoutMeasurement: { height: 800 }, contentSize: { height: 2200 } } });
  await fireEvent.press(ui.getByRole("button", { name: "View photo1.png" }));
  expect(ui.navigation.getCurrentRoute()).toMatchObject({ name: "Photo", params: { index: 1 } });
  await fireEvent.press(ui.getByLabelText("Close photo"));
  expect(ui.navigation.getCurrentRoute()).toMatchObject({ name: "Task", params: { id: "porto" } });
  expect(ui.getByLabelText("Jump to latest")).toBeTruthy();
});
// Defects: scrolling away from the thread's end shrinks the composer or hides its Stop, or Jump to latest stays up after it.
test("J9.7 a scrolled-away thread keeps the full composer with Stop, and Jump returns to the end", async () => {
  const ui = await home("working");
  const list = ui.getByTestId("main-thread");
  await fireEvent(list, "scrollBeginDrag", { nativeEvent: {} });
  await fireEvent.scroll(list, { nativeEvent: { contentOffset: { y: 600 }, layoutMeasurement: { height: 800 }, contentSize: { height: 2200 } } });
  expect(ui.getByLabelText("Stop")).toBeTruthy();
  expect(ui.source.getState().release).toBe("running");
  await fireEvent.press(ui.getByLabelText("Jump to latest"));
  expect(ui.queryByLabelText("Jump to latest")).toBeNull();
});
