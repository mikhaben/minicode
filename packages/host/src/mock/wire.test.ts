import { afterEach, expect, it } from "vitest";
import { recordedFixtures, wire } from "./wire";
import { validateRecordedFixtures } from "./validate.testHelpers";

afterEach(() => { recordedFixtures.length = 0; });
it("reports a malformed generated fixture with its supplied source", () => {
  wire("DirEntry", { path: "/generated/file.ts", name: "file.ts", isDir: "wrong", ignored: false } as never, "stress-file-generator");
  expect(validateRecordedFixtures()).toEqual(["stress-file-generator: DirEntry /isDir: must be boolean"]);
});
