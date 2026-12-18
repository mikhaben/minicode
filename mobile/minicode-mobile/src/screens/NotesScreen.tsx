import { useCallback, useMemo, useState } from 'react';
import { StyleSheet, View } from 'react-native';
import { FlashList, type ListRenderItemInfo } from '@shopify/flash-list';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { isListedProject } from '@minicode/core';
import type { Note } from '@minicode/protocol';
import type { Routes } from '../app/types';
import { useConnection, useMachineState, type MachineKey } from '../data/machines';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { NOTE_ROW_PADDING, NoteRow } from '../features/notes/NoteRow';
import { LoadingState } from '../ui/LoadingState';
import { NO_CONTENT_ANCHOR } from '../ui/listAnchor';
import { ScopeLabel } from '../ui/ScopeLabel';
import { noteInProject, useNotes } from '../features/notes/useNotes';
import { openSheet } from '../sheets/sheetContext';
import { space } from '../theme/type';
import { EmptyState } from '../ui/EmptyState';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { ErrorState } from '../ui/ErrorState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { StateView } from '../ui/StateView';
import { useMachinePicker } from '../ui/MachinePickerLabel';


/**
 * Notes (mockup `notesPage`, app.js:509): one machine's notes, newest first, all of them or one
 * project's together with the machine's own. It starts on the most recent session's machine; the
 * header picks the project and the machine; + starts a note in edit mode. Offline the list stays
 * readable under the connection banner (D53); with nothing listed, the page says the machine cannot answer.
 */
export function NotesScreen({ navigation }: { navigation: NativeStackNavigationProp<Routes> }) {
  const { machine, several, pick } = useMachinePicker('Notes');
  if (machine === undefined) return <View style={{ flex: 1 }}>
    <EmptyState testID="empty-no-machine" icon="note2" title="No machine paired" text="Add a machine to see its notes." />
    <PageHeader title="Notes" />
  </View>;
  return <NotesList key={machine} navigation={navigation} machineKey={machine} several={several} onMachine={pick} />;
}

function NotesList({ navigation, machineKey, several, onMachine }: { navigation: NativeStackNavigationProp<Routes>; machineKey: MachineKey; several: boolean; onMachine: (machine: MachineKey) => void }) {
  const { top, bottom } = useScreenInsets();
  const online = useConnection(machineKey)?.status.kind === 'open';
  const machineName = useMachineState(machineKey)?.name ?? machineKey;
  const unreachable = useUnreachable(machineKey);
  const index = useSessionIndex(machineKey);
  const projects = useIndexValue(index, current => current.getProjects());
  const [projectId, setProjectId] = useState<string>();
  const project = projectId === undefined ? undefined : projects.find(item => item.id === projectId);
  const { notes, all, loaded, error, reload } = useNotes(machineKey, projectId);
  const byId = useMemo(() => new Map(projects.map(item => [item.id, item])), [projects]);
  useConnectionBanner(unreachable && notes.length > 0 ? [machineKey] : []);

  const open = useCallback((id: string) => navigation.push('Note', { machine: machineKey, noteId: id }), [navigation, machineKey]);
  const renderItem = useCallback(({ item }: ListRenderItemInfo<Note>) => (
    <NoteRow note={item} project={item.scope?.kind === 'project' ? byId.get(item.scope.projectId) : undefined} machine={machineKey} showScope={projectId === undefined} onOpen={open} />
  ), [byId, machineKey, open, projectId]);

  async function pick() {
    const counts: Record<string, number> = {};
    const listed = projects.filter(isListedProject);
    for (const item of listed) counts[item.id] = all.filter(note => noteInProject(note, item.id)).length;
    const choice = await openSheet('projects', { mode: 'notes', machineKey, ...(projectId === undefined ? {} : { selected: projectId }), machines: several, projects: listed, counts, total: all.length });
    if (choice?.kind === 'project') setProjectId(choice.projectId);
    else if (choice?.kind === 'machine') onMachine(choice.machine);
  }

  const label = `${project?.name ?? 'All projects'}, ${machineName}`;
  // Notes on screen keep the error as a quiet line above them (D53); with none, the page says it.
  const empty = unreachable ? <Unreachable machineKey={machineKey} machineName={unreachable.name} state={unreachable.state} />
    : error ? <ErrorState context="notes" error={error} onRetry={reload} />
    : !loaded ? <LoadingState label="Loading notes" />
    : <EmptyState testID="empty-notes" icon="note2" title="Not a single scribble" text="Keep a good reply with the note button under it, or tap + and write your own." />;
  const content = { paddingTop: top - NOTE_ROW_PADDING, paddingHorizontal: space.sm, paddingBottom: bottom };
  return <View style={styles.page}>
    {/* Nothing to list: the empty state holds still instead of scrolling. */}
    {notes.length === 0 ? <View style={[styles.page, content]}>{empty}</View>
      : <FlashList testID="notes-list" data={notes} renderItem={renderItem} keyExtractor={keyOf} maintainVisibleContentPosition={NO_CONTENT_ANCHOR} ListHeaderComponent={!unreachable && error ? <StateView message={error} onRetry={reload} /> : null} contentContainerStyle={content} />}
    <PageHeader title="Notes" onTitle={() => { void pick(); }} titleLabel={label}
      subtitle={<ScopeLabel {...(project ? { project } : {})} name={project?.name ?? 'All projects'} machineKey={machineKey} machineName={machineName} chevron />}
      trailing={<HeaderButton icon="plus" label="New note" disabled={!online}
        onPress={() => navigation.push('Note', { machine: machineKey, noteId: crypto.randomUUID(), edit: true, create: projectId === undefined ? {} : { projectId } })} />} />
  </View>;
}
function keyOf(note: Note) { return note.id; }

const styles = StyleSheet.create({
  page: { flex: 1 },
  // The list starts a row's padding above the content line; the banner starts on it.
});
