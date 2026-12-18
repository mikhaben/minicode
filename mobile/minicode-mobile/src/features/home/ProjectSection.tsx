import { memo, useCallback, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View, type AccessibilityActionEvent } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import type { HostProject } from '@minicode/protocol';
import { font, radius, size, space } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Badge } from '../../ui/Badge';
import { Icon } from '../../ui/Icon';
import { ProjectMachineMarks, machineInfoLabel } from '../../ui/MachineMark';
import { ProjectMark } from '../../ui/ProjectMark';
import { useMachineStates, type MachineKey } from '../../data/machines';
import { openSheet } from '../../sheets/sheetContext';


const sessions = (total: number) => `${total} session${total === 1 ? '' : 's'}`;
type PinnedSurface = 'open' | 'closed';

/** A home group header that folds its rows (mockup `.phd`, app.js:205-233): its lead, title, what follows and a chevron. */
function FoldingHeader({ group, label, lead, title, project = false, collapsed, first, onToggle, children, badges, machineInfo, surface }: {
  group: string; label: string; lead?: ReactNode; title: string; project?: boolean; collapsed: boolean; first: boolean; onToggle?: (group: string) => void; children?: ReactNode; badges?: ReactNode; machineInfo?: { machine: string; label: string }[];
  surface?: PinnedSurface;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const toggle = useCallback(() => onToggle?.(group), [onToggle, group]);
  const onAction = (event: AccessibilityActionEvent) => {
    const machine = machineInfo?.find(info => `machine:${info.machine}` === event.nativeEvent.actionName)?.machine;
    if (machine) void openSheet('machine-info', { machine });
  };
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ expanded: !collapsed }} onPress={toggle}
    {...(machineInfo?.length ? { accessibilityLabel: `${label}, ${machineInfo.map(info => info.label).join('; ')}`, accessibilityActions: machineInfo.map(info => ({ name: `machine:${info.machine}`, label: info.label })), onAccessibilityAction: onAction } : {})}
    style={({ pressed }) => surface
      ? [styles.pinned, first && styles.first, surface === 'closed' && styles.pinnedEnd, pressed && styles.pinnedPressed]
      : [styles.header, first && styles.first, pressed && styles.pressed]}>
    {lead}
    <Text numberOfLines={1} style={[styles.name, project && styles.projectName]}>{title}</Text>
    {children}
    <View style={styles.counts}>
      {badges}
      <View style={collapsed && styles.closed}><Icon name="down" size={14} color={theme.textFaint} /></View>
    </View>
  </Pressable>;
}

export const ProjectSection = memo(function ProjectSection({ group, project, machine, machineName, machineKeys, title, total, needs, working, done, collapsed, first, onToggle, archived = false }: {
  group: string; project?: HostProject; machine: MachineKey; machineName?: string; machineKeys?: string; title: string; total: number; needs: number; working: number; done: number; collapsed: boolean; first: boolean; onToggle?: (group: string) => void; archived?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const mark = project && <ProjectMark project={{ cwd: project.cwd, machine }} size={16} animated={!archived && working > 0} />;
  const machines: MachineKey[] = machineKeys === undefined ? [machine] : JSON.parse(machineKeys);
  const states = useMachineStates(machines);
  const machineInfo = machineName === undefined ? undefined : states.map(view => ({ machine: view.machine, label: machineInfoLabel(view.name, view.state) }));
  const label = machineName !== undefined && <View style={styles.machine}>
    <ProjectMachineMarks machines={machines} />
  </View>;
  if (archived) return <View accessible accessibilityRole="header" accessibilityLabel={machineInfo?.length ? `${title}, ${machineInfo.map(info => info.label).join('; ')}` : title}
    accessibilityActions={machineInfo?.map(info => ({ name: `machine:${info.machine}`, label: info.label }))}
    onAccessibilityAction={event => {
      const machine = machineInfo?.find(info => `machine:${info.machine}` === event.nativeEvent.actionName)?.machine;
      if (machine) void openSheet('machine-info', { machine });
    }} style={styles.header}>{mark}<Text numberOfLines={1} style={[styles.name, styles.projectName, styles.archivedName]}>{title}</Text>{label}</View>;
  return <FoldingHeader group={group} label={`${title}, ${sessions(total)}`} lead={mark} title={title} project collapsed={collapsed} first={first} onToggle={onToggle} {...(machineInfo ? { machineInfo } : {})}
    badges={<>{needs > 0 && <Badge label={needs} tone="needs" />}{working > 0 && <Badge label={working} tone="working" />}{done > 0 && <Badge label={done} tone="done" />}</>}>
    {label}
  </FoldingHeader>;
});

/** The Pinned group's header, built like a project's: the pin glyph, title and chevron, folding its rows, with no count. */
export const PinnedSection = memo(function PinnedSection({ group, title, total, collapsed, first, onToggle, surface }: {
  group: string; title: string; total: number; collapsed: boolean; first: boolean; onToggle?: (group: string) => void;
  surface?: PinnedSurface;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const lead = <View style={styles.lead}><Icon name="pin" size={15} color={theme.textTertiary} /></View>;
  return <FoldingHeader group={group} label={`${title}, ${sessions(total)}`} lead={lead} title={title} collapsed={collapsed} first={first} onToggle={onToggle} surface={surface} />;
});

const headerLayout = { flexDirection: 'row', alignItems: 'center', gap: 9, height: size.projectHeader, paddingHorizontal: 12, marginTop: 12 } as const;
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  header: { ...headerLayout, borderRadius: radius.md },
  first: { marginTop: 2 },
  pressed: { backgroundColor: theme.fillSubtle },
  pinned: { ...headerLayout, backgroundColor: theme.surfaceSheet, borderTopLeftRadius: radius.md, borderTopRightRadius: radius.md },
  pinnedEnd: { borderBottomLeftRadius: radius.md, borderBottomRightRadius: radius.md, marginBottom: space.sm },
  pinnedPressed: { backgroundColor: theme.surfacePress },
  lead: { width: 16, height: 16, alignItems: 'center', justifyContent: 'center' },
  name: { flexShrink: 1, color: theme.text, fontSize: font.body, fontWeight: '600' },
  projectName: { color: theme.textTertiary },
  archivedName: { flexShrink: 1 },
  machine: { flexDirection: 'row', alignItems: 'center', gap: 4, flexShrink: 2, minWidth: 0 },
  counts: { marginLeft: 'auto', flexDirection: 'row', alignItems: 'center', gap: 8 },
  closed: { transform: [{ rotate: '-90deg' }] },
});
