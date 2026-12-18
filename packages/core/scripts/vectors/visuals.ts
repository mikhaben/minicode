import { shareText, shortNumber, valueText } from "../../src/visualCharts";
import { decodeSvgEntities, seriesHues, SVG_ATTRIBUTES, SVG_ELEMENTS, SVG_TEXT_PARENTS, svgAttributeDrawable, svgAttributeDrawn, svgElementDrawn, svgTextDrawnIn, visualColor, visualHue, type VisualGround } from "../../src/visuals";

const ACCENTS = ["#3ef0b1", "#08875c"];
const NAMED = ["blue", "violet", "pink", "red", "amber", "green"];
const GROUNDS: VisualGround[] = ["dark", "light"];

const colorInputs = [
  ...GROUNDS.flatMap(ground => [
    ...ACCENTS.map(accent => ({ name: "accent", accent, ground })),
    ...NAMED.map(name => ({ name, accent: ACCENTS[0], ground })),
  ]),
  ...["teal", "Blue", ""].map(name => ({ name, accent: ACCENTS[0], ground: "dark" as const })),
];

const seriesInputs: (string | null)[][] = [
  [null, null, null],
  [null, "accent", null],
  ["green", null, "blue", null],
  Array.from({ length: 8 }, () => null),
  [],
];

type NumberInput =
  | { rule: "short"; value: number }
  | { rule: "value"; value: number; unit: string | null }
  | { rule: "share"; value: number; total: number };

const numberInputs: NumberInput[] = [
  ...[2.25, -2.25, 0.25, 7.26, -0.04, 999.96, 2250, -2250, 2500, 9999.6, 12_500, 25_000, 1_240_000, 1_250_000, -1_250_000].map(value => ({ rule: "short" as const, value })),
  ...([[0.125, null], [-0.125, null], [2.375, null], [8.3, "ms"], [71, "%"], [572, "€"], [4, null], [0.125, "s"], [21.5, "°C"], [3, "µs"], [12_500, "tokens"], [1_250_000, "€"], [7.5, "  "]] as const).map(([value, unit]) => ({ rule: "value" as const, value, unit })),
  ...[[1, 8], [3, 8], [1, 400], [212, 200], [5, 0]].map(([value, total]) => ({ rule: "share" as const, value, total })),
];

const numberText = (input: NumberInput) => input.rule === "short" ? shortNumber(input.value) : input.rule === "value" ? valueText(input.value, input.unit) : shareText(input.value, input.total);

type MarkupInput = { list: "elements" | "attributes" | "textParents" } | { element: string } | { text: string } | { drawable: string } | { textParent: string } | { attribute: string; value: string };

const markupInputs: MarkupInput[] = [
  { list: "elements" }, { list: "attributes" }, { list: "textParents" },
  ...["stroke-width", "strokeWidth", "xlinkHref", "xlink:href", "xlink-href", "viewBox", "ID", "ref", "key", "onPress", "className", "class", "xmlns", "children", "dangerouslySetInnerHTML"].map(drawable => ({ drawable })),
  ...["text", "tspan", "g", "svg", "rect", "title", "desc"].map(textParent => ({ textParent })),
  ...["svg", "g", "use", "text", "linearGradient", "image", "foreignObject", "script", "style", "a", "animate", "set", "feImage", "SVG", "svg:rect", "Use"].map(element => ({ element })),
  ...["a &lt; b &#x2192;", "a &lt; b &amp; c &#x2192;", "&#65;&#x42;&quot;&apos;&gt;", "plain", "&nbsp;", "a & b", "&#xD800;", "&#x110000;", "&#x;", "&#xZZ;"].map(text => ({ text })),
  ...[
    ["fill", "url(#g)"], ["fill", "url( 'file:///etc/hosts' )"], ["fill", "url(https://tracker.invalid/p)"], ["style", 'fill:url("http://x")'],
    ["href", "#a"], ["href", "https://tracker.invalid/p.png?d=secret"], ["xlinkHref", "#a"], ["xlinkHref", "file:///etc/hosts"],
    ["xlink:href", "https://x"], ["x:href", "https://x/a.svg#b"], ["onLoad", "x()"], ["onclick", "x"], ["fill", "JavaScript:x"],
    ["style", "@import url(x)"], ["width", "expression(1)"], ["offset", "0"], ["opacity", ".5"], ["id", "a"], ["fill", "var(--accent)"],
  ].map(([attribute, value]) => ({ attribute, value })),
];

const LISTS = { elements: SVG_ELEMENTS, attributes: SVG_ATTRIBUTES, textParents: SVG_TEXT_PARENTS };

const markupOutput = (input: MarkupInput) =>
  "list" in input ? [...LISTS[input.list]] : "drawable" in input ? svgAttributeDrawable(input.drawable) : "textParent" in input ? svgTextDrawnIn(input.textParent) : "element" in input ? svgElementDrawn(input.element) : "text" in input ? decodeSvgEntities(input.text) : svgAttributeDrawn(input.attribute, input.value);

const file = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

export const VISUAL_VECTORS: Record<string, () => string> = {
  "visuals/colors": () => file(colorInputs.map(input => {
    const hue = visualHue(input.name);
    return { input, output: hue ? visualColor(hue, input.accent, input.ground) : null };
  })),
  "visuals/numbers": () => file(numberInputs.map(input => ({ input, output: numberText(input) }))),
  "visuals/svg-markup": () => file(markupInputs.map(input => ({ input, output: markupOutput(input) }))),
  "visuals/series": () => file(seriesInputs.map(picked => ({
    input: { picked },
    output: seriesHues(picked.map(name => visualHue(name))),
  }))),
};
