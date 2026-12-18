import { View } from 'react-native';
import { RUNTIME_MODE_LABEL, type AccessMode } from '@minicode/core';
import { AccessIcon } from '../ui/AccessIcon';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';


/** The mockup's one-line descriptions (data.js:10-15). */
const DESCRIPTION: Record<AccessMode, string> = {
  supervised: 'Asks before edits and commands',
  'auto-accept-edits': 'Edits apply, commands ask',
  auto: 'Asks only for risky actions',
  'full-access': 'Never asks',
};

export type AccessSheetProps = { selected: string; modes: readonly AccessMode[] };
export function AccessSheet({ selected, modes, resolve }: SheetContentProps<'access'>) {
  return <View>
    <SheetHeader title="Access" />
    {modes.map(mode => <SheetRow key={mode} title={RUNTIME_MODE_LABEL[mode]} subtitle={DESCRIPTION[mode]} on={mode === selected} onPress={() => resolve(mode)}
      lead={<AccessIcon mode={mode} size={20} />} />)}
  </View>;
}
