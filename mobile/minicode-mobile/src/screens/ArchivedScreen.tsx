import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { FlatList, Pressable, StyleSheet, View } from 'react-native';
import { host } from '@minicode/host';
import { formatRelative, isListedProject, projectTitle, type SessionRow } from '@minicode/core';
import type { HostProject, SessionsArchivePage } from '@minicode/protocol';
import { useClientCommands } from '../app/ClientContext';
import { updateProject } from '../data/appearance';
import { useConnection, useMachineState, type MachineKey } from '../data/machines';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { rowTitle } from '../features/home/RowBody';
import { deleteSession, unarchiveSession } from '../features/home/sessionActions';
import { runSessionMenu } from '../features/home/sessionMenu';
import { Icon } from '../ui/Icon';
import { Pagination, PAGE_SIZE, ScrollPageToTop } from '../ui/Pagination';
import { useTheme } from '../theme/ThemeProvider';
import { openSheet } from '../sheets/sheetContext';
import { errorMessage } from '../app/types';
import { listFailureBanner } from '../app/failure';
import { EmptyState } from '../ui/EmptyState';
import { ErrorState } from '../ui/ErrorState';
import { Group, GroupItem } from '../ui/Group';
import { GroupLabel } from '../ui/GroupLabel';
import { LoadingState } from '../ui/LoadingState';
import { useConnectionBanner, useListFailureBanner } from '../ui/ConnectionBanner';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { useMachinePicker } from '../ui/MachinePickerLabel';
import { projectLead } from '../ui/ProjectMark';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { StateView } from '../ui/StateView';


/**
 * Archived (mockup `archivedPage`, app.js:349-357; root D21): the picked machine's archived
 * projects, then its archived sessions, newest first, each with Unarchive. A session opens its chat
 * on tap; a long press opens its menu in the archived mode (Rename, Unarchive, Delete). While the
 * machine cannot take a change, the list stays under its banner and only opens chats.
 */
export function ArchivedScreen({ onOpen }: { onOpen: (session: SessionRow, machine: MachineKey) => void }) {
  const { top, bottom } = useScreenInsets();
  const { machine, header } = useMachinePicker('Archived');
  return <View style={styles.page}>
    {machine === undefined
      ? <View style={[styles.empty, { paddingTop: top }]}><EmptyState testID="empty-no-machine" icon="archive" title="No machine paired" text="Add a machine to see its archived sessions." /></View>
      : <MachineArchived key={machine} machine={machine} onOpen={onOpen} top={top} bottom={bottom} />}
    <PageHeader title="Archived" {...header} />
  </View>;
}

function MachineArchived({ machine, onOpen, top, bottom }: { machine: MachineKey; onOpen: (session: SessionRow, machine: MachineKey) => void; top: number; bottom: number }) {
  const client = useClientCommands();
  const machineName = useMachineState(machine)?.name ?? machine;
  const unreachable = useUnreachable(machine);
  const online = useConnection(machine)?.status.kind === 'open';
  const index = useSessionIndex(machine);
  const status = useIndexValue(index, current => current.getStatus());
  const projects = useIndexValue(index, current => current.getProjects());
  const changes = useIndexValue(index, current => current.getRowItems(true));
  const [result, setResult] = useState<SessionsArchivePage>();
  const [page, setPage] = useState(0);
  const [round, setRound] = useState(0);
  const list = useRef<FlatList<SessionRow>>(null);
  const toTop = useCallback(() => list.current?.scrollToOffset({ offset: 0, animated: false }), []);
  const request = useMemo(() => ({ machine, online, page, round, changes }), [machine, online, page, round, changes]);
  const [settled, setSettled] = useState<typeof request>();
  const loading = online && settled !== request;
  const [error, setError] = useState<string>();
  const theme = useTheme();
  useEffect(() => {
    if (!request.online) return;
    const controller = new AbortController();
    void host.call('sessions.archive', { offset: request.page * PAGE_SIZE, limit: PAGE_SIZE }, { env: request.machine, signal: controller.signal }).then(value => {
      if (controller.signal.aborted) return;
      if (request.page > 0 && request.page * PAGE_SIZE >= value.total) { setPage(value => value - 1); return; }
      setResult(value); setError(undefined);
    }, failure => { if (!controller.signal.aborted) setError(errorMessage(failure)); }).finally(() => { if (!controller.signal.aborted) setSettled(request); });
    return () => controller.abort();
  }, [request]);
  const [now] = useState(Date.now);
  const shelved = projects.filter(project => project.archived && isListedProject(project));
  const sessions = result?.sessions ?? [];
  const byId = new Map(projects.map(project => [project.id, project]));
  useConnectionBanner(result ? [machine] : []);
  useListFailureBanner(status.error && online && status.loaded && (shelved.length > 0 || sessions.length > 0) ? { machine, info: listFailureBanner(status.error, machineName) } : undefined);
  if (!result && !online) return <View style={[styles.empty, { paddingTop: top }]}>{unreachable ? <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} sessions /> : <LoadingState label="Loading archived sessions" />}</View>;
  if (status.error && (!status.loaded || !shelved.length && !sessions.length)) return <View style={[styles.empty, { paddingTop: top }]}><ErrorState context="sessions" error={status.error} onRetry={() => index.retry()} /></View>;
  if (!status.loaded || (!result && loading)) return <View style={[styles.empty, { paddingTop: top }]}><LoadingState label="Loading archived sessions" /></View>;
  if (!result && error) return <View style={[styles.empty, { paddingTop: top }]}><StateView message={error} onRetry={() => setRound(value => value + 1)} /></View>;
  if (!shelved.length && !sessions.length) return <View style={[styles.empty, { paddingTop: top }]}>
    <EmptyState testID="empty-archived" icon="archive" title="The attic is empty" text="Hold a session on Home and choose Archive to tuck it away up here." />
  </View>;
  const refresh = () => setRound(value => value + 1);
  const actions = (session: SessionRow) => <View style={styles.actions}>
    <HeaderButton icon="undo" label="Unarchive" disabled={!online || loading} onPress={() => { void unarchiveSession(client, { machine }, session).then(refresh); }} />
    <Pressable accessibilityRole="button" accessibilityLabel="Delete" accessibilityState={{ disabled: !online || loading }} disabled={!online || loading} style={styles.delete} onPress={() => {
      void openSheet('delete-confirm', { title: rowTitle(session), machine: machineName }).then(yes => { if (yes) void deleteSession(client, { machine }, session).then(refresh); });
    }}><Icon name="trash" size={20} color={theme.failed} /></Pressable>
  </View>;
  const header = <>
    {error ? <StateView message={error} onRetry={refresh} /> : null}
    {shelved.length > 0 && <Group label="Projects" first>
      {shelved.map(project => <ArchivedProject key={project.id} machine={machine} project={project} online={online} />)}
    </Group>}
    {sessions.length > 0 && <GroupLabel value="Sessions" first={!shelved.length} />}
  </>;
  return <ScrollPageToTop.Provider value={toTop}><FlatList ref={list} data={sessions} keyExtractor={session => session.id} ListHeaderComponent={header} ListFooterComponent={result ? <Pagination page={page} total={result.total} disabled={!online || loading || !!error} onPrevious={() => setPage(value => value - 1)} onNext={() => setPage(value => value + 1)} /> : null}
    contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}
    renderItem={({ item: session, index: position }) => {
      const project = byId.get(session.projectId);
      return <GroupItem index={position} count={sessions.length}>
        <Row title={rowTitle(session)} subtitle={`${project ? projectTitle(project) : session.projectId} · ${formatRelative(session.updatedAt, now)}`}
          accessibilityLabel={rowTitle(session)} trailing={actions(session)}
          onPress={() => onOpen(session, machine)} {...(online ? { onLongPress: () => { void runSessionMenu(client, { machine }, session, { machineName }).then(refresh); } } : {})} />
      </GroupItem>;
    }} /></ScrollPageToTop.Provider>;
}
function ArchivedProject({ machine, project, online }: { machine: MachineKey; project: HostProject; online: boolean }) {
  return <Row title={projectTitle(project)} accessibilityLabel={projectTitle(project)} subtitle={project.cwd} lead={projectLead(project, machine, 18)}
    trailing={<HeaderButton icon="undo" label="Unarchive" disabled={!online} onPress={() => { void updateProject(machine, project.id, { archived: false }); }} />} />;
}
const styles = StyleSheet.create({ page: { flex: 1 }, content: { paddingHorizontal: 14 }, empty: { flex: 1 }, actions: { flexDirection: 'row', alignItems: 'center' }, delete: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' } });
