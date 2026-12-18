import { useRef, useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { usePreventRemove } from '@react-navigation/native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { host } from '@minicode/host';
import { deleteNote, formatRelative, isListedProject, noteScopeLabel, projectForCwd, upsertNote } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { HostProject, Note, NoteScope } from '@minicode/protocol';
import { Markdown } from '../chat/Markdown';
import { NoteImagesContext } from '../chat/markdownNodes';
import { errorMessage, type Routes } from '../app/types';
import { useConnection, useMachineState, type MachineKey } from '../data/machines';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { jsonEqual } from '../data/storeKit';
import { Clocked } from '../features/automations/AutomationRow';
import { rowTitle } from '../features/home/RowBody';
import { refreshNotes } from '../features/notes/feed';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { ScopeLabel } from '../ui/ScopeLabel';
import { useNote } from '../features/notes/useNotes';
import { openSheet } from '../sheets/sheetContext';
import { font, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { DoneBar, useDoneBarHeight } from '../ui/DoneBar';
import { ErrorState } from '../ui/ErrorState';
import { Group } from '../ui/Group';
import { KeyboardInput } from '../ui/KeyboardInput';
import { MarkdownInput } from '../ui/MarkdownInput';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { StateView } from '../ui/StateView';
import { TextButton } from '../ui/TextButton';
import { toast } from '../ui/Toast';


type Navigation = NativeStackNavigationProp<Routes>;
const MACHINE: NoteScope = { kind: 'machine' };

/**
 * A note on its route's machine (mockup `notePage`, app.js:517): read, or edited in place with
 * Done at the bottom. A new note opens in edit mode and can move to another machine before its
 * first save (`onMachine` changes the route). Only Done saves; leaving the page with edits asks
 * whether to discard them (D83). While the machine cannot take a change, its banner says why: the
 * note reads but does not open for editing, and an open draft stays until Done can save it.
 */
export function NoteScreen({ params, navigation, onMachine }: { params: Routes['Note']; navigation: Navigation; onMachine: (machine: MachineKey) => void }) {
  const machineKey = params.machine;
  const { note, loaded, error, reload } = useNote(machineKey, params.noteId);
  const [editing, setEditing] = useState(params.edit === true);
  const unreachable = useUnreachable(machineKey);
  if (!note && !(params.create && editing)) return <Missing machineKey={machineKey} unreachable={unreachable} message={error ?? (loaded ? 'This note was deleted' : 'Loading note')} loading={!loaded && !error} retry={error ? reload : undefined} />;
  return editing
    ? <Editor noteId={params.noteId} existing={note} create={params.create} machineKey={machineKey} onMachine={onMachine} navigation={navigation} onClose={() => setEditing(false)} error={error} reload={reload} />
    : <NoteView note={note!} machineKey={machineKey} navigation={navigation} onEdit={() => setEditing(true)} error={error} reload={reload} />;
}

/** Without the note: why its machine cannot answer, else loading or the error. */
function Missing({ machineKey, unreachable, message, loading, retry }: {
  machineKey: MachineKey; unreachable: ReturnType<typeof useUnreachable>; message: string; loading: boolean; retry?: () => void;
}) {
  const { top } = useScreenInsets();
  return <View style={plain.page}>
    <View style={[plain.page, { paddingTop: top }]}>
      {unreachable ? <Unreachable machineKey={machineKey} machineName={unreachable.name} state={unreachable.state} />
        : loading ? <LoadingState label={message} /> : <ErrorState context="notes" error={message} onRetry={retry} />}
    </View>
    <PageHeader title="Note" />
  </View>;
}

function NoteView({ note, machineKey, navigation, onEdit, error, reload }: { note: Note; machineKey: MachineKey; navigation: Navigation; onEdit: () => void; error?: string; reload: () => void }) {
  const styles = useStyles(makeStyles);
  const { top, bottom } = useScreenInsets();
  useConnectionBanner([machineKey]);
  const machineName = useMachineState(machineKey)?.name ?? machineKey;
  const online = useConnection(machineKey)?.status.kind === 'open';
  const index = useSessionIndex(machineKey);
  const projects = useIndexValue(index, current => current.getProjects());
  const { scope } = note;
  const scoped = scope?.kind === 'project' ? projects.find(item => item.id === scope.projectId) : undefined;

  // The session's own row names its project, else the project that holds its folder; with neither, the chat finds it (D63).
  const sessionId = note.sourceSessionId ?? undefined;
  const summary = useIndexValue(index, current => sessionId ? current.getSummary(sessionId) : undefined);
  const sourceProject = summary?.projectId ?? (note.sourceCwd ? projectForCwd(projects, note.sourceCwd)?.id : undefined);
  const openSource = sessionId ? () => navigation.push('Chat', {
    machine: machineKey, sessionId, ...(sourceProject === undefined ? {} : { projectId: sourceProject }), ...(note.sourceBlockId ? { blockId: note.sourceBlockId } : {}),
  }) : undefined;

  return <View style={plain.page}>
    <ScrollView contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
      {error && <StateView message={error} onRetry={reload} />}
      {openSource && <Group><Row title={`From ${summary ? rowTitle(summary) : 'a session'}`} icon="link" chevron onPress={openSource} /></Group>}
      <View style={styles.body}><NoteImagesContext.Provider value={machineKey}><Markdown text={note.body} /></NoteImagesContext.Provider></View>
    </ScrollView>
    <PageHeader title={note.title || 'Untitled'}
      subtitle={<ScopeLabel {...(scoped ? { project: scoped } : {})} name={noteScopeLabel(note.scope, projects)} machineKey={machineKey} machineName={machineName} tone="subtitle"
        tail={<><Text style={styles.sub}>·</Text><Clocked format={now => formatRelative(note.updatedAt, now)} style={styles.sub} /></>} />}
      trailing={<TextButton label="Edit" disabled={!online} onPress={onEdit} />} />
  </View>;
}

type Draft = { title: string; body: string; scope: NoteScope };

function Editor({ noteId, existing, create, machineKey, onMachine, navigation, onClose, error, reload }: {
  noteId: string; existing?: Note; create?: { projectId?: string }; machineKey: MachineKey; onMachine: (machine: MachineKey) => void; navigation: Navigation; onClose: () => void; error?: string; reload: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { top } = useScreenInsets();
  const doneHeight = useDoneBarHeight();
  useConnectionBanner([machineKey]);
  const machineName = useMachineState(machineKey)?.name ?? machineKey;
  const online = useConnection(machineKey)?.status.kind === 'open';
  const index = useSessionIndex(machineKey);
  const projects: readonly HostProject[] = useIndexValue(index, current => current.getProjects());
  const [baseline] = useState<Draft>(() => ({
    title: existing?.title ?? '', body: existing?.body ?? '',
    scope: existing?.scope ?? (create?.projectId ? { kind: 'project', projectId: create.projectId } : MACHINE),
  }));
  const remote: Draft = existing ? { title: existing.title, body: existing.body, scope: existing.scope ?? MACHINE } : baseline;
  const [edits, setEdits] = useState<Partial<Draft>>({});
  const draft: Draft = { ...remote, ...edits };
  const [sheet, setSheet] = useState(false);
  const [saving, setSaving] = useState(false);
  const writing = useRef(false);
  const deleted = useRef(false);

  const empty = !draft.title.trim() && !draft.body.trim();
  const dirty = draft.title !== remote.title || draft.body !== remote.body || !jsonEqual(draft.scope, remote.scope);
  // Done closes without a write when nothing changed or a new note is still empty.
  const worthSaving = existing ? dirty : !empty;
  // A swipe or Back with unsaved edits asks first; a confirmed delete leaves at once.
  usePreventRemove(worthSaving && !saving, ({ data }) => {
    if (deleted.current) { navigation.dispatch(data.action); return; }
    void ask(() => openSheet('note-discard', {})).then(discard => { if (discard) navigation.dispatch(data.action); });
  });

  /**
   * Writes the draft; the scope is sent only when it was chosen, so a scope this app cannot write is
   * never sent back. Done is the only save, so its title is final: a note still slugged untitled
   * takes its slug from it (`finalizeSlug`).
   */
  async function save(value: Draft): Promise<boolean> {
    try {
      const scopeChanged = !existing || !jsonEqual(value.scope, remote.scope);
      await upsertNote(host, { id: noteId, title: value.title.trim(), body: value.body, ...(scopeChanged ? { scope: value.scope } : {}), finalizeSlug: true }, { env: machineKey });
      await refreshNotes(machineKey);
      return true;
    } catch (error) {
      toast({ text: errorMessage(error) });
      return false;
    }
  }
  async function done() {
    if (writing.current) return;
    if (!worthSaving) {
      if (existing) onClose(); else navigation.goBack();
      return;
    }
    writing.current = true;
    setSaving(true);
    const saved = await save(draft);
    writing.current = false;
    setSaving(false);
    if (saved) onClose();
  }
  /** Hides the floating Done while a sheet is open, so its glow never tints the sheet (mockup app.css:788). */
  async function ask<T>(open: () => Promise<T>): Promise<T> {
    setSheet(true);
    try { return await open(); } finally { setSheet(false); }
  }
  function change<K extends keyof Draft>(field: K, value: Draft[K]) {
    setEdits(current => {
      const next = { ...current, [field]: value };
      if (jsonEqual(value, remote[field])) delete next[field];
      return next;
    });
  }
  /** A saved note stays on its machine; a new one can still move to another before its first save. */
  async function pickScope() {
    const choice = await ask(() => openSheet('projects', {
      mode: 'note', machineKey, machines: !existing, projects: projects.filter(isListedProject), ...(draft.scope.kind === 'project' ? { selected: draft.scope.projectId } : {}),
    }));
    if (choice?.kind === 'project') change('scope', choice.projectId === undefined ? MACHINE : { kind: 'project', projectId: choice.projectId });
    else if (choice?.kind === 'machine' && choice.machine !== machineKey) { onMachine(choice.machine); change('scope', MACHINE); }
  }
  async function remove() {
    if (!existing) return;
    if (!await ask(() => openSheet('note-delete', { title: existing.title }))) return;
    try {
      await deleteNote(host, existing.id, { env: machineKey });
      await refreshNotes(machineKey);
    } catch (error) {
      toast({ text: errorMessage(error) });
      return;
    }
    toast({ text: 'Note deleted' });
    deleted.current = true;
    navigation.goBack();
  }

  const { scope } = draft;
  const scoped = scope.kind === 'project' ? projects.find(item => item.id === scope.projectId) : undefined;
  const scopeName = noteScopeLabel(scope, projects);
  return <View style={plain.page}>
    <ScrollView automaticallyAdjustKeyboardInsets keyboardShouldPersistTaps="handled" keyboardDismissMode="interactive" contentContainerStyle={[styles.editor, { paddingTop: top, paddingBottom: doneHeight + 60 }]}>
      {error && <StateView message={error} onRetry={reload} />}
      <KeyboardInput accessibilityLabel="Title" editable={!saving} placeholder="Title" placeholderTextColor={theme.textTertiary} value={draft.title} onChangeText={title => change('title', title)} style={styles.titleInput} />
      <Pressable accessibilityRole="button" accessibilityLabel={`Scope, ${scopeName}, ${machineName}`} disabled={saving} onPress={() => { void pickScope(); }} style={styles.scope}>
        <ScopeLabel large {...(scoped ? { project: scoped } : {})} name={scopeName} machineKey={machineKey} machineName={machineName} chevron />
      </Pressable>
      <MarkdownInput accessibilityLabel="Note" editable={!saving} value={draft.body} onChangeText={body => change('body', body)} />
    </ScrollView>
    <PageHeader title={existing ? 'Edit note' : 'New note'} trailing={existing ? <TextButton label="Delete" tone="danger" disabled={!online || saving} onPress={() => { void remove(); }} /> : undefined} />
    {!sheet && <DoneBar disabled={!online || saving} onPress={() => { void done(); }} />}
  </View>;
}

const plain = StyleSheet.create({ page: { flex: 1 } });
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  content: { paddingHorizontal: 14, gap: space.md },
  body: { paddingHorizontal: 2 },
  sub: { color: theme.textTertiary, fontSize: font.meta },
  editor: { paddingHorizontal: 14 },
  titleInput: { color: theme.text, fontSize: 22, fontWeight: '600', paddingTop: 6, paddingBottom: 10, paddingHorizontal: 2 },
  scope: { alignSelf: 'flex-start', maxWidth: '100%', marginLeft: 2, marginTop: space.xs, marginBottom: space.xl },
});
