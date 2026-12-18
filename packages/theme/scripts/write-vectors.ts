import { ACCENT_PRESETS, DEFAULT_APPEARANCE, type Appearance } from "../src/appearance";
import { deriveTheme } from "../src/tokens";
import { PROVIDER_TINTS, providerTint } from "../src/providerTints";

const TINTED = { hue: 222, saturation: 42, lightness: 11 };

const DERIVE_INPUTS: Appearance[] = [
  ...ACCENT_PRESETS.map((preset) => ({ ...DEFAULT_APPEARANCE, accent: preset.color })),
  { ...TINTED, hue: 0, accent: null },
  { ...TINTED, hue: 360, accent: null },
  { ...TINTED, saturation: 0, accent: null },
  { ...TINTED, saturation: 100, accent: null },
  { ...TINTED, lightness: 0, accent: null },
  { ...TINTED, lightness: 30, accent: null },
  { ...TINTED, accent: "#ffffff" },
  { ...TINTED, accent: "#000000" },
  { ...TINTED, accent: "#7c3aed" },
];

function vectorFile(cases: { input: unknown; output: unknown }[]): string {
  return `${JSON.stringify(cases, null, 2)}\n`;
}

export const THEME_VECTORS: Record<string, () => string> = {
  "theme/providers": () => vectorFile((Object.keys(PROVIDER_TINTS) as (keyof typeof PROVIDER_TINTS)[]).map(input => ({ input, output: providerTint(input) }))),
  "theme/derive": () => vectorFile(DERIVE_INPUTS.map((input) => ({ input, output: deriveTheme(input) }))),
};
