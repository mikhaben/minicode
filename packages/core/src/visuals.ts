import type { VisualColor } from "@minicode/protocol";

export type VisualHue = "accent" | "blue" | "violet" | "pink" | "red" | "amber" | "green";
export type VisualGround = "dark" | "light";

export const VISUAL_HUES: readonly VisualHue[] = ["accent", "blue", "violet", "pink", "red", "amber", "green"];

const ON_DARK: Readonly<Record<Exclude<VisualHue, "accent">, string>> = {
  blue: "#60a5fa", violet: "#a78bfa", pink: "#f472b6", red: "#f87171", amber: "#fbbf24", green: "#34d399",
};

const ON_LIGHT: Readonly<Record<Exclude<VisualHue, "accent">, string>> = {
  blue: "#2563eb", violet: "#7c3aed", pink: "#db2777", red: "#dc2626", amber: "#b45309", green: "#059669",
};

export function visualHue(name: VisualColor | string | null | undefined): VisualHue | undefined {
  return VISUAL_HUES.find(hue => hue === name);
}

export function visualColor(hue: VisualHue, accent: string, ground: VisualGround): string {
  if (hue === "accent") return accent;
  return (ground === "dark" ? ON_DARK : ON_LIGHT)[hue];
}

export function seriesHues(picked: readonly (VisualHue | undefined)[]): VisualHue[] {
  const free = VISUAL_HUES.filter(hue => !picked.includes(hue));
  let next = 0;
  return picked.map((hue, index) => hue ?? free[next++] ?? VISUAL_HUES[index % VISUAL_HUES.length]);
}

type Rgba = { r: number; g: number; b: number; a: number };

function rgbaOf(color: string): Rgba | undefined {
  const value = color.trim();
  const hex = /^#([0-9a-f]{6})([0-9a-f]{2})?$/i.exec(value);
  if (hex) {
    const byte = (at: number) => Number.parseInt(hex[1].slice(at, at + 2), 16);
    return { r: byte(0), g: byte(2), b: byte(4), a: hex[2] ? Number.parseInt(hex[2], 16) / 255 : 1 };
  }
  const css = /^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*(?:,\s*([\d.]+)\s*)?\)$/i.exec(value);
  if (css) return { r: Number(css[1]), g: Number(css[2]), b: Number(css[3]), a: css[4] === undefined ? 1 : Number(css[4]) };
  return undefined;
}

export function groundUnder(background: string): VisualGround {
  const rgba = rgbaOf(background);
  if (!rgba) throw new Error(`a visual's ground must be #rrggbb or rgb()/rgba(), got ${JSON.stringify(background)}`);
  const lightness = (Math.max(rgba.r, rgba.g, rgba.b) + Math.min(rgba.r, rgba.g, rgba.b)) / 2 / 255;
  return lightness > 0.5 ? "light" : "dark";
}

export function withAlpha(color: string, alpha: number): string {
  const rgba = rgbaOf(color);
  if (!rgba) throw new Error(`cannot fade ${JSON.stringify(color)}: a visual's colours must be #rrggbb or rgb()/rgba()`);
  const a = Math.round(rgba.a * alpha * 1000) / 1000;
  return `rgba(${Math.round(rgba.r)}, ${Math.round(rgba.g)}, ${Math.round(rgba.b)}, ${a})`;
}

export function layered(top: string, under: string): string {
  const over = rgbaOf(top);
  const base = rgbaOf(under);
  if (!over || !base) throw new Error(`cannot layer ${JSON.stringify(top)} over ${JSON.stringify(under)}: a visual's colours must be #rrggbb or rgb()/rgba()`);
  const mix = (a: number, b: number) => Math.round(a * over.a + b * (1 - over.a));
  return `rgb(${mix(over.r, base.r)}, ${mix(over.g, base.g)}, ${mix(over.b, base.b)})`;
}

export const SVG_ELEMENTS = [
  "svg", "g", "defs", "title", "desc", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon",
  "text", "tspan", "linearGradient", "radialGradient", "stop", "clipPath", "mask", "pattern", "marker", "symbol", "use",
] as const;

export const SVG_TEXT_PARENTS = ["text", "tspan"] as const;

export const SVG_ATTRIBUTES = [
  "id", "style", "transform", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "fx", "fy", "fr",
  "width", "height", "d", "points", "viewBox", "preserveAspectRatio", "dx", "dy", "rotate", "textLength",
  "lengthAdjust", "offset", "gradientUnits", "gradientTransform", "spreadMethod", "stop-color", "stop-opacity",
  "patternUnits", "patternContentUnits", "patternTransform", "markerUnits", "markerWidth", "markerHeight", "refX",
  "refY", "orient", "maskUnits", "maskContentUnits", "clipPathUnits", "href", "xlink:href", "fill", "fill-opacity",
  "fill-rule", "stroke", "stroke-width", "stroke-opacity", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit",
  "stroke-dasharray", "stroke-dashoffset", "opacity", "color", "visibility", "display", "clip-path", "clip-rule",
  "mask", "marker-start", "marker-mid", "marker-end", "vector-effect", "font-family", "font-size", "font-weight",
  "font-style", "font-variant", "font-stretch", "letter-spacing", "word-spacing", "text-anchor", "text-decoration",
  "dominant-baseline", "alignment-baseline", "baseline-shift",
] as const;

const foldedAttribute = (name: string) => name.replace(/[:-]/g, "").toLowerCase();
const DRAWABLE_ATTRIBUTES = new Set(SVG_ATTRIBUTES.map(foldedAttribute));

export function svgAttributeDrawable(name: string): boolean {
  return DRAWABLE_ATTRIBUTES.has(foldedAttribute(name));
}

export function svgTextDrawnIn(parent: string): boolean {
  return (SVG_TEXT_PARENTS as readonly string[]).includes(parent);
}

export function svgElementDrawn(name: string): boolean {
  return (SVG_ELEMENTS as readonly string[]).includes(name);
}

export function svgAttributeDrawn(name: string, value: string): boolean {
  const folded = name.toLowerCase();
  if (folded.startsWith("on")) return false;
  const lower = value.toLowerCase();
  if (lower.includes("javascript:") || lower.includes("@import") || lower.includes("expression(")) return false;
  if (folded.endsWith("href") && !value.startsWith("#")) return false;
  for (let at = lower.indexOf("url("); at >= 0; at = lower.indexOf("url(", at + 4)) {
    if (!lower.slice(at + 4).trimStart().replace(/^['"]+/, "").startsWith("#")) return false;
  }
  return true;
}

const NAMED_ENTITIES: Readonly<Record<string, string>> = { lt: "<", gt: ">", amp: "&", quot: '"', apos: "'" };

function entityText(entity: string): string | undefined {
  const named = NAMED_ENTITIES[entity];
  if (named) return named;
  const number = /^#x([0-9a-fA-F]+)$/.exec(entity)?.[1];
  const code = number !== undefined ? Number.parseInt(number, 16) : /^#([0-9]+)$/.test(entity) ? Number(entity.slice(1)) : Number.NaN;
  return code <= 0x10ffff && (code < 0xd800 || code > 0xdfff) ? String.fromCodePoint(code) : undefined;
}

export function decodeSvgEntities(text: string): string | null {
  let out = "";
  let rest = text;
  for (let at = rest.indexOf("&"); at >= 0; at = rest.indexOf("&")) {
    const end = rest.indexOf(";", at);
    const decoded = end < 0 ? undefined : entityText(rest.slice(at + 1, end));
    if (decoded === undefined) return null;
    out += rest.slice(0, at) + decoded;
    rest = rest.slice(end + 1);
  }
  return out + rest;
}

export function themedSvg(svg: string, token: (name: string) => string | undefined): string {
  return svg.replace(/var\(--([A-Za-z0-9_-]+)\)/g, (whole, name: string) => token(name) ?? whole);
}

export function svgSize(viewBox: unknown): { width: number; height: number } | undefined {
  const box = typeof viewBox === "string" ? viewBox.split(/[\s,]+/).filter(Boolean).map(Number) : [];
  const [width, height] = box.length === 4 ? box.slice(2) : [Number.NaN, Number.NaN];
  return Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0 ? { width, height } : undefined;
}
