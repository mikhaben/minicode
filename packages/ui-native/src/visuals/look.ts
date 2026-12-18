import type { TextStyle } from 'react-native';
import { groundUnder, layered, visualColor, visualHue, withAlpha, type VisualGround, type VisualHue } from '@minicode/core';

export type VisualLook = {
  ground: string;
  frame: string;
  frameRing: string;
  text: string;
  textSecondary: string;
  muted: string;
  accent: string;
  good: string;
  bad: string;
  warn: string;
  radius: number;
  fonts: { regular: TextStyle; medium: TextStyle; semibold: TextStyle; mono: TextStyle };
};

export type VisualInk = VisualLook & {
  groundKind: VisualGround;
  surface: string;
  faint: string;
  grid: string;
  baseline: string;
  reference: string;
  track: string;
  spark: string;
  outline: string;
  warnTint: string;
  warnLine: string;
  badTint: string;
  badLine: string;
  hue(hue: VisualHue): string;
  token(name: string): string | undefined;
};

const TINT = 0.14;
const TINT_LINE = 0.34;

export function visualInk(look: VisualLook): VisualInk {
  const groundKind = groundUnder(look.ground);
  const text = (alpha: number) => withAlpha(look.text, alpha);
  const hue = (name: VisualHue) => visualColor(name, look.accent, groundKind);
  const ink: VisualInk = {
    ...look,
    groundKind,
    surface: layered(look.frame, look.ground),
    faint: text(0.4),
    grid: text(0.06),
    baseline: text(0.16),
    reference: text(0.42),
    track: text(0.08),
    spark: text(0.32),
    outline: text(0.18),
    warnTint: withAlpha(look.warn, TINT),
    warnLine: withAlpha(look.warn, TINT_LINE),
    badTint: withAlpha(look.bad, TINT),
    badLine: withAlpha(look.bad, TINT_LINE),
    hue,
    token: name => {
      if (name === 'text') return look.text;
      if (name === 'muted') return look.muted;
      if (name === 'hairline') return ink.outline;
      if (name === 'surface') return look.ground;
      const named = visualHue(name);
      return named && hue(named);
    },
  };
  return ink;
}
