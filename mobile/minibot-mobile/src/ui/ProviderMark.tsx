import { memo } from 'react';
import { SvgXml } from 'react-native-svg';
import { providerMark } from '@minicode/core';
import { colors } from '../theme/tokens';

/** A provider's mark from core's shared markup; parts drawn in `currentColor` take `color`. */
export const ProviderMark = memo(function ProviderMark({ id, size = 18, color = colors.ink }: { id: string; size?: number; color?: string }) {
  const xml = providerMark(id);
  if (!xml) return null;
  return <SvgXml xml={xml} width={size} height={size} color={color} accessibilityElementsHidden importantForAccessibility="no-hide-descendants" />;
});
