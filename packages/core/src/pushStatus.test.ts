import { expect, it } from "vitest";
import { pushAttention, pushErrorText, pushRow } from "./pushStatus";

// Defect: an Expo code this build doesn't know renders as a blank failure.
it("names a known and an unknown Expo refusal", () => {
  expect(pushErrorText("InvalidCredentials")).toBe("Expo rejected this app’s push credentials");
  expect(pushErrorText("SomethingNew")).toBe("Expo refused the last alert: SomethingNew");
});

// Plan, Edge cases. Defect: a row hides what stops the alert, or claims On for a machine that hasn't answered.
it.each([
  [{ status: "offline" as const, on: false, refused: "x" }, { kind: "offline", word: "Offline" }],
  [{ status: "reconnecting" as const }, { kind: "connecting", word: "Reconnecting…" }],
  [{ status: "online" as const, on: true, refused: "method not found" }, { kind: "refused", word: "Not registered on Mac: method not found" }],
  [{ status: "online" as const }, { kind: "loading", word: "" }],
  [{ status: undefined, on: false, refused: "x" }, { kind: "loading", word: "" }],
  [{ status: "online" as const, on: false, lastError: "InvalidCredentials" }, { kind: "off", word: "Off on Mac" }],
  [{ status: "online" as const, on: true, lastError: "InvalidCredentials" }, { kind: "expo", word: "Expo rejected this app’s push credentials" }],
  [{ status: "online" as const, on: true, lastError: null }, { kind: "on", word: "" }],
])("%#", (input, expected) => {
  expect(pushRow({ name: "Mac", ...input })).toMatchObject(expected);
});

// Mock 01's dot. Defect: a connecting machine flashes a warning at every launch, or an offline one outranks a failure.
it("the Settings row's dot is the worst fault", () => {
  const row = (input: Parameters<typeof pushRow>[0]) => pushRow(input);
  const on = row({ name: "A", status: "online", on: true });
  expect(pushAttention([on, row({ name: "B", status: "connecting" })])).toBeUndefined();
  expect(pushAttention([on, row({ name: "B", status: "offline" })])).toBe("idle");
  expect(pushAttention([row({ name: "B", status: "offline" }), row({ name: "C", status: "online", on: false })])).toBe("warn");
  expect(pushAttention([row({ name: "C", status: "online", on: false }), row({ name: "D", status: "online", refused: "no" })])).toBe("bad");
});
