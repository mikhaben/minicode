import type { AccessMode } from '@minicode/core';
import { useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from './Icon';


const ACCESS_ICON: Record<AccessMode, IconName> = {
  supervised: 'lock',
  'auto-accept-edits': 'pencil',
  auto: 'sparkles',
  'full-access': 'shieldAlert',
};

export function AccessIcon({ mode, size }: { mode: string; size: number }) {
  const theme = useTheme();
  return <Icon name={ACCESS_ICON[mode as AccessMode] ?? 'lock'} size={size} color={mode === 'full-access' ? theme.needs : theme.textTertiary} />;
}
