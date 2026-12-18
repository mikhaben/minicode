import { memo, useMemo } from 'react';
import { palettes, type MiniTokens } from '@minicode/minibot';
import { Visual, type VisualLook } from '@minicode/ui-native';
import type { VisualBlock } from '@minicode/protocol';
import { useThemeName } from '../theme/tokens';

export function visualLook(tokens: MiniTokens): VisualLook {
  return {
    ground: tokens.surface, frame: tokens.surface, frameRing: tokens.line,
    text: tokens.ink, textSecondary: tokens.ink2, muted: tokens.ink3, accent: tokens.accent,
    good: tokens.ok, bad: tokens.attn, warn: tokens.tone2, radius: Number.parseFloat(tokens.rSm),
    fonts: {
      regular: { fontFamily: 'Inter-Regular' }, medium: { fontFamily: 'Inter-Medium' }, semibold: { fontFamily: 'Inter-SemiBold' },
      mono: { fontFamily: 'IBMPlexMono-Regular' },
    },
  };
}

export const VisualPart = memo(function VisualPart({ block }: { block: VisualBlock }) {
  const theme = useThemeName();
  const look = useMemo(() => visualLook(palettes[theme]), [theme]);
  return <Visual block={block} look={look} />;
});
