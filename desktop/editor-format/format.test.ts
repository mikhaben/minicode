import { describe, expect, it } from "vitest";
import { minicodeFormat } from "./format";

describe("minicodeFormat", () => {
  it("formats TypeScript with a preserved cursor", async () => {
    const source = "const a={b:1,c:[1,2]}\nfunction f( x ){return x}\n";
    expect(await minicodeFormat("x.ts", source, 3)).toEqual({
      kind: "formatted",
      text: "const a = { b: 1, c: [1, 2] };\nfunction f(x) {\n  return x;\n}\n",
      cursor: 3,
    });
  });

  it("counts the limit in UTF-16 units, so 200,000 CJK characters still format", async () => {
    const source = `const s = "${"漢".repeat(200_000)}";\n`;
    expect((await minicodeFormat("x.ts", source, 0)).kind).toBe("formatted");
  });

  it("reports both numbers past the limit", async () => {
    expect(await minicodeFormat("x.ts", "a".repeat(524_289), 0)).toEqual({
      kind: "too-large",
      limit: 524_288,
      actual: 524_289,
    });
  });

  it("skips a syntax error and a path without a parser", async () => {
    expect(await minicodeFormat("x.ts", "const = ;", 0)).toEqual({ kind: "skipped" });
    expect(await minicodeFormat("x.rs", "fn main(){}", 0)).toEqual({ kind: "skipped" });
  });
});
