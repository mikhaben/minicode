import { useCallback, useRef, useState } from 'react';
import { FlatList, StyleSheet, View } from 'react-native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { automationRunPlace, clockTimesIn, formatDayTime, type Automation, type AutomationRun } from '@minicode/core';
import { useClock } from '@minicode/ui-native';
import { retained, type Routes } from '../app/types';
import type { MachineKey } from '../data/machines';
import { getSessionIndex } from '../data/sessionIndex';
import { RunDot, useMinute } from '../features/automations/AutomationRow';
import { MissingAutomation } from '../features/automations/MissingAutomation';
import { projectOf, runDetail, runSessionOf, runStatus } from '../features/automations/model';
import { useProjectsOn } from '../features/automations/scope';
import { useAutomationRuns, useAutomations } from '../features/automations/store';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { EmptyState } from '../ui/EmptyState';
import { ErrorState } from '../ui/ErrorState';
import { GroupItem } from '../ui/Group';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Pagination, PAGE_SIZE, ScrollPageToTop } from '../ui/Pagination';
import { Row } from '../ui/Row';
import { StateView } from '../ui/StateView';


type Props = { machine: MachineKey; id: string; navigation: NativeStackNavigationProp<Routes> };

export function AutomationRunsScreen({ machine, id, navigation }: Props) {
  const automations = useAutomations(machine);
  const automation = automations.rows.find(row => row.id === id);
  if (!automation) return <MissingAutomation machine={machine} title="Runs" state={automations} />;
  return <View style={styles.page}>
    <Runs machine={machine} automation={automation} navigation={navigation} />
    <PageHeader title="Runs" subtitle={automation.name} />
  </View>;
}

function Runs({ machine, automation, navigation }: { machine: MachineKey; automation: Automation; navigation: Props['navigation'] }) {
  const { top, bottom } = useScreenInsets();
  const unreachable = useUnreachable(machine);
  const { state, reload } = useAutomationRuns(machine, automation.id, `${automation.lastRunAt ?? ''}:${automation.lastRunStatus ?? ''}:${automation.updatedAt}`);
  const runs = retained(state);
  const projects = retained(useProjectsOn(machine)) ?? [];
  const now = useMinute();
  const clock = useClock();
  const [asked, setAsked] = useState(0);
  const list = useRef<FlatList<AutomationRun>>(null);
  const toTop = useCallback(() => list.current?.scrollToOffset({ offset: 0, animated: false }), []);
  useConnectionBanner(runs ? [machine] : []);
  if (!runs?.length) return <View style={[styles.page, { paddingTop: top }]}>
    {state.kind === 'error' ? <ErrorState context="automations" error={state.message} onRetry={reload} />
      : runs ? <EmptyState testID="empty-automation-runs" icon="clock" title="No runs yet" />
      : unreachable ? <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />
      : <LoadingState label="Loading runs" />}
  </View>;
  const page = Math.min(asked, Math.ceil(runs.length / PAGE_SIZE) - 1);
  const shown = runs.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE);
  const open = (sessionId: string) => {
    const projectId = getSessionIndex(machine).getSummary(sessionId)?.projectId ?? projectOf(projects, automation.cwd)?.id;
    navigation.push('Chat', { machine, sessionId, ...(projectId === undefined ? {} : { projectId }) });
  };
  return <ScrollPageToTop.Provider value={toTop}>
    <FlatList ref={list} data={shown} keyExtractor={run => run.id} initialNumToRender={PAGE_SIZE} contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}
      ListHeaderComponent={state.kind === 'error' ? <StateView message={state.message} onRetry={reload} /> : null}
      ListFooterComponent={runs.length <= PAGE_SIZE ? null : <Pagination page={page} total={runs.length} onPrevious={() => setAsked(page - 1)} onNext={() => setAsked(page + 1)} />}
      renderItem={({ item: run, index }) => {
        const sessionId = runSessionOf(run, machine);
        const title = formatDayTime(run.scheduledFor, now, clock);
        const hint = run.session ? automationRunPlace(run).hint : null;
        const detail = clockTimesIn([runDetail(run, now), hint].filter(Boolean).join(' · '), clock);
        return <GroupItem index={index} count={shown.length}>
          <Row title={title} subtitle={detail} wrap lead={<RunDot status={run.status} />} chevron={!!sessionId}
            accessibilityLabel={`${title}, ${detail}`} accessibilityValue={runStatus(run.status).label} onPress={sessionId ? () => open(sessionId) : undefined} />
        </GroupItem>;
      }} />
  </ScrollPageToTop.Provider>;
}
const styles = StyleSheet.create({ page: { flex: 1 }, content: { paddingHorizontal: 14 } });
