import { View } from 'react-native';
import { connectionWord, displayName } from '@minicode/core';
import { useListingMachines, useMachines, useMachineState, type MachineKey } from '../data/machines';
import { useTheme } from '../theme/ThemeProvider';
import { MachineIcon } from '../ui/MachineIcon';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';
import { TroubleDot } from '../ui/MachinePickerLabel';


/**
 * `title` names what the pick is for ("Add a project" before the folders); `connected` limits the
 * pick to machines that are connected now, for an action that runs on the machine at once (a new
 * session, a new project).
 */
export type MachinePickProps = { selected?: MachineKey; title?: string; connected?: boolean };

/**
 * The phone's one machine picker (mockup `mpick`, app.js:536; root D19): this iPhone's machines, a
 * amber dot where a login needs the user; one that can't be picked shows its state.
 */
export function MachinePickSheet({ selected, title = 'Machine', connected = false, resolve }: SheetContentProps<'machine-pick'>) {
  const machines = useMachines();
  const listing = useListingMachines(machines.map(machine => machine.environmentId));
  return <View>
    <SheetHeader title={title} />
    {machines.map(machine => <MachineRow key={machine.environmentId} machine={machine.environmentId} name={displayName(machine)} trouble={!!machine.trouble}
      reachable={connected ? machine.state === 'connected' : listing.includes(machine.environmentId)} on={machine.environmentId === selected} onPress={() => resolve(machine.environmentId)} />)}
  </View>;
}
function MachineRow({ machine, name, trouble, reachable, on, onPress }: { machine: MachineKey; name: string; trouble: boolean; reachable: boolean; on: boolean; onPress: () => void }) {
  const theme = useTheme();
  const view = useMachineState(machine);
  return <SheetRow title={name} lead={<MachineIcon machineKey={machine} size={20} color={theme.textSecondary} />} tail={trouble ? <TroubleDot label="A login needs attention" /> : undefined}
    {...(!reachable && view?.row ? { subtitle: connectionWord(view.row) } : {})} disabled={!reachable} on={on} onPress={onPress} />;
}
