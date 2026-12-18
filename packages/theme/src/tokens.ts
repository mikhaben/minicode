import { accentForeground, clampAppearance, type Appearance } from "./appearance";

export type ThemeTokens = {
  bg: string;
  text: string;
  textSecondary: string;
  textTertiary: string;
  textFaint: string;
  fillSubtle: string;
  fillHover: string;
  fillControl: string;
  fillSelected: string;
  fillStrong: string;
  strokeSeparator: string;
  strokeControl: string;
  strokeStrong: string;
  surfacePanel: string;
  surfaceModal: string;
  surfaceSheet: string;
  surfaceRaise: string;
  surfacePress: string;
  scrim: string;
  working: string;
  needs: string;
  done: string;
  failed: string;
  needsTint: string;
  needsLine: string;
  needsSoft: string;
  failedSoft: string;
  failedSoftHover: string;
  onState: string;
  link: string;
  linkTint: string;
  command: string;
  skill: string;
  heading: string;
  diffAdd: string;
  diffDel: string;
  accent: string;
  onAccent: string;
  accentHover: string;
  accentSoft: string;
  accentLine: string;
  accentOff: string;
  onAccentOff: string;
  thumb: string;
  codeText: string;
  codeKeyword: string;
  codeString: string;
  codeNumber: string;
  codeComment: string;
  codeFunction: string;
  codeType: string;
};

type Rgba = [r: number, g: number, b: number, a: number];

const TRANSPARENT: Rgba = [0, 0, 0, 0];

const WORKING = "#459bf7";
const NEEDS = "#fbbf24";
const DONE = "#34d399";
const FAILED = "#f87171";
const LINK = "#38bdf8";

function hsl(hue: number, saturation: number, lightness: number, alpha = 1): Rgba {
  const s = saturation / 100;
  const l = lightness / 100;
  const h = ((hue % 360) + 360) % 360;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  const [r, g, b] = [
    [c, x, 0],
    [x, c, 0],
    [0, c, x],
    [0, x, c],
    [x, 0, c],
    [c, 0, x],
  ][Math.floor(h / 60) % 6];
  return [r + m, g + m, b + m, alpha];
}

function hex(color: string): Rgba {
  return [1, 3, 5].map((offset) => Number.parseInt(color.slice(offset, offset + 2), 16) / 255).concat(1) as Rgba;
}

function colorMixInSrgb(a: Rgba, p: number, b: Rgba): Rgba {
  const alpha = a[3] * p + b[3] * (1 - p);
  if (alpha === 0) return TRANSPARENT;
  const channel = (i: number) => (a[i] * a[3] * p + b[i] * b[3] * (1 - p)) / alpha;
  return [channel(0), channel(1), channel(2), alpha];
}

function css([r, g, b, a]: Rgba): string {
  const byte = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * 255);
  const alpha = Math.round(a * 1000) / 1000;
  return alpha === 1 ? `rgb(${byte(r)}, ${byte(g)}, ${byte(b)})` : `rgba(${byte(r)}, ${byte(g)}, ${byte(b)}, ${alpha})`;
}

export function deriveTheme(appearance: Appearance): ThemeTokens {
  const { hue, saturation, lightness, accent: picked } = clampAppearance(appearance);
  const bg = hsl(hue, saturation, lightness);
  const content = hsl(hue, saturation, 92);
  const text = (alpha: number) => css(hsl(hue, saturation, 92, alpha));
  const over = (color: Rgba, p: number) => css(colorMixInSrgb(color, p, TRANSPARENT));
  const into = (color: Rgba, p: number) => css(colorMixInSrgb(color, p, bg));
  const accent = picked ? hex(picked) : content;
  return {
    bg: css(bg),
    text: css(content),
    textSecondary: text(0.8),
    textTertiary: text(0.55),
    textFaint: text(0.4),
    fillSubtle: text(0.05),
    fillHover: text(0.08),
    fillControl: text(0.1),
    fillSelected: text(0.12),
    fillStrong: text(0.16),
    strokeSeparator: text(0.07),
    strokeControl: text(0.1),
    strokeStrong: text(0.2),
    surfacePanel: over(bg, 0.85),
    surfaceModal: over(bg, 0.55),
    surfaceSheet: into(content, 0.07),
    surfaceRaise: into(content, 0.12),
    surfacePress: into(content, 0.1),
    scrim: over(bg, 0.7),
    working: WORKING,
    needs: NEEDS,
    done: DONE,
    failed: FAILED,
    needsTint: into(hex(NEEDS), 0.13),
    needsLine: into(hex(NEEDS), 0.34),
    needsSoft: over(hex(NEEDS), 0.2),
    failedSoft: over(hex(FAILED), 0.14),
    failedSoftHover: over(hex(FAILED), 0.22),
    onState: css(bg),
    link: LINK,
    linkTint: over(hex(LINK), 0.12),
    command: "#c4b5fd",
    skill: "#e8c547",
    heading: "#f9a8c9",
    diffAdd: over(hex(DONE), 0.12),
    diffDel: over(hex(FAILED), 0.12),
    accent: picked ?? css(content),
    onAccent: picked ? accentForeground(picked) : css(bg),
    accentHover: into(accent, 0.85),
    accentSoft: picked ? into(accent, 0.24) : text(0.1),
    accentLine: picked ? into(accent, 0.3) : css(TRANSPARENT),
    accentOff: picked ? into(accent, 0.28) : text(0.12),
    onAccentOff: text(0.4),
    thumb: picked ? "#ffffff" : css(bg),
    codeText: "#e6edf3",
    codeKeyword: "#ff7b72",
    codeString: "#a5d6ff",
    codeNumber: "#79c0ff",
    codeComment: "#8b949e",
    codeFunction: "#d2a8ff",
    codeType: "#ffa657",
  };
}
