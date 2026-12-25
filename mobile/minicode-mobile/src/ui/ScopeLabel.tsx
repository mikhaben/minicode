import { type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { useSavedMachines } from '../data/machineList';
import type { MachineKey } from '../data/machines';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from './Icon';
import { MachineIcon } from './MachineIcon';
import { ProjectMark } from './ProjectMark';
import { PickerChevron } from './PickerChevron';
import { SyncSpinner } from './SyncSpinner';


/**
 * Where something lives (mockup `.sub-pick`, app.css:731, and `.ph-tx .s`): the project's mascot and
 * name, or All projects with the folder, then the machine's icon and name, or only a name such as
 * All machines without `machineKey`; with one machine the machine part is left out (root D19). `tail` adds to the end
 * (the note page's updated time); `chevron` marks a picker; `large` sets it under a form's title.
 */
export function ScopeLabel({ project, name, machineKey, machineName, tone = 'pick', chevron = false, large = false, syncing = false, tail }: {
  project?: { cwd: string }; name: string; machineKey?: MachineKey; machineName: string;
  tone?: 'pick' | 'subtitle'; chevron?: boolean; large?: boolean; syncing?: boolean; tail?: ReactNode;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const text = [tone === 'pick' ? styles.pick : styles.subtitle, large && styles.large];
  const color = tone === 'pick' ? theme.textTertiary : theme.textTertiary;
  const glyph = large ? font.scopeLarge : font.meta;
  const several = useSavedMachines().length >= 2;
  return <View style={[styles.line, large && styles.lineLarge]}>
    {syncing && <SyncSpinner size={glyph} color={color} />}
    {project && machineKey ? <ProjectMark project={{ cwd: project.cwd, machine: machineKey }} size={large ? size.scopeMascot : size.metaMascot} /> : <Icon name="folder" size={glyph} color={color} />}
    <Text numberOfLines={1} style={[text, styles.shrink]}>{name}</Text>
    {several && <>
      <Text style={text}>·</Text>
      {machineKey && <MachineIcon machineKey={machineKey} size={glyph} color={color} />}
      <Text numberOfLines={1} style={[text, styles.shrink]}>{machineName}</Text>
    </>}
    {tail}
    {chevron && <PickerChevron kind="projects" size={glyph} color={color} />}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  line: { flexDirection: 'row', alignItems: 'center', gap: 5, minWidth: 0 },
  lineLarge: { gap: 6 },
  pick: { color: theme.textTertiary, fontSize: font.meta },
  subtitle: { color: theme.textTertiary, fontSize: font.meta },
  large: { fontSize: font.scopeLarge },
  shrink: { flexShrink: 1 },
});
