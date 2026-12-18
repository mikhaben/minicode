import { expect, it } from "vitest";
import { turnMetricsSummary } from "./turnMetrics";

it("summarizes cache hits, output speed and token counts", () => {
  expect(turnMetricsSummary(
    { inputTokens: 10, outputTokens: 1800, cacheReadTokens: 160_300, cacheHitPercent: 85.6 },
    1800 / 87 * 1000,
  )).toEqual({ headline: "Cache hit 86% · Output 87 tok/s", detail: "10 input · 1.8K output · 160.3K cached" });
});

it("falls back to a plain headline and hides an empty turn", () => {
  expect(turnMetricsSummary({ inputTokens: 980 }, null)).toEqual({ headline: "Turn tokens", detail: "980 input" });
  expect(turnMetricsSummary({ inputTokens: 0, outputTokens: null })).toBeNull();
});
