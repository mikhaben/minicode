import { describe, expect, it } from "vitest";
import { ACCENT_PRESETS, accentForeground, clampAppearance, DEFAULT_APPEARANCE } from "./appearance";
import { NATIVE_SHADOW } from "./scales";
import { deriveTheme } from "./tokens";

const PINK = { ...DEFAULT_APPEARANCE, accent: "#ec4899" };

describe("deriveTheme", () => {
  it("draws the default accent in content with background ink, not the old fixed blue", () => {
    const theme = deriveTheme(DEFAULT_APPEARANCE);
    expect(theme.bg).toBe("rgb(23, 23, 23)");
    expect(theme.text).toBe("rgb(235, 235, 235)");
    expect(theme.accent).toBe(theme.text);
    expect(theme.onAccent).toBe(theme.bg);
    expect(theme.accentLine).toBe("rgba(0, 0, 0, 0)");
    expect(theme.accentSoft).toBe("rgba(235, 235, 235, 0.1)");
    expect(theme.thumb).toBe(theme.bg);
    expect(theme.working).toBe("#459bf7");
  });

  it("keeps every state and the link color when an accent is picked", () => {
    const base = deriveTheme(DEFAULT_APPEARANCE);
    const pink = deriveTheme(PINK);
    expect(pink.accent).toBe("#ec4899");
    expect(pink.onAccent).toBe("#000000");
    expect(pink.thumb).toBe("#ffffff");
    for (const key of ["working", "needs", "done", "failed", "link"] as const) expect(pink[key]).toBe(base[key]);
    expect([pink.working, pink.needs, pink.done, pink.failed, pink.link]).toEqual(["#459bf7", "#fbbf24", "#34d399", "#f87171", "#38bdf8"]);
  });

  it("mixes a picked accent into the background like CSS color-mix in srgb", () => {
    const theme = deriveTheme({ hue: 222, saturation: 42, lightness: 11, accent: "#8b5cf6" });
    expect(theme.bg).toBe("rgb(16, 23, 40)");
    expect(theme.text).toBe("rgb(226, 231, 243)");
    expect(theme.fillControl).toBe("rgba(226, 231, 243, 0.1)");
    expect(theme.surfaceModal).toBe("rgba(16, 23, 40, 0.55)");
    expect(theme.accentSoft).toBe("rgb(46, 40, 89)");
  });

  it("uses the 80, 55 and 40 percent grays", () => {
    const theme = deriveTheme(DEFAULT_APPEARANCE);
    expect(theme.textSecondary).toBe("rgba(235, 235, 235, 0.8)");
    expect(theme.textTertiary).toBe("rgba(235, 235, 235, 0.55)");
    expect(theme.textFaint).toBe("rgba(235, 235, 235, 0.4)");
  });

  it("keeps a translucent state color's hue when mixed over transparent", () => {
    const theme = deriveTheme(DEFAULT_APPEARANCE);
    expect(theme.failedSoft).toBe("rgba(248, 113, 113, 0.14)");
    expect(theme.linkTint).toBe("rgba(56, 189, 248, 0.12)");
    expect(theme.needsTint).toBe("rgb(53, 45, 25)");
  });
});

it("offers seven accent presets, Red and Amber included", () => {
  expect(ACCENT_PRESETS).toEqual([
    { id: "default", color: null },
    { id: "blue", color: "#4da3f5" },
    { id: "violet", color: "#8b5cf6" },
    { id: "pink", color: "#ec4899" },
    { id: "red", color: "#ef4444" },
    { id: "amber", color: "#f59e0b" },
    { id: "green", color: "#10b981" },
  ]);
  for (const { color } of ACCENT_PRESETS) if (color) expect(accentForeground(color)).toBe("#000000");
});

describe("clampAppearance", () => {
  it("rounds into the ranges and drops a bad accent", () => {
    expect(clampAppearance({ hue: 400.4, saturation: -5, lightness: 50, accent: "#ABCDEF" })).toEqual({ hue: 360, saturation: 0, lightness: 30, accent: "#abcdef" });
    expect(clampAppearance({ hue: Number.NaN, accent: "red" })).toEqual(DEFAULT_APPEARANCE);
    expect(deriveTheme({ ...DEFAULT_APPEARANCE, lightness: 90 }).bg).toBe(deriveTheme({ ...DEFAULT_APPEARANCE, lightness: 30 }).bg);
  });
});

it("picks readable text for an accent", () => {
  expect(accentForeground("#ffffff")).toBe("#000000");
  expect(accentForeground("#111111")).toBe("#ffffff");
});

// Source: mock 01 · Quiet, phone.css:126 (slider thumb `0 1px 2px rgba(0, 0, 0, .4)`). Defect: the thumb borrows float's larger, softer lift.
it("gives the slider thumb its own tight shadow", () => {
  expect(NATIVE_SHADOW.thumb).toEqual({ shadowColor: "#000", shadowOpacity: 0.4, shadowRadius: 2, shadowOffset: { width: 0, height: 1 }, elevation: 2 });
});
