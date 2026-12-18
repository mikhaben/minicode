import { Text, View } from 'react-native';
import { connectionTone, connectionWord } from '@minicode/core';
import { useMachineState, useMachineStates } from '../data/machines';
import { useTheme } from '../theme/ThemeProvider';
import { MachineIcon } from '../ui/MachineIcon';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';
import { Dot } from '../ui/LiveDot';
import { Row } from '../ui/Row';
import { machineInfoLabel } from '../ui/MachineMark';

export function MachineInfoSheet(props: SheetContentProps<'machine-info'>) {
  return props.machines ? <MachineList machines={props.machines} /> : <SingleMachineInfo machine={props.machine} />;
}

function MachineList({ machines }: { machines: string[] }) {
  const states = useMachineStates(machines);
  const theme = useTheme();
  return <View>
    <SheetHeader title="Machines" />
    {machines.map(machine => {
      const view = states.find(view => view.machine === machine);
      return <Row key={machine} title={view?.name ?? machine} accessibilityLabel={machineInfoLabel(view?.name ?? machine, view?.state)}
        lead={<MachineIcon machineKey={machine} size={20} color={theme.textSecondary} />}
        trailing={<Dot tone={view ? connectionTone(view.state) : 'off'} />} />;
    })}
  </View>;
}

function SingleMachineInfo({ machine }: { machine: string }) {
  const view = useMachineState(machine);
  const theme = useTheme();
  return <View>
    <SheetHeader title={view?.name ?? machine} trailing={<MachineIcon machineKey={machine} size={20} color={theme.textSecondary} />} />
    {view?.state.kind !== 'connected' && <Text style={{ color: theme.textSecondary }}>{view ? connectionWord(view.state) : 'Offline'}</Text>}
  </View>;
}
