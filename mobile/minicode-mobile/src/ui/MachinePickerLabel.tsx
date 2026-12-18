import { useState, type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { displayName, hasMachineChoice } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useInitialMachine, useMachines, type MachineKey } from '../data/machines';
import { openSheet } from '../sheets/sheetContext';
import { font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { MachineIcon } from './MachineIcon';
import { PickerChevron } from './PickerChevron';


/** A small amber dot: a login that needs the user (mockup `.rdot`). */
export function TroubleDot({ label }: { label: string }) {
  const styles = useStyles(makeStyles);
  return <View accessible accessibilityRole="image" accessibilityLabel={label} style={styles.dot} />;
}

/** The machine's icon and name under a page title, with an amber dot when a login on another machine needs the user (mockup `pickHead`). */
export function MachinePickerLabel({ machine }: { machine: MachineKey }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const machines = useMachines();
  const shown = machines.find(item => item.environmentId === machine);
  const elsewhere = machines.some(item => item.environmentId !== machine && item.trouble);
  return <View style={styles.line}>
    <MachineIcon machineKey={machine} size={font.meta} color={theme.textTertiary} />
    <Text numberOfLines={1} style={styles.name}>{shown ? displayName(shown) : machine}</Text>
    <PickerChevron kind="projects" size={font.meta} color={theme.textTertiary} />
    {elsewhere && <TroubleDot label="A login on another machine needs attention" />}
  </View>;
}

/**
 * One page's machine (root D19, R04): it opens on the most recent session's machine while that is
 * connected (`initialMachine`), else a connected one, and the header's picker (or `pick`, for a
 * page whose title picks a project and its machine) changes it for this page only. With one machine
 * there is no picker: `header` is empty and `several` false. The page passes `machine` to
 * what it reads and writes, never a selection read later (I-D2). A page whose route names its
 * machine passes `route`: the picker shows that machine and a pick goes to `route.pick`.
 */
export function useMachinePicker(title: string, route?: { machine: MachineKey; pick: (machine: MachineKey) => void }): {
  machine: MachineKey | undefined; several: boolean; pick: (machine: MachineKey) => void; header: { onTitle?: () => void; titleLabel?: string; subtitle?: ReactNode };
} {
  const machines = useMachines();
  const fallback = useInitialMachine();
  const [chosen, setChosen] = useState<MachineKey>();
  const setPicked = route?.pick ?? setChosen;
  const machine = route ? route.machine : chosen !== undefined && machines.some(item => item.environmentId === chosen) ? chosen : fallback;
  const several = hasMachineChoice(machines);
  if (machine === undefined || !several) return { machine, several, pick: setPicked, header: {} };
  const name = machines.find(item => item.environmentId === machine);
  return {
    machine, several, pick: setPicked,
    header: {
      onTitle: () => { void openSheet('machine-pick', { selected: machine }).then(choice => { if (choice) setPicked(choice); }); },
      titleLabel: `${title}, machine ${name ? displayName(name) : machine}`,
      subtitle: <MachinePickerLabel machine={machine} />,
    },
  };
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  line: { flexDirection: 'row', alignItems: 'center', gap: 5, minWidth: 0 },
  name: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
  dot: { width: 7, height: 7, borderRadius: radius.pill, backgroundColor: theme.needs },
});
