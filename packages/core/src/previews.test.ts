import { describe, expect, it } from "vitest";
import { notePreview, previewLines, snippetAround } from "./previews";

describe("previewLines", () => {
  it("strips markers and collapses blank lines", () => {
    const text = "# Heading\n\n- **first** point\n\n2) second point\n";
    expect(previewLines(text, 2)).toEqual(["Heading", "first point"]);
  });

  it("skips fenced code and rules", () => {
    const text = "---\n```ts\nconst a = 1;\n```\nAfter the code.";
    expect(previewLines(text, 2)).toEqual(["After the code."]);
  });

  it("stops at the line budget", () => {
    expect(previewLines("a\nb\nc", 2)).toEqual(["a", "b"]);
  });
});

describe("snippetAround", () => {
  it("keeps a short string", () => {
    expect(snippetAround("hello world", "hello")).toBe("hello world");
  });

  it("trims around a later match", () => {
    const text = `${"alpha ".repeat(20)}sidebar chips ${"omega ".repeat(20)}`;
    const snippet = snippetAround(text, "sidebar");
    expect(snippet.startsWith("…")).toBe(true);
    expect(snippet).toContain("sidebar chips");
  });
});

describe("notePreview", () => {
  it("skips the title heading", () => {
    expect(notePreview("# Auth\n\nKeep it global.", "Auth")).toBe(
      "Keep it global.",
    );
  });
});
