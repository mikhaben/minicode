import { isHexColor } from "./color";

export type Appearance = { hue: number; saturation: number; lightness: number; accent: string | null };

export const APPEARANCE_RANGES = {
  hue: { min: 0, max: 360 },
  saturation: { min: 0, max: 100 },
  lightness: { min: 0, max: 30 },
} as const;

export const DEFAULT_APPEARANCE: Appearance = { hue: 240, saturation: 0, lightness: 9, accent: null };

export const ACCENT_PRESETS: readonly { id: "default" | "blue" | "violet" | "pink" | "red" | "amber" | "green"; color: string | null }[] = [
  { id: "default", color: null },
  { id: "blue", color: "#4da3f5" },
  { id: "violet", color: "#8b5cf6" },
  { id: "pink", color: "#ec4899" },
  { id: "red", color: "#ef4444" },
  { id: "amber", color: "#f59e0b" },
  { id: "green", color: "#10b981" },
];

export function clampAppearance(a: Partial<Appearance>): Appearance {
  const knob = (key: "hue" | "saturation" | "lightness") => {
    const value = a[key];
    const { min, max } = APPEARANCE_RANGES[key];
    return typeof value === "number" && Number.isFinite(value)
      ? Math.round(Math.min(max, Math.max(min, value)))
      : DEFAULT_APPEARANCE[key];
  };
  return {
    hue: knob("hue"),
    saturation: knob("saturation"),
    lightness: knob("lightness"),
    accent: typeof a.accent === "string" && isHexColor(a.accent) ? a.accent.toLowerCase() : null,
  };
}

export function accentForeground(color: string): "#000000" | "#ffffff" {
  const channels = [1, 3, 5].map((offset) => {
    const value = Number.parseInt(color.slice(offset, offset + 2), 16) / 255;
    return value <= 0.04045
      ? value / 12.92
      : Math.pow((value + 0.055) / 1.055, 2.4);
  });
  const luminance =
    0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
  return luminance > 0.179 ? "#000000" : "#ffffff";
}
