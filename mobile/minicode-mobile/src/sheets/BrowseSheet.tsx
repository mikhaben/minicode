import { useCallback, useEffect, useRef, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { BottomSheetScrollView, BottomSheetTextInput } from '@gorhom/bottom-sheet';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { host, HostError } from '@minicode/host';
import type { ThemeTokens } from '@minicode/theme';
import type { HostDirectory, HostProject } from '@minicode/protocol';
import { failureText } from '../app/failure';
import { errorMessage } from '../app/types';
import { rememberAddFolder } from '../data/machineList';
import type { MachineKey } from '../data/machines';
import { usePrefs } from '../data/prefs';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { font, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { BlurBand } from '../ui/BlurBand';
import { Button } from '../ui/Button';
import { ErrorState } from '../ui/ErrorState';
import { LoadingState } from '../ui/LoadingState';
import { StateView } from '../ui/StateView';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetCount, SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';


/** Add a project (mockup "Add a project", root D30): a folder browser on the machine; Select registers the folder you are in. */
export type BrowseSheetProps = { machineKey: MachineKey };

export const NO_FOLDER_TEXT = 'No folder at this path';
export const A_FILE_TEXT = "That's a file";
export const NO_FOLDERS_TEXT = 'Folders? Never heard of them.';
/** Back and Select with the gap above them, floating over the list's end. */
const BAR = space.md + size.button;

/** `~` and `~/…` on the machine's home folder, which `projects.browse` needs absolute. */
function expandHome(text: string, home: string): string {
  return text === '~' ? home : text.startsWith('~/') ? `${home === '/' ? '' : home}${text.slice(1)}` : text;
}
/** What the path field asks for: the folder to list and a partial last name that filters it. */
function target(text: string, shown?: string): { dir: string; partial: string; path: string } {
  const typed = text.trim();
  const path = typed.length > 1 ? typed.replace(/\/+$/, '') : typed;
  if (path === shown || typed.endsWith('/') || !path) return { dir: path || '/', partial: '', path: path || '/' };
  const cut = path.lastIndexOf('/');
  return { dir: cut <= 0 ? '/' : path.slice(0, cut), partial: path.slice(cut + 1), path };
}
function pathError(error: unknown): string {
  if (error instanceof HostError && error.wire?.code === 'not_found') return NO_FOLDER_TEXT;
  if (error instanceof HostError && error.wire?.reason === 'not_a_directory') return A_FILE_TEXT;
  return failureText(error);
}

/**
 * The folder browser (root D30). Rows only open folders and the path field follows; a typed path
 * jumps there, and a partial last name filters the folder's list. A path that names nothing turns
 * the field red with why and leaves the list on the last folder that resolved. Folders whose name
 * starts with a dot stay out of the list unless Settings → Projects shows them or the typed name
 * starts with a dot. Back goes up a folder (hidden at `/`); Select adds the folder you are in,
 * reads Added when it already is a project, and waits while a name is partial or the path is
 * wrong. Both float at the bottom over the list, which scrolls under them. It never creates a folder.
 */
export function BrowseSheet({ machineKey, data, resolve }: SheetContentProps<'browse'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const insets = useSafeAreaInsets();
  const showHidden = usePrefs().prefs.showHiddenFolders;
  const [shown, setShown] = useState<HostDirectory>();
  const [text, setText] = useState('');
  const [error, setError] = useState<string>();
  const [adding, setAdding] = useState<{ busy: boolean; error?: string }>({ busy: false });
  // The machine's home folder, from its `backend.describe`, for a typed `~`.
  const [home, setHome] = useState<string>();
  useEffect(() => {
    let live = true;
    host.call('backend.describe', {}, { env: machineKey }).then(description => { if (live) setHome(description.homeDir); }, () => {});
    return () => { live = false; };
  }, [machineKey]);
  // Only the latest listing lands; `requested` keeps a typed path that failed from being asked again.
  const latest = useRef<Promise<HostDirectory> | undefined>(undefined);
  const requested = useRef<string | undefined>(undefined);
  const land = useCallback((load: Promise<HostDirectory>, follow: boolean) => {
    latest.current = load;
    load.then(directory => {
      if (latest.current !== load) return;
      setShown(directory); setError(undefined);
      if (follow) setText(directory.path);
    }, failure => {
      if (latest.current !== load) return;
      setError(pathError(failure));
    });
  }, []);
  useEffect(() => { land(data, true); }, [data, land]);
  const open = (path: string) => { requested.current = undefined; land(host.call('projects.browse', { path }, { env: machineKey }), true); };
  const openHome = () => { requested.current = undefined; land(host.call('projects.browse', {}, { env: machineKey }), true); };

  const typedHome = text.trim().startsWith('~');
  const { dir, partial, path } = target(home === undefined ? text : expandHome(text.trim(), home), shown?.path);
  const entries = shown?.entries ?? [];
  const listed = showHidden || partial.startsWith('.') ? entries : entries.filter(entry => !entry.name.startsWith('.'));
  const visible = partial ? listed.filter(entry => entry.name.toLowerCase().startsWith(partial.toLowerCase())) : listed;
  useEffect(() => {
    // A typed `~` waits for the machine's home folder, so the machine never sees it unexpanded.
    if (!shown || (typedHome && home === undefined)) return;
    // A typed folder is listed; a name that matches nothing in it is asked for whole, so a file or a missing path says so.
    const wanted = dir !== shown.path ? dir : partial && !visible.length ? path : undefined;
    if (wanted === undefined || wanted === requested.current) return;
    requested.current = wanted;
    land(host.call('projects.browse', { path: wanted }, { env: machineKey }), false);
  }, [dir, partial, path, shown, visible.length, machineKey, land, typedHome, home]);
  function type(next: string) {
    setText(next);
    setError(undefined);
    requested.current = undefined;
  }

  const index = useSessionIndex(machineKey);
  // A folder registered only for an agent's work can still be added.
  const projects = useIndexValue(index, current => current.getListedProjects());
  const added = new Set(projects.map(project => project.cwd));
  // A typed path that names nothing turns the field red; the list keeps the last folder that resolved.
  const pathFailed = !!shown && error !== undefined;
  const here = shown && !partial && dir === shown.path && !error && !(typedHome && home === undefined);
  const taken = !!shown && added.has(shown.path);
  async function select() {
    if (!shown) return;
    setAdding({ busy: true });
    try {
      const project: HostProject = await index.addProject(shown.path);
      rememberAddFolder(machineKey, shown.parent ?? shown.path);
      resolve(project);
    } catch (failure) { setAdding({ busy: false, error: errorMessage(failure) }); }
  }
  // The sheet keeps this much room under its content; the bar's blur reaches down through it.
  const under = insets.bottom + space.bottom;
  return <View style={styles.sheet}>
    <SheetHeader title="Add a project" />
    <BottomSheetTextInput selectionColor={theme.accent} accessibilityLabel="Folder path" value={text} onChangeText={type} autoCapitalize="none" autoCorrect={false} spellCheck={false}
      returnKeyType="go" placeholderTextColor={theme.textTertiary} style={[styles.field, pathFailed && styles.fieldError]} />
    {pathFailed && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    {adding.error ? <StateView message={adding.error} /> : null}
    {/* Until a folder lists, the list's place shows the wait or why it failed; Retry lists the home folder. */}
    {!shown ? (error === undefined ? <LoadingState inline label="Loading folders" /> : <ErrorState inline context="folders" error={error} onRetry={openHome} />) : null}
    {shown && <BottomSheetScrollView showsVerticalScrollIndicator={false} keyboardShouldPersistTaps="handled" style={styles.list} contentContainerStyle={styles.listContent}>
      {visible.map(entry => <SheetRow key={entry.path} role="button" title={entry.name} lead={<SheetTile icon="folder" />}
        accessibilityLabel={`Open ${entry.name}`} tail={added.has(entry.path) ? <SheetCount text="Added" /> : undefined} onPress={() => open(entry.path)} />)}
      {!listed.length && <Text style={styles.empty}>{NO_FOLDERS_TEXT}</Text>}
      {shown.truncated ? <StateView message="More than 500 folders; showing the first 500" /> : null}
    </BottomSheetScrollView>}
    <View pointerEvents="box-none" style={[styles.dock, { bottom: -under, height: BAR + under }]}>
      <BlurBand position="bottom" height={BAR + under}>
        <View style={[styles.bar, { bottom: under }]}>
          {shown?.parent ? <View style={styles.flex}><Button label="Back" onPress={() => open(shown.parent!)} /></View> : null}
          <View style={styles.flex}><Button variant="primary" label={taken && here ? 'Added' : 'Select'} disabled={!here || taken || adding.busy} onPress={() => { void select(); }} /></View>
        </View>
      </BlurBand>
    </View>
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  field: { height: size.sheetRow, marginTop: 2, marginBottom: 8, paddingHorizontal: 14, borderRadius: radius.md, borderWidth: 1, borderColor: theme.strokeStrong, backgroundColor: theme.fillSubtle, color: theme.text, fontSize: font.body },
  fieldError: { borderColor: theme.failed },
  error: { marginHorizontal: 4, marginBottom: 8, color: theme.failed, fontSize: font.meta },
  empty: { marginTop: 6, marginHorizontal: 10, color: theme.textTertiary, fontSize: 13 },
  sheet: { flex: 1 },
  // Edge to edge with its own padding, so rows scroll out to the sheet's edges.
  list: { flex: 1, marginHorizontal: -space.sheet },
  // The last row clears the floating bar and the blur's fade above it.
  listContent: { paddingHorizontal: space.sheet, paddingBottom: BAR + size.fade },
  dock: { position: 'absolute', left: -space.sheet, right: -space.sheet },
  bar: { position: 'absolute', left: space.sheet, right: space.sheet, flexDirection: 'row', gap: 8 },
  flex: { flex: 1 },
});
