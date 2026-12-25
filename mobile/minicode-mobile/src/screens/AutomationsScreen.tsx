import { useCallback, type ReactNode } from 'react';
import { ScrollView, StyleSheet, View } from 'react-native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import type { HostProject } from '@minicode/protocol';
import { retained, type Routes } from '../app/types';
import type { MachineKey } from '../data/machines';
import { AUTOMATION_ROW_PADDING, AutomationRow } from '../features/automations/AutomationRow';
import { NEW_AUTOMATION_REQUEST, projectOf } from '../features/automations/model';
import { useProjectsOn } from '../features/automations/scope';
import { retryAutomations, useAutomations } from '../features/automations/store';
import { EmptyState } from '../ui/EmptyState';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { ErrorState } from '../ui/ErrorState';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { StateView } from '../ui/StateView';
import { useMachinePicker } from '../ui/MachinePickerLabel';


const NO_PROJECTS: readonly HostProject[] = [];

/**
 * Automations (mockup `autosPage`, app.js:598): one machine's automations, optionally one
 * project's. The page starts on the most recent session's machine; its picker changes the machine shown.
 */
export function AutomationsScreen({ navigation }: { navigation: NativeStackNavigationProp<Routes> }) {
  const { machine, header } = useMachinePicker('Automations');
  if (machine === undefined) return <View style={styles.page}>
    <EmptyState testID="empty-no-machine" icon="automation" title="No machine paired" text="Add a machine to see its automations." />
    <PageHeader title="Automations" />
  </View>;
  return <MachineAutomations key={machine} machine={machine} header={header} navigation={navigation} />;
}

function MachineAutomations({ machine, header, navigation }: {
  machine: MachineKey; header: { onTitle?: () => void; titleLabel?: string; subtitle?: ReactNode }; navigation: NativeStackNavigationProp<Routes>;
}) {
  const { top, bottom } = useScreenInsets();
  const unreachable = useUnreachable(machine);
  const { rows, loaded, error } = useAutomations(machine);
  const projects = retained(useProjectsOn(machine)) ?? NO_PROJECTS;
  useConnectionBanner(unreachable && rows.length > 0 ? [machine] : []);

  const open = useCallback((id: string) => navigation.push('Automation', { machine, id }), [navigation, machine]);
  const create = () => navigation.push('NewSession', { machine, prefill: { text: NEW_AUTOMATION_REQUEST } });

  // Nothing to list: the loading, empty, error or unreachable state fills the page and holds still instead of
  // scrolling. Automations on screen keep the connection banner or the error as a quiet line above them (D53).
  const failed = !!error && rows.length === 0;
  const empty = rows.length === 0;
  const retry = () => retryAutomations(machine);
  return <View style={styles.page}>
    <ScrollView scrollEnabled={!empty} contentContainerStyle={[styles.list, empty && styles.still, { paddingTop: top - AUTOMATION_ROW_PADDING, paddingBottom: bottom }]}>
      {rows.length === 0 || unreachable ? null : error ? <StateView message={error} onRetry={retry} /> : null}
      {rows.length === 0 && unreachable ? <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />
        : failed ? <ErrorState context="automations" error={error} onRetry={retry} />
        : !loaded ? <LoadingState label="Loading automations" />
        : empty ? <EmptyState testID="empty-automations" icon="automation" title="Nothing on autopilot" text="Ask an agent to run a prompt on a schedule or when a pull request opens." />
        : rows.map(row => <AutomationRow key={row.id} automation={row} project={projectOf(projects, row.cwd)} machine={machine} onOpen={open} />)}
    </ScrollView>
    <PageHeader title="Automations" {...header}
      trailing={<HeaderButton icon="plus" label="New automation" onPress={create} />} />
  </View>;
}
const styles = StyleSheet.create({
  page: { flex: 1 },
  list: { paddingHorizontal: 8, gap: 2 },
  still: { flexGrow: 1 },
  // The list starts a row's padding above the content line; the banner starts on it.
});
