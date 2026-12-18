import { useCallback } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { BottomSheetFlatList, BottomSheetSectionList } from '@gorhom/bottom-sheet';
import { host, type Subscription } from '@minicode/host';
import { canCompact, COMPACT_COMMAND, commandsAsSkills, mergeCatalog, rankSkills, slashKinds, type Skill, type SkillCatalog, type SlashKinds } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { Note } from '@minicode/protocol';
import { retained } from '../app/types';
import type { MachineKey } from '../data/machines';
import { useNotes } from '../features/notes/useNotes';
import { font } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { ErrorState } from '../ui/ErrorState';
import { GroupLabel } from '../ui/GroupLabel';
import { Icon } from '../ui/Icon';
import { LoadingState } from '../ui/LoadingState';
import { StateView } from '../ui/StateView';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetTile } from './sheetParts';
import { useSheetReady, type SheetContentProps } from './sheetContext';
import { useCatalogRead } from './useCatalogRead';
import { operatorTint } from '../chat/operatorTint';


/**
 * `mcp` once the composer knows its session's folder and harness; `objectives`, the count already
 * there, where objectives are offered; `operator`, whether it is on, where Operator is offered.
 */
/** `queuedEdit`: a queued message's edit, which takes files and skills but no note card. */
export type AttachSheetProps = { mcp: boolean; objectives?: number; operator?: boolean; queuedEdit?: boolean };

/**
 * "Attach" (mockup app.js:735-739; D107): the three pickers, Operator (checked while on) and
 * Objective (a chevron once there is a list to open), then MCP tools, Notes and Skills, which open
 * their own sheets.
 */
export function AttachSheet({ mcp, objectives, operator, queuedEdit = false, resolve }: SheetContentProps<'attach'>) {
  const theme = useTheme();
  const more = <Icon name="right" size={16} color={theme.textFaint} />;
  return <View>
    <SheetHeader title="Attach" />
    <SheetRow role="button" title="Camera" lead={<SheetTile icon="camera" />} onPress={() => resolve('camera')} />
    <SheetRow role="button" title="Photos" lead={<SheetTile icon="image" />} onPress={() => resolve('photos')} />
    <SheetRow role="button" title="Files" lead={<SheetTile icon="file" />} onPress={() => resolve('files')} />
    {operator !== undefined && <SheetRow role="button" title="Operator" subtitle="Every project and session on this machine" lead={<SheetTile icon="operator" color={operatorTint(theme).glyph} />}
      on={operator} {...(operator ? { accessibilityLabel: 'Operator, on' } : {})} onPress={() => resolve('operator')} />}
    {objectives !== undefined && <SheetRow role="button" title="Objective" lead={<SheetTile icon="target" />} {...(objectives > 0 ? { tail: more } : {})} onPress={() => resolve('objective')} />}
    {mcp && <SheetRow role="button" title="MCP tools" lead={<SheetTile icon="mcp" />} tail={more} onPress={() => resolve('mcp')} />}
    {!queuedEdit && <SheetRow role="button" title="Notes" lead={<SheetTile icon="note2" />} tail={more} onPress={() => resolve('notes')} />}
    <SheetRow role="button" title="Skills" lead={<SheetTile icon="slash" />} tail={more} onPress={() => resolve('commands')} />
  </View>;
}

export type AttachNotesProps = { machineKey: MachineKey };

/** "Attach a note" (mockup app.js:742): the machine's notes; the list mounts once the sheet has opened. */
export function AttachNotesSheet({ machineKey, resolve }: SheetContentProps<'attach-notes'>) {
  const styles = useStyles(makeStyles);
  const ready = useSheetReady();
  const { notes, loaded, error, reload } = useNotes(machineKey);
  const content = !ready || (!loaded && !error) ? <LoadingState inline label="Loading notes" />
    : error && !notes.length ? <ErrorState inline context="notes" error={error} onRetry={reload} />
    : !notes.length ? <StateView message="No notes here" />
    : <BottomSheetFlatList data={notes as Note[]} keyExtractor={(note: Note) => note.id} initialNumToRender={12} windowSize={7} showsVerticalScrollIndicator={false}
      renderItem={({ item }: { item: Note }) => <SheetRow role="button" title={item.title || 'Untitled'}
        lead={<SheetTile icon="note2" />} onPress={() => resolve(item)} />} />;
  return <View style={styles.sheet}>
    <SheetHeader title="Attach a note" />
    {error && notes.length > 0 && <StateView message={error} onRetry={reload} />}
    {content}
  </View>;
}

/** A chat lists its session's commands; a new session, before it exists, lists the project's skills. */
export type CommandsSheetProps = { machine: string } & ({ sessionId: string; harness?: string | undefined } | { projectId: string });

/** The project's skills from one `skills` topic snapshot, for a session that does not exist yet. */
function projectSkills(projectId: string, env: string, signal?: AbortSignal): Promise<SkillCatalog> & { cancel(): void } {
  let cancelRead = () => {};
  const promise = new Promise<SkillCatalog>((resolve, reject) => {
    let done = false;
    let subscription: Subscription | undefined;
    const finish = () => { done = true; subscription?.close(); signal?.removeEventListener('abort', cancel); };
    const cancel = () => { finish(); reject(new Error('Skills read cancelled')); };
    cancelRead = cancel;
    if (signal?.aborted) { cancel(); return; }
    signal?.addEventListener('abort', cancel, { once: true });
    subscription = host.subscribe('skills', { projectId }, {
      snapshot: value => { finish(); resolve(mergeCatalog(value.skills, value.truncated, value.maxSkills)); },
      event: () => {},
      error: error => { finish(); reject(new Error(error.message)); },
    }, { env });
    if (done) subscription.close();
  });
  return Object.assign(promise, { cancel: () => cancelRead() });
}
function readCommands(props: CommandsSheetProps, signal?: AbortSignal): Promise<SkillCatalog> & { cancel?: () => void } {
  const options = { env: props.machine, signal };
  return 'sessionId' in props ? host.call('commands.list', { sessionId: props.sessionId }, options).then(commandsAsSkills) : projectSkills(props.projectId, props.machine, signal);
}

/** Reads started when a chat or new session page opened, keyed by machine and session or project. */
const preloaded = new Map<string, Promise<SkillCatalog>>();
const preloadKey = (props: CommandsSheetProps) => JSON.stringify('sessionId' in props ? [props.machine, 'session', props.sessionId] : [props.machine, 'project', props.projectId]);

/**
 * Reads the sheet's catalog when its chat or new session page opens, so Skills opens
 * on it. The read lasts as long as the page; a failed one leaves the sheet to read when it opens.
 * Returns the release.
 */
export function preloadCommands(props: CommandsSheetProps): () => void {
  const key = preloadKey(props);
  const abort = new AbortController();
  const read = readCommands(props, abort.signal);
  read.catch(() => { if (preloaded.get(key) === read) preloaded.delete(key); });
  preloaded.set(key, read);
  return () => { if (preloaded.get(key) === read) preloaded.delete(key); abort.abort(); };
}

/**
 * Requested when the sheet opens (D52): its page's preloaded read, else a read of its own; a retry
 * always reads again. A preloaded read reaches the sheet as a new promise, so closing the sheet
 * leaves the page's read alone.
 */
export function commandsCatalog(props: CommandsSheetProps, signal?: AbortSignal): Promise<SkillCatalog> & { cancel?: () => void } {
  const ready = signal === undefined ? preloaded.get(preloadKey(props)) : undefined;
  return ready ? ready.then(catalog => catalog) : readCommands(props, signal);
}
const SESSION_APP_COMMANDS: readonly Skill[] = [COMPACT_COMMAND];
export function catalogKinds(props: CommandsSheetProps, catalog: readonly Skill[]): SlashKinds {
  return slashKinds([...('sessionId' in props ? SESSION_APP_COMMANDS : []), ...catalog]);
}

export function availableCommands(props: CommandsSheetProps, catalog: readonly Skill[]): Skill[] {
  if ('sessionId' in props && !canCompact(props.harness)) {
    return catalog.filter(skill => skill.invocation.toLowerCase() !== COMPACT_COMMAND.invocation);
  }
  return [...catalog];
}
type CommandSection = { title: string; data: Skill[] };
/**
 * The built-in commands, then global and project skills, which are many (coordinator,
 * 2026-10-13), each by name and left out while empty.
 */
function commandSections(catalog: Skill[], kinds: SlashKinds): CommandSection[] {
  const rows = rankSkills(catalog, '', catalog.length);
  const commands = rows.filter(skill => kinds.get(skill.invocation) === 'command');
  const skills = rows.filter(skill => !commands.includes(skill));
  return [
    { title: 'Commands', data: commands },
    { title: 'Skills', data: skills.filter(skill => skill.kind !== 'file') },
    { title: 'Global skills', data: skills.filter(skill => skill.kind === 'file' && skill.scope === 'user') },
    { title: 'Project skills', data: skills.filter(skill => skill.kind === 'file' && skill.scope === 'project') },
  ].filter(section => section.data.length > 0);
}

/** "Skills" (mockup app.js:741): every command and skill under its section's heading. */
export function CommandsSheet(props: SheetContentProps<'commands'>) {
  const { data, resolve, machine } = props;
  const sessionId = 'sessionId' in props ? props.sessionId : undefined;
  const projectId = 'projectId' in props ? props.projectId : undefined;
  const styles = useStyles(makeStyles);
  const ready = useSheetReady();
  const load = useCallback((signal: AbortSignal) => commandsCatalog(sessionId === undefined ? { projectId: projectId ?? '', machine } : { sessionId, machine }, signal), [sessionId, projectId, machine]);
  const { state: catalog, retry } = useCatalogRead(machine, data, load);
  const value = retained(catalog);
  const available = value && availableCommands(props, value);
  const sections = available ? commandSections(available, catalogKinds(props, available)) : [];
  const content = !ready || (!value && catalog.kind === 'loading') ? <LoadingState inline label="Loading skills" />
    : !value && catalog.kind === 'error' ? <ErrorState inline context="skills" error={catalog.message} onRetry={retry} />
    : !sections.length ? <StateView message="No commands or skills here" />
    : <BottomSheetSectionList sections={sections} keyExtractor={(row: Skill) => `${row.kind}:${row.invocation}`} initialNumToRender={12} windowSize={7}
      stickySectionHeadersEnabled={false} showsVerticalScrollIndicator={false}
      renderSectionHeader={({ section }: { section: CommandSection }) => <GroupLabel value={section.title} />}
      ListFooterComponent={value?.truncated ? <Text style={styles.note}>{value.maxSkills != null ? `Showing the first ${value.maxSkills} skills found` : 'Skill list incomplete'}</Text> : null}
      renderItem={({ item }: { item: Skill }) => <SheetRow role="button" title={item.name} subtitle={item.description} onPress={() => resolve(item)} />} />;
  return <View style={styles.sheet}>
    <SheetHeader title="Skills" />
    {catalog.kind === 'error' && value && <StateView message={catalog.message} onRetry={retry} />}
    {content}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  sheet: { flex: 1 },
  note: { paddingVertical: 12, paddingHorizontal: 10, color: theme.textTertiary, fontSize: font.meta },
});
