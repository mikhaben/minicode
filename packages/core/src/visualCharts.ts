import type { ChartBlock, Meter, StatTile, Trend } from "@minicode/protocol";
import { seriesHues, visualHue, type VisualHue } from "./visuals";

export type VisualScale = { max: number; ticks: number[] };

const TICKS_AIMED = 4;
const NICE_STEPS = [1, 2, 2.5, 5, 10];

export function niceScale(top: number): VisualScale {
  if (!Number.isFinite(top) || top <= 0) return { max: TICKS_AIMED, ticks: [0, 1, 2, 3, 4] };
  const raw = top / TICKS_AIMED;
  const power = 10 ** Math.floor(Math.log10(raw));
  const candidate = (NICE_STEPS.find(nice => raw / power <= nice) ?? 10) * power;
  let step = raw;
  let count = TICKS_AIMED;
  let max = top;
  if (Number.isFinite(candidate) && candidate > 0) {
    const steps = Math.min(5, Math.max(1, Math.ceil(top / candidate - 1e-9)));
    const rounded = steps * candidate;
    if (Number.isFinite(rounded)) {
      step = candidate;
      count = steps;
      max = rounded;
    }
  }
  return {
    max,
    ticks: Array.from({ length: count + 1 }, (_, index) => {
      const value = index === count ? max : index * step;
      return Math.abs(value) < 1e9 ? Math.round(value * 1e6) / 1e6 : value;
    }),
  };
}

function finiteNonNeg(value: number): number {
  return Number.isFinite(value) && value > 0 ? value : 0;
}

function roundHalfAway(value: number, decimals: number): number {
  if (!Number.isFinite(value)) return 0;
  const scale = 10 ** decimals;
  const rounded = Math.round(Math.abs(value) * scale) / scale;
  return rounded === 0 ? 0 : Math.sign(value) * rounded;
}

function trimmed(value: number, decimals: number): string {
  const text = roundHalfAway(value, decimals).toFixed(decimals);
  return text.includes(".") ? text.replace(/0+$/, "").replace(/\.$/, "") : text;
}

export function shortNumber(value: number): string {
  if (!Number.isFinite(value)) return "0";
  const magnitude = Math.abs(value);
  if (magnitude >= 1e6) return `${trimmed(value / 1e6, 1)}M`;
  if (magnitude >= 1e3) return `${trimmed(value / 1e3, magnitude < 1e4 ? 1 : 0)}K`;
  return trimmed(value, 1);
}

export function valueText(value: number, unit?: string | null): string {
  const safe = Number.isFinite(value) ? value : 0;
  const number = Math.abs(safe) >= 1e4 ? shortNumber(safe) : trimmed(safe, 2);
  const shown = unit?.trim();
  if (!shown) return number;
  return /^[\p{L}\p{N}]/u.test(shown) ? `${number} ${shown}` : `${number}${shown}`;
}

export function shareText(value: number, total: number): string {
  return Number.isFinite(value) && Number.isFinite(total) && total > 0 ? `${trimmed(value / total * 100, 0)}%` : "";
}

export function fraction(value: number, max: number): number {
  return Number.isFinite(value) && Number.isFinite(max) && max > 0 ? Math.min(1, Math.max(0, value / max)) : 0;
}

export function labelEvery(count: number, width: number, room: number): number {
  if (count === 0 || width <= 0) return 1;
  const fits = Math.max(1, Math.floor(width / room));
  return Math.max(1, Math.ceil(count / fits));
}

export function labelled(index: number, count: number, every: number): boolean {
  return index % every === 0 || (index + 1 === count && index % every >= Math.ceil(every / 2));
}

export function chartHues(chart: Pick<ChartBlock, "series">): VisualHue[] {
  return seriesHues(chart.series.map(series => visualHue(series.color)));
}

export const VISUAL_CHART = {
  height: 210, left: 40, top: 14, bottom: 26, lineRight: 10, referenceRoom: 92, barMax: 24, groupedMax: 18,
  markGap: 2, barRadius: 4, labelRoom: 56, endLabelRoom: 84, areaOpacity: 0.12,
} as const;

export type PlotLabel = { text: string; x: number; anchor: "start" | "middle" | "end" };
export type PlotBar = { series: number; x: number; y: number; width: number; height: number; radius: number };
export type PlotLine = { series: number; points: { x: number; y: number }[] };
export type PlotReference = { y: number; from: number; to: number; text: string; textX: number; textY: number };
export type AxisPlot = {
  kind: "bars" | "line" | "area";
  empty: boolean;
  baseline: number;
  right: number;
  ticks: { value: number; y: number; text: string }[];
  labels: PlotLabel[];
  bars: PlotBar[];
  lines: PlotLine[];
  reference?: PlotReference;
};

function plotEmpty(chart: ChartBlock): boolean {
  return chart.labels.length === 0 || chart.series.length === 0 || chart.series.every(series => series.values.length === 0);
}

function scaleTop(chart: ChartBlock, kind: AxisPlot["kind"], stacked: boolean): number {
  const count = chart.labels.length;
  const top = kind === "bars" && stacked
    ? Math.max(0, ...Array.from({ length: count }, (_, index) => chart.series.reduce((sum, series) => sum + finiteNonNeg(series.values[index] ?? 0), 0)))
    : Math.max(0, ...chart.series.flatMap(series => series.values.slice(0, count).map(finiteNonNeg)));
  return chart.reference ? Math.max(top, finiteNonNeg(chart.reference.value)) : top;
}

export function referenceBeside(width: number): boolean {
  return width - VISUAL_CHART.left >= 5 * VISUAL_CHART.referenceRoom;
}

export function axisPlot(chart: ChartBlock, width: number): AxisPlot {
  const C = VISUAL_CHART;
  const kind: AxisPlot["kind"] = chart.type === "line" ? "line" : chart.type === "area" ? "area" : "bars";
  const stacked = !!chart.stacked && chart.series.length > 1;
  const empty = plotEmpty(chart);
  const validReference = chart.reference && Number.isFinite(chart.reference.value) && chart.reference.value >= 0 ? chart.reference : undefined;
  const beside = kind === "bars" && !!validReference && !empty && referenceBeside(width);
  const right = kind === "bars" ? (beside ? C.referenceRoom : 0) : C.lineRight;
  const plotHeight = C.height - C.top - C.bottom;
  const baseline = C.top + plotHeight;
  const span = Math.max(0, width - right - C.left);
  if (span < 1) {
    return { kind, empty, baseline, right, ticks: [], labels: [], bars: [], lines: [] };
  }
  const scale = empty ? { max: 4, ticks: [] } : niceScale(scaleTop(chart, kind, stacked));
  const y = (value: number) => C.top + plotHeight - finiteNonNeg(value) / scale.max * plotHeight;
  const count = empty ? 0 : chart.labels.length;
  const band = span / Math.max(1, count);
  const x = (index: number) => kind === "bars" ? C.left + band * index + band / 2
    : count < 2 ? C.left + span / 2 : C.left + span / (count - 1) * index;
  const every = labelEvery(count, span, C.labelRoom);
  const first = x(0), last = x(Math.max(0, count - 1));
  const labels: PlotLabel[] = [];
  for (let index = 0; index < count; index++) {
    if (!labelled(index, count, every)) continue;
    const at = x(index), inner = index > 0 && index + 1 < count;
    if (kind !== "bars" && inner && (at - first < C.endLabelRoom || last - at < C.endLabelRoom)) continue;
    const anchor = kind !== "bars" && count > 1 && index === 0 ? "start" : kind !== "bars" && count > 1 && index + 1 === count ? "end" : "middle";
    labels.push({ text: chart.labels[index], x: at, anchor });
  }
  const bars: PlotBar[] = [];
  const lines: PlotLine[] = [];
  const shown = chart.series.length;
  if (kind === "bars") {
    for (let index = 0; index < count; index++) {
      const center = x(index);
      if (stacked) {
        const w = Math.max(1, Math.min(C.barMax, band * 0.56));
        let topLayer = -1;
        for (let layer = shown - 1; layer >= 0; layer--) {
          if (finiteNonNeg(chart.series[layer].values[index] ?? 0) > 0) {
            topLayer = layer;
            break;
          }
        }
        let below = 0;
        chart.series.forEach((series, layer) => {
          const value = finiteNonNeg(series.values[index] ?? 0);
          if (value <= 0) return;
          const top = y(below + value), bottom = y(below);
          bars.push({ series: layer, x: center - w / 2, y: top, width: w, height: Math.max(0, bottom - top - (below > 0 ? C.markGap : 0)), radius: layer === topLayer ? C.barRadius : 0 });
          below += value;
        });
      } else if (shown > 1) {
        const gap = shown + (shown - 1) * C.markGap > band * 0.85 ? 0 : C.markGap;
        const available = Math.max(0.5, band * 0.8 - (shown - 1) * gap);
        const w = Math.max(0.5, Math.min(C.groupedMax, available / shown));
        const group = shown * w + (shown - 1) * gap;
        chart.series.forEach((series, at) => {
          const top = y(series.values[index] ?? 0);
          bars.push({ series: at, x: center - group / 2 + at * (w + gap), y: top, width: w, height: baseline - top, radius: C.barRadius });
        });
      } else if (shown === 1) {
        const w = Math.max(1, Math.min(C.barMax, band * 0.5));
        const top = y(chart.series[0].values[index] ?? 0);
        bars.push({ series: 0, x: center - w / 2, y: top, width: w, height: baseline - top, radius: C.barRadius });
      }
    }
  } else {
    chart.series.forEach((series, at) => {
      lines.push({ series: at, points: series.values.slice(0, count).map((value, index) => ({ x: x(index), y: y(value) })) });
    });
  }
  const reference = validReference && !empty ? (() => {
    const at = y(validReference.value);
    return beside
      ? { y: at, from: C.left, to: width - C.referenceRoom + 6, text: validReference.label, textX: width - C.referenceRoom + 12, textY: at + 4 }
      : { y: at, from: C.left, to: width - right, text: validReference.label, textX: C.left + 6, textY: at - 6 < C.top + 8 ? at + 14 : at - 6 };
  })() : undefined;
  return {
    kind, empty, baseline, right,
    ticks: scale.ticks.map(value => ({ value, y: y(value), text: shortNumber(value) })),
    labels, bars, lines, ...(reference ? { reference } : {}),
  };
}

export function sparkPoints(values: readonly number[], width: number, height: number): { x: number; y: number }[] {
  const finite = values.filter(Number.isFinite);
  if (finite.length < 2) return [];
  const low = Math.min(...finite), high = Math.max(...finite);
  const span = high > low ? high - low : 1;
  const last = Math.max(1, finite.length - 1);
  return finite.map((value, index) => ({ x: index / last * (width - 4) + 2, y: height - 3 - (value - low) / span * (height - 6) }));
}

export type StatMeaning = "good" | "bad" | "plain";

export function statMeaning(tile: Pick<StatTile, "trend" | "upIsGood">): StatMeaning {
  const riseIsGood = tile.upIsGood ?? true;
  if (tile.trend === "up") return riseIsGood ? "good" : "bad";
  if (tile.trend === "down") return riseIsGood ? "bad" : "good";
  return "plain";
}

export function trendArrow(trend: Trend | null | undefined): string {
  return trend === "up" ? "▲ " : trend === "down" ? "▼ " : "";
}

export type MeterState = { fill: "bad" | "warn" | VisualHue; tinted: boolean; fraction: number; mark?: number; reading: string };

export function meterState(meter: Meter): MeterState {
  const validMax = Number.isFinite(meter.max) && meter.max > 0;
  const value = finiteNonNeg(meter.value);
  const max = validMax ? meter.max : 0;
  const mark = meter.mark != null && validMax && Number.isFinite(meter.mark) && meter.mark >= 0 ? meter.mark : undefined;
  const over = validMax && value > max;
  const pastMark = mark !== undefined && value > mark;
  return {
    fill: over ? "bad" : pastMark ? "warn" : visualHue(meter.color) ?? "accent",
    tinted: over || pastMark,
    fraction: fraction(value, max),
    ...(mark !== undefined ? { mark: fraction(mark, max) } : {}),
    reading: meter.text ?? shareText(value, max),
  };
}

export type RankRow = { name: string; segments: { series: number; fraction: number }[]; reading: string };

export function rankRows(chart: ChartBlock): { stacked: boolean; rows: RankRow[] } {
  const value = (series: number, row: number) => finiteNonNeg(chart.series[series]?.values[row] ?? 0);
  const stacked = !!chart.stacked && chart.series.length > 1;
  const total = (row: number) => chart.series.reduce((sum, _, series) => sum + value(series, row), 0);
  const max = Math.max(0, ...chart.labels.map((_, row) => stacked ? total(row) : Math.max(0, ...chart.series.map((_, series) => value(series, row)))));
  const rows = chart.labels.map((name, row) => ({
    name,
    segments: chart.series.map((_, series) => ({ series, fraction: fraction(value(series, row), max) })),
    reading: valueText(stacked ? total(row) : chart.series.length ? value(0, row) : 0, chart.unit),
  }));
  return { stacked, rows };
}

export type DonutPart = { name: string; value: number; hue: VisualHue; share: string; text: string };

export function donutParts(chart: ChartBlock): { parts: DonutPart[]; total: number } {
  const series = chart.series[0];
  const hues = seriesHues(chart.labels.map((_, index) => visualHue(series?.sliceColors?.[index])));
  const values = chart.labels.map((_, index) => finiteNonNeg(series?.values[index] ?? 0));
  const total = values.reduce((sum, value) => sum + value, 0);
  return {
    total,
    parts: chart.labels.map((name, index) => ({ name, value: values[index], hue: hues[index], share: shareText(values[index], total), text: valueText(values[index], chart.unit) })),
  };
}

export const DONUT_START = -Math.PI / 2;

export function donutArcs(values: readonly number[], center: number, outer: number, inner: number): { index: number; path: string }[] {
  if (!Number.isFinite(center) || !Number.isFinite(outer) || !Number.isFinite(inner) || outer <= 0 || inner <= 0) return [];
  const shown = values.map((value, index) => ({ value: finiteNonNeg(value), index })).filter(part => part.value > 0);
  const total = shown.reduce((sum, part) => sum + part.value, 0);
  if (total <= 0) return [];
  const at = (radius: number, angle: number) => `${(center + radius * Math.cos(angle)).toFixed(2)} ${(center + radius * Math.sin(angle)).toFixed(2)}`;
  if (shown.length === 1) {
    const ring = (radius: number, sweep: 0 | 1) => `M${at(radius, 0)}A${radius} ${radius} 0 1 ${sweep} ${at(radius, Math.PI)}A${radius} ${radius} 0 1 ${sweep} ${at(radius, 0)}Z`;
    return [{ index: shown[0].index, path: ring(outer, 1) + ring(inner, 0) }];
  }
  const outerGap = 2 / outer, innerGap = 2 / inner;
  let start = DONUT_START;
  return shown.map(part => {
    const sweep = part.value / total * Math.PI * 2;
    const [a0, a1] = [start + outerGap / 2, start + sweep - outerGap / 2];
    const [b0, b1] = [start + innerGap / 2, start + sweep - innerGap / 2];
    start += sweep;
    const large = sweep - outerGap > Math.PI ? 1 : 0;
    const path = a1 > a0 && b1 > b0
      ? `M${at(outer, a0)}A${outer} ${outer} 0 ${large} 1 ${at(outer, a1)}L${at(inner, b1)}A${inner} ${inner} 0 ${large} 0 ${at(inner, b0)}Z`
      : "";
    return { index: part.index, path };
  }).filter(arc => arc.path);
}
