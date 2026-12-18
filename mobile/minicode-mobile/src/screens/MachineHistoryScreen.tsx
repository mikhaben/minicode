import { useState } from 'react';
import { ScrollView, StyleSheet, View } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { formatClock, formatDate, HISTORY_PAGE, machineEventTitle } from '@minicode/core';
import type { Routes } from '../app/types';
import { useClock } from '@minicode/ui-native';
import { useSavedMachines } from '../data/machineList';
import { useMachineState } from '../data/machines';
import { EmptyState } from '../ui/EmptyState';
import { ErrorState } from '../ui/ErrorState';
import { Group } from '../ui/Group';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';


/**
 * This iPhone's history with one machine, newest first, pushed from the machine's page (D118). It
 * shows one page of events and a row that shows the next page of older ones.
 */
export function MachineHistoryScreen({ route }: NativeStackScreenProps<Routes, 'MachineHistory'>) {
  const { machineId } = route.params;
  const { top, bottom } = useScreenInsets();
  const clock = useClock();
  const saved = useSavedMachines().find(item => item.environmentId === machineId);
  const name = useMachineState(machineId)?.name ?? saved?.name;
  const [shown, setShown] = useState(HISTORY_PAGE);
  // Dates read against the time the page opened, each with its time on this iPhone's clock.
  const [now] = useState(Date.now);
  if (!saved || !name) return <View style={styles.page}>
    <View style={[styles.page, { paddingTop: top }]}><ErrorState context="machine" error="This machine is no longer listed." /></View>
    <PageHeader title="History" />
  </View>;
  const older = Math.min(HISTORY_PAGE, saved.history.length - shown);
  if (saved.history.length === 0) return <View style={styles.page}>
    <View style={[styles.page, { paddingTop: top }]}><EmptyState icon="clock" title="No history yet" /></View>
    <PageHeader title="History" subtitle={name} />
  </View>;
  return <View style={styles.page}>
    <ScrollView contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
      <Group>
        {saved.history.slice(0, shown).map((event, index) => <Row key={index} title={machineEventTitle(event, name, 'this iPhone')} value={`${formatDate(event.at, now)}, ${formatClock(event.at, clock)}`} />)}
        {older > 0 && <Row title={`Show ${older} older`} onPress={() => setShown(count => count + HISTORY_PAGE)} />}
      </Group>
    </ScrollView>
    <PageHeader title="History" subtitle={name} />
  </View>;
}
const styles = StyleSheet.create({ page: { flex: 1 }, content: { paddingHorizontal: 14 } });
