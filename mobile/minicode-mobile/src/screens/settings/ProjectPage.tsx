import { projectTitle } from '@minicode/core';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import type { Routes } from '../../app/types';
import { updateProject } from '../../data/appearance';
import { useSavedMachines } from '../../data/machineList';
import { useConnection, useMachineState, type MachineKey } from '../../data/machines';
import { useIndexValue, useSessionIndex } from '../../data/sessionIndex';
import { openSheet } from '../../sheets/sheetContext';
import { useTheme } from '../../theme/ThemeProvider';
import { Group } from '../../ui/Group';
import { MachineIcon } from '../../ui/MachineIcon';
import { ProjectMark } from '../../ui/ProjectMark';
import { Row } from '../../ui/Row';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { ErrorState } from '../../ui/ErrorState';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { toast } from '../../ui/Toast';
import { SettingsPage } from './SettingsPage';
import { View } from 'react-native';


/**
 * One project (mockup `projectPage`, app.js:340-346; root D16): its name and icon, which live on
 * its machine and change with `projects.update`; its folder; its machine with two or more machines;
 * and Archive project, which asks nothing: Archived brings it back. While the machine cannot take
 * a change, its banner says why and the page only reads.
 */
export function ProjectPage({ machine, projectId, navigation }: { machine: MachineKey; projectId: string; navigation: NativeStackNavigationProp<Routes> }) {
  const theme = useTheme();
  const index = useSessionIndex(machine);
  const project = useIndexValue(index, current => current.getProjects().find(item => item.id === projectId));
  const machineName = useMachineState(machine)?.name ?? machine;
  const several = useSavedMachines().length >= 2;
  const online = useConnection(machine)?.status.kind === 'open';
  const unreachable = useUnreachable(machine);
  useConnectionBanner(project ? [machine] : []);
  if (!project && unreachable) return <SettingsPage title="Project"><Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} /></SettingsPage>;
  if (!project) return <SettingsPage title="Project"><ErrorState context="projects" error="This project is no longer on its machine." /></SettingsPage>;
  const title = projectTitle(project);
  async function rename() {
    const label = await openSheet('rename', { title, label: 'Project name' });
    if (label && label !== title) await updateProject(machine, projectId, { label });
  }
  async function archive() {
    if (!await updateProject(machine, projectId, { archived: true })) return;
    toast({ text: `Archived ${title}` });
    navigation.goBack();
  }
  return <SettingsPage title={title} icon={<ProjectMark project={{ cwd: project.cwd, machine }} size={20} />}>
    <Group first>
      <Row title="Name" value={title} chevron disabled={!online} onPress={() => { void rename(); }} />
      <Row title="Icon" trailing={<ProjectMark project={{ cwd: project.cwd, machine }} size={18} />} chevron disabled={!online} onPress={() => { void openSheet('mascot', { machine, projectId }); }} />
      <Row title="Folder" subtitle={project.cwd} wrap />
      {several ? <Row title="Machine" trailing={<View style={{ flexDirection: 'row', alignItems: 'center', gap: 6 }}><MachineIcon machineKey={machine} size={16} color={theme.textTertiary} /></View>} value={machineName} /> : null}
    </Group>
    <View style={{ marginTop: 14 }}>
      <Group><Row icon="archive" title="Archive project" disabled={!online} onPress={() => { void archive(); }} /></Group>
    </View>
  </SettingsPage>;
}
