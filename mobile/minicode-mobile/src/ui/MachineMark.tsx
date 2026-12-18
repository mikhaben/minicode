import { Pressable } from 'react-native';
import { connectionWord, defaultMachineIcon, type ConnectionState } from '@minicode/core';
import { useMachineState, useMachineStates } from '../data/machines';
import { openSheet } from '../sheets/sheetContext';
import { useTheme } from '../theme/ThemeProvider';
import { MachineIcon } from './MachineIcon';
import { Icon } from './Icon';

export const MAX_PROJECT_MACHINE_ICONS = 3;

export function ProjectMachineMarks({ machines }: { machines: string[] }) {
  const states = useMachineStates(machines);
  const theme = useTheme();
  if (machines.length <= MAX_PROJECT_MACHINE_ICONS) return <>{machines.map(machine => <MachineMark key={machine} machine={machine} />)}</>;
  const label = machines.map(machine => {
    const view = states.find(view => view.machine === machine);
    return machineInfoLabel(view?.name ?? machine, view?.state);
  }).join('; ');
  return <Pressable accessibilityRole="button" accessibilityLabel={label} hitSlop={8}
    onPress={event => { event.stopPropagation(); void openSheet('machine-info', { machines }); }}>
    <Icon name={defaultMachineIcon('paired')} size={14} color={theme.textTertiary} />
  </Pressable>;
}

export function machineInfoLabel(name: string, state?: ConnectionState): string {
  return `${name}, ${state ? connectionWord(state) : 'Offline'}`;
}

export function MachineMark({ machine }: { machine: string }) {
  const view = useMachineState(machine);
  const theme = useTheme();
  return <Pressable accessibilityRole="button" accessibilityLabel={machineInfoLabel(view?.name ?? machine, view?.state)} hitSlop={8}
    onPress={event => { event.stopPropagation(); void openSheet('machine-info', { machine }); }}>
    <MachineIcon machineKey={machine} size={14} color={theme.textTertiary} />
  </Pressable>;
}
