import type { ThemeTokens } from '@minicode/theme';

/**
 * Operator's tint (approved theme mock: Operator draws `link`): the link color for its glyph, and
 * the same at half strength for the composer field's border while Operator is on.
 */
export function operatorTint(theme: ThemeTokens): { glyph: string; border: string } {
  return { glyph: theme.link, border: operatorSky(theme.link, 0.5) };
}

/** Operator's `link` hex at `alpha`, as `#rrggbbaa`, for the field's glow as Operator turns on or off. */
export function operatorSky(link: string, alpha: number): string {
  'worklet';
  return link + Math.round(alpha * 255).toString(16).padStart(2, '0');
}
