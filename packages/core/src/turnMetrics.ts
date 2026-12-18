import type { TurnMetrics } from "@minicode/protocol";

/** Whether the provider reported anything worth showing for the turn. */
export function hasTurnMetrics(metrics: TurnMetrics): boolean {
  return (
    metrics.cacheHitPercent != null ||
    (metrics.inputTokens ?? 0) > 0 ||
    (metrics.outputTokens ?? 0) > 0 ||
    (metrics.cacheReadTokens ?? 0) > 0 ||
    (metrics.cacheWriteTokens ?? 0) > 0
  );
}

/** Compact count: 980, 1.8K, 160.3K. `locale` defaults to the system's. */
export function formatMetricCount(value: number, locale?: string): string {
  return new Intl.NumberFormat(locale, {
    notation: "compact",
    maximumFractionDigits: value >= 1000 ? 1 : 0,
  }).format(Math.max(0, Math.round(value)));
}

/**
 * "Cache hit 86% · Output 87 tok/s" over "10 input · 1.8K output · 160.3K cached",
 * or null when the turn has no metrics. `elapsedMs` is how long the turn ran.
 */
export function turnMetricsSummary(
  metrics: TurnMetrics,
  elapsedMs?: number | null,
  locale?: string,
): { headline: string; detail: string } | null {
  if (!hasTurnMetrics(metrics)) return null;
  const outputRate =
    metrics.outputTokens != null && elapsedMs != null && elapsedMs > 0
      ? metrics.outputTokens / (elapsedMs / 1000)
      : undefined;
  const headline =
    [
      metrics.cacheHitPercent != null
        ? `Cache hit ${Math.round(metrics.cacheHitPercent)}%`
        : null,
      outputRate != null
        ? `Output ${formatMetricCount(outputRate, locale)} tok/s`
        : null,
    ]
      .filter(Boolean)
      .join(" · ") || "Turn tokens";
  const detail = [
    metrics.inputTokens != null
      ? `${formatMetricCount(metrics.inputTokens, locale)} input`
      : null,
    metrics.outputTokens != null
      ? `${formatMetricCount(metrics.outputTokens, locale)} output`
      : null,
    metrics.cacheReadTokens != null
      ? `${formatMetricCount(metrics.cacheReadTokens, locale)} cached`
      : null,
  ]
    .filter(Boolean)
    .join(" · ");
  return { headline, detail };
}
