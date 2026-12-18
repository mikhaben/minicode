import { describe, expect, it } from "vitest";
import type { ChartBlock, VisualBlock } from "@minicode/protocol";
import { axisPlot, donutArcs, donutParts, fraction, labelEvery, meterState, niceScale, rankRows, shareText, shortNumber, sparkPoints, statMeaning, valueText, VISUAL_CHART } from "./visualCharts";
import { visualSummary } from "./visualSummary";
import { decodeSvgEntities, groundUnder, layered, svgAttributeDrawn, svgSize, themedSvg, withAlpha } from "./visuals";

const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const chart = (overrides: Partial<ChartBlock>): ChartBlock => ({ type: "bar", labels: DAYS, series: [{ name: "Steps", values: [8, 9, 7, 10, 9.6, 6, 9.8] }], ...overrides });

describe("visual scales and wording", () => {
  it("ticks land on one, two or five steps above the data, as the desktop draws them", () => {
    expect(niceScale(14.2).ticks).toEqual([0, 5, 10, 15]);
    expect(niceScale(8.3).max).toBe(10);
    expect(niceScale(2050).ticks).toEqual([0, 1000, 2000, 3000]);
    expect(niceScale(0).max).toBe(4);
    expect(niceScale(Number.NaN).ticks).toHaveLength(5);
  });

  it("numbers shorten like the desktop and a unit attaches by its first character", () => {
    expect(shortNumber(1_240_000)).toBe("1.2M");
    expect(shortNumber(2500)).toBe("2.5K");
    expect(shortNumber(25_000)).toBe("25K");
    expect(shortNumber(7.26)).toBe("7.3");
    expect(valueText(8.3, "ms")).toBe("8.3 ms");
    expect(valueText(71, "%")).toBe("71%");
    expect(valueText(4, null)).toBe("4");
    expect(valueText(572, "€")).toBe("572€");
  });

  it("a crowded axis labels every nth point", () => {
    expect(labelEvery(14, 660, 64)).toBe(2);
    expect(labelEvery(350, 660, 64)).toBe(35);
    expect(labelEvery(5, 660, 64)).toBe(1);
  });
});

describe("the axis plot", () => {
  it("a phone-width line chart thins its labels and keeps inner ones clear of the end labels", () => {
    const labels = Array.from({ length: 14 }, (_, index) => `Nov ${index + 1}`);
    const plot = axisPlot(chart({ type: "line", labels, series: [{ name: "Gate", values: labels.map((_, index) => 10 - index / 4) }] }), 333);
    const xs = plot.labels.map(label => label.x);
    expect(plot.labels[0]).toMatchObject({ text: "Nov 1", anchor: "start" });
    for (let index = 1; index < xs.length; index++) expect(xs[index] - xs[index - 1]).toBeGreaterThanOrEqual(VISUAL_CHART.labelRoom);
    expect(xs.every(x => x === xs[0] || x - xs[0] >= VISUAL_CHART.endLabelRoom)).toBe(true);
    const end = VISUAL_CHART.left + (333 - VISUAL_CHART.left - VISUAL_CHART.lineRight);
    expect(xs.every(x => x === xs[0] || end - x >= VISUAL_CHART.endLabelRoom)).toBe(true);
    expect(plot.labels.map(label => label.text)).toEqual(["Nov 1", "Nov 7", "Nov 10"]);
    expect(axisPlot(chart({ type: "line", labels: labels.slice(0, 7), series: [{ name: "Gate", values: [1, 2, 3, 4, 5, 6, 7] }] }), 700).labels.map(label => label.anchor)).toEqual(["start", "middle", "middle", "middle", "middle", "middle", "end"]);
  });

  it("a stacked bar reaches the tallest stack and keeps a gap between its layers", () => {
    const plot = axisPlot(chart({ stacked: true, series: [{ name: "A", values: [3, 1, 0, 0, 0, 0, 0] }, { name: "B", values: [4, 1, 0, 0, 0, 0, 0] }] }), 333);
    expect(plot.ticks[plot.ticks.length - 1].value).toBeGreaterThanOrEqual(7);
    const [lower, upper] = plot.bars.filter(bar => bar.x === plot.bars[0].x);
    expect(lower.y - (upper.y + upper.height)).toBeCloseTo(VISUAL_CHART.markGap);
    expect([lower.radius, upper.radius]).toEqual([0, VISUAL_CHART.barRadius]);
  });

  it("a reference line's label goes beside the bars only when the plot keeps room, otherwise above its line", () => {
    const reference = { value: 9, label: "Daily goal" };
    const narrow = axisPlot(chart({ reference }), 333);
    const wide = axisPlot(chart({ reference }), 700);
    expect(narrow.right).toBe(0);
    expect(narrow.reference!.textY).toBeLessThan(narrow.reference!.y);
    expect(wide.right).toBe(VISUAL_CHART.referenceRoom);
    expect(wide.reference!.textX).toBeGreaterThan(wide.reference!.to);
  });

  it("a chart with no values has no ticks, labels or marks to draw", () => {
    const plot = axisPlot(chart({ series: [{ name: "Frames", values: [] }], labels: ["Feed"] }), 333);
    expect(plot).toMatchObject({ empty: true, ticks: [], labels: [], bars: [], lines: [] });
  });
});

describe("meters, stats, ranks and donuts", () => {
  it("a meter past its mark warns and past its max goes bad, whatever colour it named", () => {
    expect(meterState({ label: "Disk", value: 96, max: 100, mark: 90, color: "blue" })).toMatchObject({ fill: "warn", tinted: true, mark: 0.9, reading: "96%" });
    expect(meterState({ label: "Window", value: 212, max: 200, text: "212 of 200" })).toMatchObject({ fill: "bad", fraction: 1, reading: "212 of 200" });
    expect(meterState({ label: "Weekly", value: 71, max: 100, color: "blue" })).toMatchObject({ fill: "blue", tinted: false });
  });

  it("a stat delta reads good or bad from its trend and whether a rise is good", () => {
    expect(statMeaning({ trend: "up" })).toBe("good");
    expect(statMeaning({ trend: "down", upIsGood: false })).toBe("good");
    expect(statMeaning({ trend: "up", upIsGood: false })).toBe("bad");
    expect(statMeaning({ trend: "flat" })).toBe("plain");
  });

  it("stacked rank rows share one scale, so a smaller total draws a shorter bar", () => {
    const { stacked, rows } = rankRows(chart({ type: "horizontalBar", labels: ["a", "b"], stacked: true, series: [{ name: "x", values: [3, 1] }, { name: "y", values: [1, 1] }] }));
    expect(stacked).toBe(true);
    expect(rows[0].segments.map(segment => segment.fraction)).toEqual([0.75, 0.25]);
    expect(rows[1].segments.map(segment => segment.fraction)).toEqual([0.25, 0.25]);
    expect(rows.map(row => row.reading)).toEqual(["4", "2"]);
  });

  it("donut slices take their named colour, the rest unused names in order, and shares round per slice", () => {
    const { parts, total } = donutParts(chart({ type: "donut", labels: ["app", "vendor", "fonts"], series: [{ name: "MB", values: [1, 2, -1], sliceColors: ["blue"] }] }));
    expect(parts.map(part => part.hue)).toEqual(["blue", "accent", "violet"]);
    expect(total).toBe(3);
    expect(parts.map(part => part.share)).toEqual(["33%", "67%", "0%"]);
  });

  it("donut arcs skip empty slices, and one slice draws a whole ring", () => {
    expect(donutArcs([1, 0, 1], 94, 84, 60).map(arc => arc.index)).toEqual([0, 2]);
    const [ring] = donutArcs([5], 94, 84, 60);
    expect(ring.path.match(/M/g)).toHaveLength(2);
  });
});

describe("svg tokens and the spoken summary", () => {
  it("exact tokens become theme colours and any other form stays as written", () => {
    const page = themedSvg('<svg viewBox="0 0 640 180"><rect fill="var(--accent)" stroke="var(--hairline )"/><path fill="var(--teal)"/></svg>', name => ({ accent: "#3ef0b1", hairline: "rgba(1, 2, 3, 0.18)" })[name]);
    expect(page).toContain('fill="#3ef0b1"');
    expect(page).toContain('stroke="var(--hairline )"');
    expect(page).toContain("var(--teal)");
    expect(svgSize("0 0 640 180")).toEqual({ width: 640, height: 180 });
    expect(svgSize("0,0,640,180")).toEqual({ width: 640, height: 180 });
    expect(svgSize("")).toBeUndefined();
    expect(svgSize(undefined)).toBeUndefined();
  });

  it("drawing text reads its entities decoded, as the daemon checked them", () => {
    expect(decodeSvgEntities("a &lt; b &#x2192;")).toBe("a < b \u2192");
    expect(decodeSvgEntities("Build &amp; test &quot;&apos;&gt; &#65;")).toBe("Build & test \"'> A");
    expect(decodeSvgEntities("&nbsp;")).toBeNull();
    expect(decodeSvgEntities("a & b")).toBeNull();
  });

  it("only same-document references are drawn", () => {
    expect(svgAttributeDrawn("xlinkHref", "#a")).toBe(true);
    expect(svgAttributeDrawn("href", "https://tracker.invalid/p.png")).toBe(false);
    expect(svgAttributeDrawn("fill", "url( 'file:///etc/x')")).toBe(false);
    expect(svgAttributeDrawn("onLoad", "x()")).toBe(false);
  });

  it("the ground under a visual decides its shades, and fading keeps the colour", () => {
    expect(groundUnder("#F5F5F2")).toBe("light");
    expect(groundUnder("rgb(23, 23, 23)")).toBe("dark");
    expect(withAlpha("#60a5fa", 0.5)).toBe("rgba(96, 165, 250, 0.5)");
    expect(withAlpha("rgba(255, 255, 255, 0.5)", 0.5)).toBe("rgba(255, 255, 255, 0.25)");
    expect(layered("rgba(255, 255, 255, 0.07)", "#17171A")).toBe("rgb(39, 39, 42)");
    expect(layered("#FFFFFF", "#17171A")).toBe("rgb(255, 255, 255)");
    expect(() => groundUnder("transparent")).toThrow('a visual\'s ground must be #rrggbb or rgb()/rgba(), got "transparent"');
  });

  it("a screen reader hears the title and each block's data in one line, and an unknown kind by name", () => {
    const visual: VisualBlock = {
      id: "v", revision: 1, title: "Week", blocks: [
        { kind: "stats", tiles: [{ label: "Steps", value: "61,240", delta: "+8%", trend: "up" }] },
        { kind: "row", blocks: [{ kind: "meters", meters: [{ label: "Disk", value: 96, max: 100 }] }, { kind: "callout", tone: "warning", text: "Over." }] },
        { kind: "chart", ...chart({ series: [{ name: "Steps", values: [1, 2] }], labels: ["Mon", "Tue"] }) },
        { kind: "table" },
      ] as VisualBlock["blocks"],
    };
    expect(visualSummary(visual)).toBe("Week. Steps 61,240 +8%. Disk 96%. Warning: Over. Mon 1, Tue 2. This app cannot draw a table block yet.");
  });

  it("broken non-finite, negative, narrow, and zero-layer parameters never produce NaN or inverted geometry", () => {
    expect(shortNumber(Number.NaN)).toBe("0");
    expect(shortNumber(Number.POSITIVE_INFINITY)).toBe("0");
    expect(valueText(Number.NaN, "ms")).toBe("0 ms");
    expect(shareText(Number.NaN, 100)).toBe("");
    expect(fraction(Number.NaN, 100)).toBe(0);
    expect(svgSize("0 0 Infinity 100")).toBeUndefined();
    expect(sparkPoints([Number.NaN, 1, Number.POSITIVE_INFINITY], 64, 22)).toEqual([]);
    expect(sparkPoints([1, Number.NaN, 5], 64, 22)).toHaveLength(2);

    const badMeter = meterState({ label: "Bad", value: Number.NaN, max: -10, mark: Number.POSITIVE_INFINITY });
    expect(badMeter).toMatchObject({ fill: "accent", tinted: false, fraction: 0, reading: "" });
    expect(badMeter.mark).toBeUndefined();

    const narrow = axisPlot(chart({ reference: { value: 9, label: "Goal" } }), 24);
    expect(narrow.bars).toEqual([]);
    expect(narrow.ticks).toEqual([]);

    const stackedWithZero = axisPlot(chart({
      stacked: true,
      labels: ["A"],
      series: [
        { name: "ZeroBottom", values: [0] },
        { name: "Middle", values: [5] },
        { name: "ZeroTop", values: [0] },
      ],
    }), 333);
    expect(stackedWithZero.bars).toHaveLength(1);
    expect(stackedWithZero.bars[0].radius).toBe(VISUAL_CHART.barRadius);
    expect(stackedWithZero.bars[0].y + stackedWithZero.bars[0].height).toBeCloseTo(stackedWithZero.baseline);

    const dirtyPlot = axisPlot(chart({
      type: "line",
      labels: ["A", "B", "C"],
      series: [{ name: "S", values: [Number.NaN, Number.POSITIVE_INFINITY, -5] }],
      reference: { value: Number.NaN, label: "Bad" },
    }), 333);
    expect(dirtyPlot.reference).toBeUndefined();
    expect(dirtyPlot.lines[0].points.every(point => Number.isFinite(point.x) && Number.isFinite(point.y))).toBe(true);

    const crowded = axisPlot(chart({
      labels: ["A", "B"],
      series: Array.from({ length: 12 }, (_, i) => ({ name: `S${i}`, values: [i + 1, 2] })),
    }), 160);
    expect(crowded.bars.every(bar => bar.width > 0 && Number.isFinite(bar.x))).toBe(true);

    expect(donutParts(chart({ type: "donut", labels: ["A", "B"], series: [{ name: "X", values: [Number.NaN, Number.POSITIVE_INFINITY] }] })).total).toBe(0);
    expect(donutArcs([Number.NaN, 10000, 1], 94, 84, 60).every(arc => !arc.path.includes("NaN"))).toBe(true);
    expect(rankRows(chart({ type: "horizontalBar", labels: ["A"], series: [{ name: "S", values: [Number.NaN] }] })).rows[0].reading).toBe("0");
    for (const extreme of [1.7e308, Number.MAX_VALUE]) {
      const scale = niceScale(extreme);
      expect(Number.isFinite(scale.max)).toBe(true);
      expect(scale.max).toBeGreaterThanOrEqual(extreme);
      expect(scale.ticks.length).toBeLessThanOrEqual(6);
      expect(scale.ticks.every(Number.isFinite)).toBe(true);
    }
  });
});
