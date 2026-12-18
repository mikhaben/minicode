import { View } from 'react-native';
import { projectTitle } from '@minicode/core';
import { machineStatus } from '../../app/hostRuntime';
import { useMachineProjects } from '../../data/machineProjects';
import { unreachableAddText, useMachineState, type MachineKey } from '../../data/machines';
import { usePrefs } from '../../data/prefs';
import { savePrefs } from '../../data/savePrefs';
import { useIndexValue, useSessionIndex } from '../../data/sessionIndex';
import { openSheet } from '../../sheets/sheetContext';
import { ControlRow } from '../../ui/ControlRow';
import { EmptyState } from '../../ui/EmptyState';
import { ErrorState } from '../../ui/ErrorState';
import { Group } from '../../ui/Group';
import { LoadingState } from '../../ui/LoadingState';
import { useConnectionBanner } from '../../ui/ConnectionBanner';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { projectLead } from '../../ui/ProjectMark';
import { useMachinePicker } from '../../ui/MachinePickerLabel';
import { HeaderButton } from '../../ui/PageHeader';
import { Row } from '../../ui/Row';
import { Switch } from '../../ui/Switch';
import { toast } from '../../ui/Toast';
import { SettingsPage } from './SettingsPage';


/**
 * Settings → Projects (mockup `projectsPage`, app.js:333-337): the picked machine's projects by
 * mascot and name, each opening its page; "+" adds a folder of that machine, or says to connect it
 * first, as Home's Add a project does (D91). Archived projects are
 * in Archived. Under them, this iPhone's choice of whether Add a project lists folders whose name
 * starts with a dot.
 */
export function ProjectsPage({ onOpen }: { onOpen: (machine: MachineKey, projectId: string) => void }) {
  const { machine, header } = useMachinePicker('Projects');
  const { showHiddenFolders } = usePrefs().prefs;
  const name = useMachineState(machine ?? '')?.name;
  if (machine === undefined) return <SettingsPage title="Projects"><EmptyState testID="empty-projects" icon="folderAdd" title="An empty desk" text="Add a machine to see its projects." /></SettingsPage>;
  return <SettingsPage title="Projects" header={header} trailing={<HeaderButton icon="plus" label="Add a project" onPress={() => {
    if (machineStatus(machine).kind !== 'open') { toast({ text: unreachableAddText(name ?? machine) }); return; }
    void openSheet('browse', { machineKey: machine }).then(project => { if (project) toast({ text: `Added ${project.name}` }); });
  }} />}>
    <MachineProjects key={machine} machine={machine} onOpen={onOpen} />
    <Group label="Add a project">
      <ControlRow title="Show hidden folders">
        <View><Switch label="Show hidden folders" value={showHiddenFolders} onChange={value => savePrefs({ showHiddenFolders: value })} /></View>
      </ControlRow>
    </Group>
  </SettingsPage>;
}
/** The machine's projects; while it cannot answer, those last listed stay under its banner, or the page says why when it has none. */
function MachineProjects({ machine, onOpen }: { machine: MachineKey; onOpen: (machine: MachineKey, projectId: string) => void }) {
  const unreachable = useUnreachable(machine);
  const index = useSessionIndex(machine);
  const error = useIndexValue(index, current => current.getStatus().error);
  const loaded = useIndexValue(index, current => current.getStatus().loaded);
  const all = useMachineProjects(machine);
  const projects = all.filter(project => !project.archived);
  const name = useMachineState(machine)?.name ?? machine;
  useConnectionBanner(projects.length > 0 ? [machine] : []);
  if (all.length === 0 && unreachable) return <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />;
  if (all.length === 0 && error) return <ErrorState context="projects" error={error} onRetry={() => index.retry()} />;
  if (all.length === 0 && !loaded) return <LoadingState label="Loading projects" />;
  if (projects.length === 0) return <EmptyState testID="empty-projects" icon="folderAdd" title="An empty desk" text={`${name} has no projects yet. Tap + to add one.`} />;
  return <Group first>{projects.map(project => <Row key={project.id} title={projectTitle(project)}
    lead={projectLead(project, machine, 18)} chevron onPress={() => onOpen(machine, project.id)} />)}</Group>;
}
