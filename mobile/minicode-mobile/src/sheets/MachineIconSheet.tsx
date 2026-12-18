import { View } from 'react-native';
import { MACHINE_ICONS, type MachineIconName } from '@minicode/core';
import type { MachineKey } from '../data/machines';
import { useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { useMachineIcon } from '../ui/MachineIcon';
import { PickerGrid } from '../ui/PickerGrid';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';


const ICON_OPTIONS = MACHINE_ICONS.map(icon => ({ value: icon, label: icon }));

/** A machine's icon, or `selected` for this iPhone's own. */
export type MachineIconProps = { machineKey: MachineKey } | { selected: MachineIconName };
/** "Icon": the machine icons four to a row (mockup app.js:633-635). */
export function MachineIconSheet(props: SheetContentProps<'machine-icon'>) {
  return 'machineKey' in props ? <SavedMachineIcon machineKey={props.machineKey} resolve={props.resolve} /> : <IconGrid value={props.selected} resolve={props.resolve} />;
}
function SavedMachineIcon({ machineKey, resolve }: { machineKey: MachineKey; resolve: (icon: MachineIconName) => void }) {
  return <IconGrid value={useMachineIcon(machineKey)} resolve={resolve} />;
}
function IconGrid({ value, resolve }: { value: MachineIconName; resolve: (icon: MachineIconName) => void }) {
  const theme = useTheme();
  return <View>
    <SheetHeader title="Icon" />
    <PickerGrid options={ICON_OPTIONS} value={value} columns={4} onChange={resolve}
      glyph={(icon, on) => <Icon name={icon} size={24} color={on ? theme.text : theme.textSecondary} />} />
  </View>;
}
