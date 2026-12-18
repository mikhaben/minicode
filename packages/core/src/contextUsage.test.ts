import { describe, expect, it } from "vitest";
import {
  contextPercent,
  contextRatio,
  contextTooltip,
  formatTokens,
} from "./contextUsage";

describe("contextRatio", () => {
  it("divides used by the window", () => {
    expect(contextRatio({ used: 128_000, window: 256_000 })).toBe(0.5);
  });

  it("has no ratio without a window", () => {
    expect(contextRatio({ used: 128_000 })).toBeNull();
    expect(contextRatio(undefined)).toBeNull();
  });

  it("clamps a window overrun to full rather than overflowing the ring", () => {
    expect(contextRatio({ used: 300_000, window: 256_000 })).toBe(1);
  });

  it("rejects nonsense readings", () => {
    expect(contextRatio({ used: -5, window: 100 })).toBeNull();
    expect(contextRatio({ used: 10, window: 0 })).toBeNull();
  });
});

describe("contextPercent", () => {
  it("rounds to whole percent", () => {
    expect(contextPercent({ used: 176_000, window: 256_000 })).toBe(69);
  });
});

describe("formatTokens", () => {
  it("keeps small counts exact", () => {
    expect(formatTokens(0)).toBe("0");
    expect(formatTokens(980)).toBe("980");
  });

  it("abbreviates thousands and millions", () => {
    expect(formatTokens(1_000)).toBe("1K");
    expect(formatTokens(1_500)).toBe("1.5K");
    expect(formatTokens(176_000)).toBe("176K");
    expect(formatTokens(1_000_000)).toBe("1M");
    expect(formatTokens(1_200_000)).toBe("1.2M");
  });
});

describe("contextTooltip", () => {
  it("reads like the composer hover", () => {
    expect(contextTooltip({ used: 176_000, window: 256_000 })).toEqual({
      headline: "69% context used",
      detail: "176K / 256K tokens",
    });
  });

  it("omits the denominator when the window is unknown", () => {
    expect(contextTooltip({ used: 176_000 })).toEqual({
      headline: "Context used",
      detail: "176K tokens",
    });
  });
});
