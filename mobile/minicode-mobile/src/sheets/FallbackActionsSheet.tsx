import { View } from 'react-native';
import { FALLBACK_ACTION_LABELS, fallbackActions, type FallbackAction } from '@minicode/core';
import type { IconName } from '../ui/Icon';
import { useTheme } from '../theme/ThemeProvider';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';

export type FallbackActionsProps = { title: string; index: number; length: number; effort?: { label: string; level: string } };
export type FallbackSheetAction = FallbackAction | 'effort';

const ICON = { change: 'pencil', up: 'up', down: 'down', remove: 'trash' } as const satisfies Record<FallbackAction, IconName>;

export function FallbackActionsSheet({ title, index, length, effort, resolve }: SheetContentProps<'fallback-actions'>) {
  const theme = useTheme();
  return <View>
    <SheetHeader title={title} />
    {fallbackActions(index, length).map(action => [
      <SheetRow key={action} role="button" danger={action === 'remove'} title={FALLBACK_ACTION_LABELS[action]}
        lead={<SheetTile icon={ICON[action]} {...(action === 'remove' ? { color: theme.failed } : {})} />} onPress={() => resolve(action)} />,
      action === 'change' && effort ? <SheetRow key="effort" role="button" title={effort.label} subtitle={effort.level} accessibilityLabel={`${effort.label}: ${effort.level}`}
        lead={<SheetTile icon="gauge" />} onPress={() => resolve('effort')} /> : null,
    ])}
  </View>;
}
