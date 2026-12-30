import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { AppState, Pressable, StyleSheet, View } from 'react-native';
import * as Haptics from 'expo-haptics';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { host } from '@minicode/host';
import { displayName, projectGroupKey, projectTitle, type SessionRow } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { HostProject, SessionReminder } from '@minicode/protocol';
import type { Routes } from '../app/types';
import { machineStatus, machineSubscribe, onMachineStatus } from '../app/hostRuntime';
import { useClientCommands } from '../app/ClientContext';
import { hideSplash } from '../app/splash';
import { listFailureBanner } from '../app/failure';
import { UNREACHABLE, unreachableAddText, useInitialMachine, useMachines, useMachineState, useMachineStates, type MachineKey } from '../data/machines';
import { usePrefs } from '../data/prefs';
import { savePrefs } from '../data/savePrefs';
import { useSavedMachines } from '../data/machineList';
import { feedProjects, useFeedIndexes } from '../data/homeFeed';
import { feedKey, getSessionIndex, type FeedScope, type HomeItem, type SessionIndex } from '../data/sessionIndex';
import { readProjectCatalog, useWarmDefaultCatalog } from '../data/modelCatalog';
import { acquireSession, prefetchSession, warmSession } from '../data/sessionStore';
import { whenIdle } from '../data/storeKit';
import { traceOpenStart } from '../app/openTrace';
import { openSheet } from '../sheets/sheetContext';
import { addProjectMachine } from '../features/addProject';
import { font, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { useConnectionBanner, useConnectionBannerVisible, useListFailureBanner } from '../ui/ConnectionBanner';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable } from '../ui/MachineGate';
import { EmptyState } from '../ui/EmptyState';
import { ErrorState } from '../ui/ErrorState';
import { Fab, floatBottom } from '../ui/Fab';
import { Icon } from '../ui/Icon';
import { KeyboardInput } from '../ui/KeyboardInput';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { PairingLayout } from '../ui/PairingLayout';
import { ScopeLabel } from '../ui/ScopeLabel';
import { StateView } from '../ui/StateView';
import { toast } from '../ui/Toast';
import { prefetchNewSession } from '../features/sessionOptions';
import { useAutomationFailed } from '../features/automations/store';
import { messageSearchNote, useHomeSearch } from '../features/home/homeSearch';
import { type RowActions } from '../features/home/SessionRow';
import { SessionList } from '../features/home/SessionList';
import { useHomeItems } from '../features/home/useHomeItems';
import { useCatchUpWash } from '../features/home/catchUp';
import { useSendingSessions } from '../chat/sendWorking';
import { archiveSession } from '../features/home/sessionActions';
import { runSessionMenu } from '../features/home/sessionMenu';
import { ReminderBanner, type FiredReminder } from '../features/home/ReminderBanner';


type Props = NativeStackScreenProps<Routes, 'Home'>;

const NO_KEYS: ReadonlySet<string> = new Set();
const NO_REMINDERS: ReadonlyMap<string, number> = new Map();
const NO_FIRED: readonly FiredReminder[] = [];

/**
 * Each machine's `reminders.list` (D20, D62): pending ones by `feedKey` for the rows' bells, and
 * the fired ones nobody dismissed for Home's banners; reloaded when a machine reopens (D29).
 */
function useReminders(machines: readonly MachineKey[], navigation: Props['navigation']): [ReadonlyMap<string, number>, readonly FiredReminder[], () => void] {
  const [reminders, setReminders] = useState<ReadonlyMap<MachineKey, readonly SessionReminder[]>>(new Map());
  const [version, setVersion] = useState(0);
  const list = machines.join('\n');
  useEffect(() => {
    const stops = (list ? list.split('\n') : []).map(machine => {
      let abort: AbortController | undefined;
      let inFlight = false;
      const cancel = () => {
        abort?.abort();
        abort = undefined;
        inFlight = false;
      };
      const load = (force = false) => {
        if (!navigation.isFocused() || machineStatus(machine).kind !== 'open') return;
        if (inFlight && !force) return;
        abort?.abort();
        const current = abort = new AbortController();
        inFlight = true;
        host.call('reminders.list', {}, { env: machine, signal: current.signal }).then(rows => {
          if (abort === current) inFlight = false;
          if (!current.signal.aborted) setReminders(previous => new Map(previous).set(machine, rows));
        }, () => {
          if (abort === current) inFlight = false;
        });
      };
      load();
      const stop = onMachineStatus(machine, status => { if (status.kind === 'open') load(true); });
      const focus = navigation.addListener('focus', () => load());
      const blur = navigation.addListener('blur', cancel);
      const active = AppState.addEventListener('change', state => { if (state === 'active') load(); });
      const notifications = machineSubscribe('notifications', {}, { snapshot() {}, event: () => load(true) }, machine);
      return () => { cancel(); stop(); focus(); blur(); active.remove(); notifications.close(); };
    });
    return () => { for (const stop of stops) stop(); };
  }, [list, version, navigation]);
  const [pending, fired] = useMemo(() => {
    const all = new Map<string, number>();
    const due: FiredReminder[] = [];
    for (const [machine, rows] of reminders) if (list.split('\n').includes(machine)) for (const reminder of rows) {
      if (reminder.firedAt == null) all.set(feedKey(machine, reminder.sessionId), reminder.dueAt);
      else due.push({ machine, reminder });
    }
    return [all.size ? all : NO_REMINDERS, due.length ? due : NO_FIRED] as const;
  }, [reminders, list]);
  return [pending, fired, useCallback(() => setVersion(value => value + 1), [])];
}

export function HomeScreen({ navigation }: Props) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const saved = useSavedMachines();
  if (saved.length === 0) return <View style={styles.screen} onLayout={hideSplash}>
    <HomeHeader title="All projects" onAutomations={() => navigation.push('Automations')} onNotes={() => navigation.push('Notes')} onSettings={() => navigation.push('Settings')} />
    <PairingLayout actions={<Button label="Add a machine" variant="primary" icon="qr" onPress={() => navigation.push('Pair', { mode: 'add' })} />}>
      <EmptyState style={styles.pairingIntro} title="No machine paired" text="Scan a pairing code from Minicode on your computer or server." art={<Icon name="qr" size={44} color={theme.textTertiary} />} />
    </PairingLayout>
  </View>;
  return <FeedHome navigation={navigation} />;
}

const PREFETCH_ROWS = 2;
function usePrefetchTop(items: readonly HomeItem[], enabled: boolean, navigation: Props['navigation']) {
  const rows = enabled ? items.flatMap(item => item.kind === 'row' ? [`${item.machine}\t${item.session.id}\t${item.session.projectId}`] : []).slice(0, PREFETCH_ROWS).join('\n') : '';
  useEffect(() => {
    if (!rows) return;
    const cancels: (() => void)[] = [];
    let live = true;
    const stop = () => {
      live = false;
      for (const cancel of cancels.splice(0)) cancel();
    };
    const blur = navigation.addListener('blur', stop);
    whenIdle(() => {
      if (!live || !navigation.isFocused()) return;
      for (const row of rows.split('\n')) {
        const [machine, id, projectId] = row.split('\t');
        cancels.push(prefetchSession(machine!, id!));
        if (projectId) void readProjectCatalog(machine!, projectId);
      }
    });
    return () => { blur(); stop(); };
  }, [rows, navigation]);
}

const NO_RETRY = () => {};
const NO_KEYS_LIST: readonly MachineKey[] = [];
const retries = new Map<MachineKey, () => void>();
/** A machine's index retry, the same function each time, so the list's header and empty state that take it hold across renders. */
function retryOf(machine: MachineKey): () => void {
  let retry = retries.get(machine);
  if (!retry) retries.set(machine, retry = () => getSessionIndex(machine).retry());
  return retry;
}

/** What Home's render reads from each index, so a list change that touches none of it leaves Home as it is. */
const homeReads = (index: SessionIndex) => [index.getRowItems(false), index.getFlatRows(), index.getProjects(), index.getStatus(), index.getSearch(), machineStatus(index.machineKey).kind, index.isLive()];

function FeedHome({ navigation }: Pick<Props, 'navigation'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const insets = useSafeAreaInsets();
  const { top } = useScreenInsets();
  const client = useClientCommands();
  const saved = useSavedMachines();
  const environments = useMachines();
  const homeView = usePrefs().prefs.homeView;
  const groupAcrossMachines = usePrefs().prefs.groupAcrossMachines;
  const fallback = useInitialMachine();
  const [picked, setPicked] = useState<FeedScope>({});
  const scope: FeedScope = picked.machine === undefined || saved.some(machine => machine.environmentId === picked.machine) ? picked : {};
  // All projects can list by priority; one picked project lists its rows as they are.
  const view = scope.projectId === undefined ? homeView : 'projects';
  const paired = saved.filter(machine => machine.state === 'paired').map(machine => machine.environmentId);
  const indexes = useFeedIndexes(paired, homeReads);
  const environment = (machine: MachineKey) => environments.find(item => item.environmentId === machine);
  const nameOf = (machine: MachineKey) => { const found = environment(machine); return found ? displayName(found) : machine; };
  const scoped = indexes.filter(index => scope.machine === undefined || index.machineKey === scope.machine);
  const [collapsed, setCollapsed] = useState(NO_KEYS);
  const [query, setQuery] = useState('');
  const { search, include } = useHomeSearch(indexes, query, scope);
  const [interacting, setInteracting] = useState(false);
  const catchingUp = useCatchUpWash(indexes, scoped);
  const items = useHomeItems(indexes, view, collapsed, query, scope, include, interacting, useSendingSessions(), groupAcrossMachines);
  const projects = feedProjects(indexes);
  const [reminders, firedReminders, reloadReminders] = useReminders(indexes.map(index => index.machineKey), navigation);
  const selected = scope.machine === undefined || scope.projectId === undefined ? undefined : projects.byKey.get(projectGroupKey(scope.machine, scope.projectId));
  const sheetMachine = scope.machine ?? fallback;
  const inScope = saved.filter(machine => scope.machine === undefined || machine.environmentId === scope.machine).map(machine => machine.environmentId);
  const headerMachine = scope.machine ?? (saved.length === 1 ? saved[0]!.environmentId : undefined);
  // Rows and headers name their machine only with two or more machines (root D27).
  const machineNames = saved.length >= 2 ? new Map(environments.map(item => [item.environmentId, displayName(item)])) : undefined;

  async function showMenu(session: SessionRow, machine: MachineKey) {
    const reminderAt = reminders.get(feedKey(machine, session.id));
    const empty = !!session.draft && !session.latestTurn && !session.sending;
    const forkDisabled = session.status === 'running' || !!session.needsInput || !!session.sending;
    const menuSession = empty ? session : { ...session, fork: (forkDisabled ? 'disabled' : 'ready') as 'ready' | 'disabled' };
    const done = await runSessionMenu(client, { machine }, menuSession, {
      machineName: nameOf(machine),
      ...(reminderAt === undefined ? {} : { reminderAt }),
      onOpenFork: (id, projectId) => navigation.push('Chat', { machine, sessionId: id, projectId }),
    });
    if (done === 'remind') reloadReminders();
  }

  // Row and sheet handlers read the latest render through this ref, so the context value never changes (PC-2).
  const latest = useRef({ client, showMenu });
  useLayoutEffect(() => { latest.current = { client, showMenu }; });
  const prefetched = useRef<(() => void) | undefined>(undefined);
  useEffect(() => {
    const release = () => { prefetched.current?.(); prefetched.current = undefined; };
    const focus = navigation.addListener('focus', release);
    const settled = navigation.addListener('transitionEnd', release);
    return () => { focus(); settled(); release(); };
  }, [navigation]);
  const allLive = scoped.length > 0 && scoped.every(index => index.isLive());
  const availableNewProjects = sheetMachine === undefined ? [] : projects.list
    .filter(entry => entry.machine === sheetMachine && !entry.project.unlisted && !entry.project.archived)
    .map(entry => entry.project);
  const rememberedNewProject = sheetMachine === undefined ? undefined : client.newProject(sheetMachine);
  const defaultNewProject = scope.projectId ?? availableNewProjects.find(project => project.id === rememberedNewProject)?.id ?? availableNewProjects[0]?.id;
  useWarmDefaultCatalog(sheetMachine, defaultNewProject, defaultNewProject !== undefined);
  usePrefetchTop(items, allLive, navigation);
  const actions = useMemo<RowActions>(() => ({
    open(session, machine) {
      traceOpenStart(session.id, 'tap');
      prefetched.current?.();
      prefetched.current = acquireSession(machine, session.id);
      navigation.push('Chat', { machine, sessionId: session.id, projectId: session.projectId });
    },
    warm: (session, machine) => { traceOpenStart(session.id, 'touch-down'); return warmSession(machine, session.id); },
    menu(session, machine) { void latest.current.showMenu(session, machine); },
    archive(session, machine) { return archiveSession(latest.current.client, { machine }, session); },
  }), [navigation]);

  const openReminder = useCallback(({ machine, reminder }: FiredReminder) => {
    const projectId = getSessionIndex(machine).getSummary(reminder.sessionId)?.projectId;
    navigation.push('Chat', { machine, sessionId: reminder.sessionId, ...(projectId === undefined ? {} : { projectId }) });
  }, [navigation]);

  async function pickProject() {
    if (sheetMachine === undefined) return;
    const choice = await openSheet('projects', {
      mode: 'home', machineKey: sheetMachine, machines: true,
      ...(scope.machine === undefined ? {} : { scope: scope.machine }), ...(scope.projectId === undefined ? {} : { selected: scope.projectId }),
    });
    if (choice?.kind === 'feed') setPicked({ ...(choice.machine === undefined ? {} : { machine: choice.machine }), ...(choice.projectId === undefined ? {} : { projectId: choice.projectId }) });
    else if (choice?.kind === 'browse') {
      const machine = choice.machine ?? await addProjectMachine(sheetMachine, environments.length);
      if (machine === undefined) return;
      const name = nameOf(machine);
      if (machineStatus(machine).kind !== 'open') { toast({ text: unreachableAddText(name) }); return; }
      const project = await openSheet('browse', { machineKey: machine });
      if (project) { setPicked({ machine, projectId: project.id }); toast({ text: `Added ${project.name}` }); }
    }
  }

  const toggle = useCallback((key: string) => setCollapsed(current => {
    const next = new Set(current);
    if (!next.delete(key)) next.add(key);
    return next;
  }), []);
  const searching = query.trim().length > 0;
  const online = scoped.some(index => machineStatus(index.machineKey).kind === 'open');
  const note = searching ? messageSearchNote(search, online) : undefined;
  const settled = search.status !== 'waiting' && search.status !== 'loading';
  const statuses = scoped.map(index => [index, index.getStatus()] as const);
  const failed = statuses.find(([, status]) => status.error);
  const failure = failed?.[1].error;
  const retryFailed = failed ? retryOf(failed[0].machineKey) : NO_RETRY;
  const listFailed = searching || items.length > 0 ? statuses.find(([index, status]) => status.error && machineStatus(index.machineKey).kind === 'open') : undefined;
  // With nothing to list and one machine in view that cannot answer, the page says so instead of a banner over nothing.
  const listed = new Set(items.flatMap(item => item.machine === undefined ? [] : [item.machine]));
  const bannerKey = saved.map(machine => machine.environmentId).filter(id => inScope.includes(id) || listed.has(id)).join('\n');
  const bannerMachines = useMemo(() => bannerKey ? bannerKey.split('\n') : [], [bannerKey]);
  const unanswering = new Set(useMachineStates(bannerMachines).filter(entry => UNREACHABLE.has(entry.state.kind)).map(entry => entry.machine));
  const loaded = statuses.length > 0 && statuses.every(([index, status]) => status.loaded || unanswering.has(index.machineKey));
  const lone = inScope.length === 1 ? inScope[0] : undefined;
  const loneState = useMachineState(lone ?? '');
  const unreachable = !searching && items.length === 0 && lone !== undefined && loneState !== undefined && UNREACHABLE.has(loneState.state.kind) ? { machine: lone, ...loneState } : undefined;
  useConnectionBanner(unreachable ? NO_KEYS_LIST : bannerMachines);
  useListFailureBanner(listFailed?.[1].error && { machine: listFailed[0].machineKey, info: listFailureBanner(listFailed[1].error, nameOf(listFailed[0].machineKey)) });
  const bannerVisible = useConnectionBannerVisible();
  const syncing = (items.length > 0 || loaded) && !unreachable && !(items.length === 0 && failure) && !bannerVisible
    && (catchingUp || scoped.some(index => !index.isLive() && !unanswering.has(index.machineKey)));
  const header = <View>
    {(searching || items.length > 0) && <View style={styles.searchRow}>
      <View style={styles.search}>
        <Icon name="search" size={16} color={styles.placeholder.color} />
        <KeyboardInput accessibilityLabel="Search" placeholder="Search" placeholderTextColor={styles.placeholder.color} value={query} onChangeText={setQuery}
          autoCorrect={false} autoCapitalize="none" clearButtonMode="while-editing" returnKeyType="search" style={styles.input} />
      </View>
      {scope.projectId === undefined && <Pressable accessibilityRole="switch" accessibilityLabel="Group by" accessibilityValue={{ text: view === 'priority' ? 'Priority' : 'Project' }} accessibilityState={{ checked: view === 'priority' }}
        onPress={() => savePrefs({ homeView: view === 'priority' ? 'projects' : 'priority' })}
        style={({ pressed }) => [styles.sort, view === 'priority' && styles.sortOn, pressed && styles.sortPressed]}>
        <Icon name="sort" size={18} color={view === 'priority' ? theme.accent : theme.textTertiary} />
      </Pressable>}
      {view === 'projects' && scope.projectId === undefined && saved.length > 1 && <Pressable accessibilityRole="switch" accessibilityLabel="Group across machines" accessibilityState={{ checked: groupAcrossMachines }}
        onPress={() => savePrefs({ groupAcrossMachines: !groupAcrossMachines })} style={styles.sort}>
        <Icon name="server" size={18} color={groupAcrossMachines ? theme.accent : theme.textTertiary} />
      </Pressable>}
    </View>}
    {firedReminders.map(fired => <ReminderBanner key={feedKey(fired.machine, fired.reminder.sessionId)} fired={fired} onOpen={openReminder} onChange={reloadReminders} />)}
  </View>;
  const empty = searching
    ? (settled ? <EmptyState testID="empty-search" icon="searchRemove" title={`Nothing about “${query.trim()}”`} text="Either it never came up, or it goes by another name." /> : null)
    : unreachable ? <Unreachable sessions machineKey={unreachable.machine} machineName={unreachable.name} state={unreachable.state} />
    : failure ? <ErrorState context="sessions" error={failure} onRetry={retryFailed} />
    : loaded ? <EmptyState testID="empty-sessions" icon="chatAdd" title="All quiet in here" text="Your agents are twiddling their thumbs. Tap + to give them a job." />
    : <LoadingState label="Loading sessions" />;
  return <View style={styles.screen}>
    <SessionList items={items} projects={projects.byKey} actions={actions}
      showRowMachines={saved.length > 1 && (view !== 'projects' || groupAcrossMachines)}
      {...(machineNames === undefined ? {} : { machineNames })}
      reminders={reminders} onToggle={toggle} onInteractionChange={setInteracting} header={header} empty={empty}
      footer={note ? <StateView message={note.text} loading={note.loading} onRetry={note.retry ? () => { for (const index of scoped) index.searchMessages(query, scope.projectId); } : undefined} /> : null}
      contentStyle={{ paddingTop: top, paddingHorizontal: space.sm, paddingBottom: floatBottom(insets) + size.fab + space.lg }}
      testID="home-list" onLayout={hideSplash} resetKey={`${view}\n${scope.machine ?? ''}\n${scope.projectId ?? ''}\n${query.trim()}`} />
    <HomeHeader title={selected ? projectTitle(selected) : 'All projects'} project={selected} {...(headerMachine === undefined ? {} : { machineKey: headerMachine })} machineName={headerMachine === undefined ? 'All machines' : nameOf(headerMachine)}
      syncing={syncing} automationsMachine={sheetMachine} onTitle={() => { void pickProject(); }}
      onAutomations={() => navigation.push('Automations')} onNotes={() => navigation.push('Notes')} onSettings={() => navigation.push('Settings')} />
    <Fab label="New session" onPress={() => {
      if (sheetMachine === undefined) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      const available = getSessionIndex(sheetMachine).getListedProjects().filter(project => !project.archived);
      const remembered = client.newProject(sheetMachine);
      const target = scope.projectId ?? available.find(project => project.id === remembered)?.id ?? available[0]?.id;
      if (target !== undefined) prefetchNewSession(sheetMachine, target);
      navigation.push('NewSession', { machine: sheetMachine, ...(scope.projectId === undefined ? {} : { projectId: scope.projectId }) });
    }} />
  </View>;
}

/**
 * Home's header (mockup `.hrow`, app.js:262-264): the project title button, then Automations (with
 * a red dot when an automation's latest run failed on the machine, D81), Notes and Settings, on the top band.
 */
function HomeHeader({ title, project, machineKey, machineName, syncing = false, automationsMachine, onTitle, onAutomations, onNotes, onSettings }: {
  title: string; project?: HostProject; machineKey?: MachineKey; machineName?: string; syncing?: boolean; automationsMachine?: MachineKey; onTitle?: () => void; onAutomations: () => void; onNotes: () => void; onSettings: () => void;
}) {
  return <PageHeader title="Home" onTitle={onTitle} titleLabel={machineName ? `${title}, ${machineName}` : title} titleHint="Choose a project or machine"
    subtitle={machineName ? <ScopeLabel project={project} name={title} {...(machineKey === undefined ? {} : { machineKey })} machineName={machineName} syncing={syncing} chevron /> : undefined}
    trailing={<>
      {automationsMachine ? <AutomationsButton machine={automationsMachine} onPress={onAutomations} /> : <HeaderButton icon="automation" label="Automations" onPress={onAutomations} />}
      <HeaderButton icon="note2" label="Notes" onPress={onNotes} />
      <HeaderButton icon="gear" label="Settings" onPress={onSettings} />
    </>} />;
}

/** Subscribes the machine's automations for the failure dot; its own component, so a change re-renders only the button. */
function AutomationsButton({ machine, onPress }: { machine: MachineKey; onPress: () => void }) {
  const styles = useStyles(makeStyles);
  const failed = useAutomationFailed(machine);
  return <View>
    <HeaderButton icon="automation" label="Automations" onPress={onPress} />
    {failed && <View accessible accessibilityLabel="An automation run failed" pointerEvents="none" style={styles.failedDot} />}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  screen: { flex: 1, backgroundColor: theme.bg },
  pairingIntro: { paddingTop: 0, paddingHorizontal: 0 },
  searchRow: { flexDirection: 'row', gap: space.sm, marginHorizontal: space.sm, marginBottom: space.lg },
  search: { flex: 1, flexDirection: 'row', alignItems: 'center', gap: space.sm, height: 38, paddingHorizontal: 10, borderRadius: radius.sm, backgroundColor: theme.fillSubtle },
  placeholder: { color: theme.textTertiary },
  sort: { width: 38, height: 38, alignItems: 'center', justifyContent: 'center', borderRadius: radius.sm, backgroundColor: theme.fillSubtle },
  sortOn: { backgroundColor: theme.fillControl },
  sortPressed: { opacity: OPACITY.pressed },
  input: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.body },
  noMatch: { paddingTop: 60, paddingHorizontal: 30, textAlign: 'center', color: theme.textTertiary, fontSize: font.emptyText },
  // Mockup `.rbtn .sdot`: a 7 pt red dot at 7 pt from the corner, ringed 2 pt in the page color.
  failedDot: { position: 'absolute', top: 5, right: 5, width: 11, height: 11, borderRadius: radius.pill, backgroundColor: theme.failed, borderWidth: 2, borderColor: theme.bg },
});
