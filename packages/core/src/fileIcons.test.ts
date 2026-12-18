import { expect, it } from "vitest";
import { compoundExtensions, fileIconName } from "./fileIcons";

const known = new Set(["typescript", "react_ts", "nodejs", "readme", "json", "rust", "document"]);

it("lists compound extensions longest first and keeps a leading dot in the name", () => {
  expect(compoundExtensions("a.d.ts")).toEqual(["d.ts", "ts"]);
  expect(compoundExtensions(".env.local")).toEqual(["local"]);
  expect(compoundExtensions("Makefile")).toEqual([]);
});

it("picks a known icon by name, prefix, then extension", () => {
  expect(fileIconName("src/app/Main.TSX", known)).toBe("react_ts");
  expect(fileIconName("types/a.d.ts", known)).toBe("typescript");
  expect(fileIconName("pkg/package.json", known)).toBe("nodejs");
  expect(fileIconName("README.md", known)).toBe("readme");
  expect(fileIconName("Cargo.toml", known)).toBe("document");
  expect(fileIconName("notes", known)).toBe("document");
});
