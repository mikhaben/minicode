import { useCallback, useMemo, useState } from 'react';
import { ScrollView, StyleSheet, View } from 'react-native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { isListedProject } from '@minicode/core';
import type { HostProject } from '@minicode/protocol';
import { retained, type Routes } from '../app/types';
import { useMachineState, type MachineKey } from '../data/machines';
import { AUTOMATION_ROW_PADDING, AutomationRow } from '../features/automations/AutomationRow';
import { NEW_AUTOMATION_REQUEST, projectOf } from '../features/automations/model';
import { useProjectsOn } from '../features/automations/scope';
import { retryAutomations, useAutomations } from '../features/automations/store';
import { openSheet } from '../sheets/sheetContext';
import { EmptyState } from '../ui/EmptyState';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { ErrorState } from '../ui/ErrorState';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { ScopeLabel } from '../ui/ScopeLabel';
import { StateView } from '../ui/StateView';
import { useMachinePicker } from '../ui/MachinePickerLabel';


const NO_PROJECTS: readonly HostProject[] = [];

/**
 * Automations (mockup `autosPage`, app.js:598): one machine's automations, optionally one
 * project's. The page starts on the most recent session's machine; its picker changes the machine shown.
 */
export function AutomationsScreen({ navigation }: { navigation: NativeStackNavigationProp<Routes> }) {
  const { machine, several, pick } = useMachinePicker('Automations');
  if (machine === undefined) return <View style={styles.page}>
    <EmptyState testID="empty-no-machine" icon="automation" title="No machine paired" text="Add a machine to see its automations." />
    <PageHeader title="Automations" />
  </View>;
  return <MachineAutomations key={machine} machine={machine} several={several} onMachine={pick} navigation={navigation} />;
}

function MachineAutomations({ machine, several, onMachine, navigation }: { machine: MachineKey; several: boolean; onMachine: (machine: MachineKey) => void; navigation: NativeStackNavigationProp<Routes> }) {
  const { top, bottom } = useScreenInsets();
  const machineName = useMachineState(machine)?.name ?? machine;
  const unreachable = useUnreachable(machine);
  const { rows, loaded, error } = useAutomations(machine);
  const projects = retained(useProjectsOn(machine)) ?? NO_PROJECTS;
  const [projectId, setProjectId] = useState<string>();
  const project = projectId === undefined ? undefined : projects.find(item => item.id === projectId);

  const counts = useMemo(() => {
    const result: Record<string, number> = {};
    for (const row of rows) { const id = projectOf(projects, row.cwd)?.id; if (id) result[id] = (result[id] ?? 0) + 1; }
    return result;
  }, [rows, projects]);
  const list = projectId === undefined ? rows : rows.filter(row => projectOf(projects, row.cwd)?.id === projectId);
  useConnectionBanner(unreachable && list.length > 0 ? [machine] : []);

  const open = useCallback((id: string) => navigation.push('Automation', { machine, id }), [navigation, machine]);
  const create = () => navigation.push('NewSession', { machine, ...(projectId === undefined ? {} : { projectId }), prefill: { text: NEW_AUTOMATION_REQUEST } });

  async function pick() {
    const choice = await openSheet('projects', { mode: 'autos', machineKey: machine, ...(projectId === undefined ? {} : { selected: projectId }), machines: several, projects: projects.filter(isListedProject), counts });
    if (choice?.kind === 'project') setProjectId(choice.projectId);
    else if (choice?.kind === 'machine') onMachine(choice.machine);
  }

  const label = `${project?.name ?? 'All projects'}, ${machineName}`;
  // Nothing to list: the loading, empty, error or unreachable state fills the page and holds still instead of
  // scrolling. Automations on screen keep the connection banner or the error as a quiet line above them (D53).
  const failed = !!error && list.length === 0;
  const empty = list.length === 0;
  const retry = () => retryAutomations(machine);
  return <View style={styles.page}>
    <ScrollView scrollEnabled={!empty} contentContainerStyle={[styles.list, empty && styles.still, { paddingTop: top - AUTOMATION_ROW_PADDING, paddingBottom: bottom }]}>
      {list.length === 0 || unreachable ? null : error ? <StateView message={error} onRetry={retry} /> : null}
      {list.length === 0 && unreachable ? <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />
        : failed ? <ErrorState context="automations" error={error} onRetry={retry} />
        : !loaded ? <LoadingState label="Loading automations" />
        : empty ? <EmptyState testID="empty-automations" icon="automation" title="Nothing on autopilot" text="Ask an agent to run a prompt on a schedule or when a pull request opens." />
        : list.map(row => <AutomationRow key={row.id} automation={row} project={projectOf(projects, row.cwd)} machine={machine} showProject={projectId === undefined} onOpen={open} />)}
    </ScrollView>
    <PageHeader title="Automations" onTitle={() => { void pick(); }} titleLabel={label}
      subtitle={<ScopeLabel chevron {...(project ? { project } : {})} name={project?.name ?? 'All projects'} machineKey={machine} machineName={machineName} />}
      trailing={<HeaderButton icon="plus" label="New automation" onPress={create} />} />
  </View>;
}
const styles = StyleSheet.create({
  page: { flex: 1 },
  list: { paddingHorizontal: 8, gap: 2 },
  still: { flexGrow: 1 },
  // The list starts a row's padding above the content line; the banner starts on it.
});
