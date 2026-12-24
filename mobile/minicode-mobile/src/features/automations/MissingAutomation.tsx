import { StyleSheet, View } from 'react-native';
import type { MachineKey } from '../../data/machines';
import { ErrorState } from '../../ui/ErrorState';
import { LoadingState } from '../../ui/LoadingState';
import { Unreachable, useUnreachable } from '../../ui/MachineGate';
import { PageHeader, useScreenInsets } from '../../ui/PageHeader';
import { retryAutomations, type AutomationsState } from './store';


export function MissingAutomation({ machine, title, state: { loaded, error } }: { machine: MachineKey; title: string; state: AutomationsState }) {
  const { top } = useScreenInsets();
  const unreachable = useUnreachable(machine);
  return <View style={styles.page}>
    <View style={[styles.page, { paddingTop: top }]}>
      {unreachable ? <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />
        : !loaded && !error ? <LoadingState label="Loading automation" />
        : <ErrorState context="automations" error={error ?? 'This automation was deleted'} onRetry={error ? () => retryAutomations(machine) : undefined} />}
    </View>
    <PageHeader title={title} />
  </View>;
}
const styles = StyleSheet.create({ page: { flex: 1 } });
