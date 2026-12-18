import { isKnownComponent, type ChartBlock, type Component, type VisualBlock } from "@minicode/protocol";
import { donutParts, meterState, valueText } from "./visualCharts";

export const SPOKEN_POINTS = 12;

export function unknownBlockLine(kind: string): string {
  return `This app cannot draw a ${kind} block yet`;
}

export const NO_DATA = "No data to show";

function sentences(parts: readonly string[]): string {
  return parts.filter(Boolean).map(part => /[.!?]$/.test(part) ? part : `${part}.`).join(" ");
}

function spokenList(items: readonly string[]): string {
  const said = items.slice(0, SPOKEN_POINTS).join(", ");
  return items.length > SPOKEN_POINTS ? `${said}, and ${items.length - SPOKEN_POINTS} more` : said;
}

function chartLine(chart: ChartBlock): string {
  if (chart.type === "unknown") return unknownBlockLine("chart");
  if (chart.type === "donut") {
    const { parts, total } = donutParts(chart);
    return total > 0 ? spokenList(parts.map(part => `${part.name} ${part.text} ${part.share}`)) : NO_DATA;
  }
  if (chart.labels.length === 0 || chart.series.every(series => series.values.length === 0)) return NO_DATA;
  return chart.series.map(series => {
    const points = chart.labels.map((label, index) => `${label} ${valueText(series.values[index] ?? 0, chart.unit)}`);
    return chart.series.length > 1 ? `${series.name}: ${spokenList(points)}` : spokenList(points);
  }).join("; ");
}

export function componentSummary(component: Component): string {
  if (!isKnownComponent(component)) return unknownBlockLine(component.kind);
  switch (component.kind) {
    case "stats": return component.tiles.map(tile => [tile.label, tile.value, tile.delta].filter(Boolean).join(" ")).join("; ");
    case "meters": return component.meters.map(meter => `${meter.label} ${meterState(meter).reading}`).join("; ");
    case "chart": return chartLine(component);
    case "callout": return component.tone === "warning" ? `Warning: ${component.text}` : component.tone === "error" ? `Error: ${component.text}` : component.text;
    case "svg": return component.title ?? "";
    case "row": return sentences(component.blocks.map(componentSummary));
  }
}

export function visualSummary(visual: VisualBlock): string {
  return sentences([visual.title, ...visual.blocks.map(componentSummary)]);
}
