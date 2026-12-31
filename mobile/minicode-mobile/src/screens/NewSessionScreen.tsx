import { Children, Fragment, useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { Keyboard, Pressable, ScrollView, StyleSheet, Text, View, type LayoutChangeEvent } from 'react-native';
import * as Haptics from 'expo-haptics';
import Animated, { useAnimatedStyle } from 'react-native-reanimated';
import { KeyboardStickyView, useKeyboardState, useReanimatedKeyboardAnimation } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackNavigationProp, NativeStackScreenProps } from '@react-navigation/native-stack';
import { automationOutgoingText, harnessTitle, hasMachineChoice, isListedProject, mcpContextText, projectModelSettings, projectOnMachine, resolveModelAvailability, taggedMcpServers, type AccessMode, type EffectiveModel } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { host } from '@minicode/host';
import type { GitBranches, HostProject, SessionSendParams } from '@minicode/protocol';
import { userBubbleWidth } from '@minicode/ui-native';
import { useClient } from '../app/ClientContext';
import { errorMessage, retained, type Routes } from '../app/types';
import { AttachmentRow, useRowEndFit } from '../chat/attachments/AttachmentRow';
import { readyAttachments, useAttach, useUploads } from '../chat/attachments/useUploads';
import { ComposerField, useDraftInsert } from '../chat/ComposerField';
import { ComposerMeta, META_ROW, type SessionConfig } from '../chat/ComposerMeta';
import { OperationView } from '../chat/OperationView';
import { UserBubble } from '../chat/UserBubble';
import { sentReply, sentTurn } from '../chat/turns';
import { ChatModelsContext } from '../chat/chatContext';
import { TurnLine } from '../chat/TurnLine';
import { leadingSlash, SlashSuggestions } from '../chat/SlashSuggestions';
import { draftKey, emptyDraft, operationKey, unresolved, type Draft, type DraftCheckout } from '../data/commands';
import { machineState, useConnection, useMachines, useMachineState, type MachineKey, UNREACHABLE, unreachableAddText } from '../data/machines';
import { useSavedMachines } from '../data/machineList';
import { machineConnection } from '../app/hostRuntime';
import { useModelCatalog } from '../data/modelCatalog';
import { picksAppliedFallback, useHarnessAccess } from '../data/access';
import { useLastAccessPick, useLastUsedPick, useNewChat } from '../data/newChat';
import { usePrefs } from '../data/prefs';
import { getSessionIndex, useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { createParams, isRepository, modelKey, newSessionReads, newWorktree } from '../features/sessionOptions';
import { CommandKindsContext, useCommandKindsStore } from '../chat/CommandKinds';
import { openSheet, openSheetUntilClosed } from '../sheets/sheetContext';
import { font, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { BlurBand } from '../ui/BlurBand';
import { EmptyState } from '../ui/EmptyState';
import { floatBottom } from '../ui/Fab';
import { ClearInput } from '../ui/KeyboardInput';
import { Icon } from '../ui/Icon';
import { LegacyPage } from '../ui/LegacyPage';
import { LoadingState } from '../ui/LoadingState';
import { MachineIcon } from '../ui/MachineIcon';
import { useConnectionBanner, useConnectionBannerHeight } from '../ui/ConnectionBanner';
import { ProjectMark } from '../ui/ProjectMark';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { StateView } from '../ui/StateView';
import { toast } from '../ui/Toast';
import { composerContextStyles } from '../ui/composerContextStyles';

type Props = NativeStackScreenProps<Routes, 'NewSession'>;

export function NewSessionScreen({ navigation, route }: Props) {
  const { client } = useClient();
  const machineKey = route.params.machine;
  const index = useSessionIndex(machineKey);
  const [projectId, setProjectId] = useState(() => route.params.projectId ?? client.newProject(machineKey));
  const projects = useIndexValue(index, current => current.getProjects());
  const loaded = useIndexValue(index, current => current.getStatus().loaded);
  const project = projects.find(item => item.id === projectId && !item.archived && isListedProject(item)) ?? projects.find(item => !item.archived && isListedProject(item));
  const opened = useCallback((sessionId: string, created: HostProject) => {
    navigation.replace('Chat', { machine: machineKey, sessionId, projectId: created.id });
  }, [navigation, machineKey]);
  const onMachine = useCallback(async (machine: MachineKey) => {
    try {
      const target = getSessionIndex(machine);
      const listed = target.getStatus().loaded ? target.getListedProjects() : await host.call('projects.list', {}, { env: machine });
      const available = listed.filter(project => !project.archived && isListedProject(project));
      const candidates = available.map(project => ({ machine, path: project.cwd, name: project.name, repositoryKey: project.repositoryKey, updatedAt: 0 }));
      const current = project ? { machine: machineKey, path: project.cwd, name: project.name, repositoryKey: project.repositoryKey, updatedAt: 0 } : undefined;
      const picked = projectOnMachine(candidates, current, machine);
      const projectId = picked === undefined ? undefined : available[picked]?.id;
      setProjectId(projectId);
      navigation.setParams({ machine, projectId });
    } catch (error) { toast({ text: errorMessage(error) }); }
  }, [machineKey, navigation, project]);
  if (!project) return <LegacyPage title="New session">
    {loaded ? <EmptyState testID="empty-projects" icon="folderAdd" title="Add a project first" /> : <LoadingState label="Loading projects" />}
  </LegacyPage>;
  return <NewSession key={`${machineKey}\n${project.id}`} project={project} machineKey={machineKey} prefill={route.params.prefill} onProject={setProjectId} onMachine={onMachine} onCreated={opened} navigation={navigation} />;
}

/** `repo` is false for a folder without Git, unknown until `git.branches` answers. */
type BranchReads = { branches?: GitBranches; branchError?: string };

/**
 * The page's catalogs (D29, D53): the FAB's prefetch first, read again when the machine
 * reconnects, the last data kept meanwhile; models follow the machine's retained project catalog.
 */
function useReads(machineKey: MachineKey, project: HostProject, online: boolean) {
  const models = useModelCatalog(machineKey, project.id);
  const [round, setRound] = useState(0);
  const wasOnline = useRef(online);
  useEffect(() => {
    if (online && !wasOnline.current) setRound(value => value + 1);
    wasOnline.current = online;
  }, [online]);
  const [reads, setReads] = useState<BranchReads>({});
  const { id, cwd } = project;
  useEffect(() => {
    let live = true;
    const { branches } = newSessionReads(machineKey, { id, cwd });
    branches.then(
      data => { if (live) setReads(current => ({ ...current, branches: data, branchError: undefined })); },
      error => { if (live) setReads(current => ({ ...current, branchError: errorMessage(error) })); },
    );
    return () => { live = false; };
  }, [machineKey, id, cwd, round]);
  return { ...reads, models, repo: reads.branches && isRepository(reads.branches), retryBranches: () => setRound(value => value + 1) };
}

const CHECKOUT_CHOICES = [
  { value: 'current', label: 'Project folder' },
  { value: 'worktree', label: 'New worktree' },
] as const;

const HERO_MARK = 40;
const FLOATING_PILL_CLEARANCE = 42;

function checkoutLabel(checkout: DraftCheckout): string {
  return checkout === 'worktree' ? 'New worktree' : 'Project folder';
}

function NewSession({ project, machineKey, prefill, onProject, onMachine, onCreated, navigation }: {
  project: HostProject; machineKey: MachineKey; prefill: Routes['NewSession']['prefill']; onProject: (projectId: string) => void; onMachine: (machine: MachineKey) => void; onCreated: (sessionId: string, project: HostProject) => void;
  navigation: NativeStackNavigationProp<Routes>;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const insets = useSafeAreaInsets();
  const { client, snapshot } = useClient();
  const connection = useConnection(machineKey);
  const online = connection?.status.kind === 'open';
  // Inside the reconnect grace the draft stays editable, as in a chat; Send waits for the machine.
  const returning = !online && !!connection?.grace && connection.status.kind !== 'failed';
  const machineView = useMachineState(machineKey);
  const machineName = machineView?.name ?? 'This machine';
  const unreachable = !!machineView && UNREACHABLE.has(machineView.state.kind);
  const saved = usePrefs().prefs.newSession;
  const machines = useSavedMachines();
  const environments = useMachines();
  const reads = useReads(machineKey, project, online);
  const commandKinds = useCommandKindsStore(machineKey, { projectId: project.id });
  const key = draftKey(machineKey, { projectId: project.id });
  const draft = snapshot.drafts.get(key) ?? emptyDraft;
  useEffect(() => { client.rememberNewProject(machineKey, project.id); }, [client, machineKey, project.id, draft]);
  useEffect(() => {
    if (!prefill) return;
    client.prefill(key, prefill.text, prefill.automations);
    navigation.setParams({ prefill: undefined });
  }, [client, key, prefill, navigation]);
  // Attach › Objective: the draft's objectives sheet, or a new objective while it holds none (D107).
  const openObjective = async () => {
    const pick = draft.objectives?.length ? await openSheet('objectives', { machineKey, draft: key }) : 'new';
    if (!pick) return;
    navigation.push('Objective', { machine: machineKey, draft: key, ...(typeof pick === 'object' && 'index' in pick ? { index: pick.index } : {}) });
  };
  const createKey = operationKey(machineKey, `create:${project.id}`);
  const uploads = useUploads(key, machineKey);
  const { onSelectionChange, insert } = useDraftInsert(key);

  const catalog = retained(reads.models.state);
  const remember = useLastUsedPick(machineKey);
  const rememberAccess = useLastAccessPick(machineKey);
  const [picks, setPicks] = useState<EffectiveModel[]>(() => draft.newSession?.config ? [{ ...draft.newSession.config, runtimeMode: draft.newSession.config.runtimeMode as AccessMode }] : []);
  const { decision: resolved, preferred } = useNewChat(machineKey, reads.models.facts, picks);
  const effective = resolved.kind === 'chosen' ? resolved.effective : undefined;
  const substitute = !!preferred && resolved.kind === 'chosen' && resolved.source !== 'preferred';
  const [settings, setSettings] = useState<Record<string, Record<string, string>>>({});
  const effectiveKey = effective && modelKey({ harness: effective.harness, id: effective.model });
  const tuned = effectiveKey && settings[effectiveKey], optionModel = effective && catalog?.models[effective.harness]?.find(model => model.id === effective.model);
  const config = effective && tuned && optionModel ? { ...effective, modelSettings: projectModelSettings(optionModel.settings ?? [], tuned) } : effective;
  const access = useHarnessAccess(machineKey, config?.harness, config?.runtimeMode ?? 'supervised');
  const { repo } = reads;
  // Operator before the first message, so the machine creates the chat in it (D249): turning it
  // on or off asks first, as in a started chat (D107).
  const [operator, setOperator] = useState(() => draft.newSession?.operator ?? false);
  const onOperator = () => {
    void openSheetUntilClosed('operator-confirm', { title: 'This chat', machineName, on: !operator }).then(confirmed => { if (confirmed) setOperator(!operator); });
  };
  const attach = useAttach({ draft: key, machineKey, catalog: { projectId: project.id }, mcp: config ? { cwd: project.cwd, harness: config.harness } : undefined, uploads, open: openSheetUntilClosed, insert,
    operator, onOperator, objectives: draft.objectives?.length ?? 0, onObjective: () => { void openObjective(); } });
  // A first message handed off, from this page or one left before, shows on its way until its
  // session opens or it is refused; its draft stays out of the field meanwhile. Once created, its
  // chat holds it for its Undo window (D276).
  const handedOff = snapshot.dispatching.get(createKey);
  const creating = !!handedOff;
  const away = creating;
  const first = handedOff && sentTurn(handedOff.commandId, handedOff.message);
  const operation = snapshot.operations.get(createKey);
  const unresolvedCreate = unresolved(operation);
  const lockedCheckout: DraftCheckout | undefined = unresolvedCreate && operation && 'command' in operation && operation.command.method === 'sessions.create'
    ? (operation.command.params.autoWorktreeBranch ? 'worktree' : 'current')
    : handedOff?.draft.newSession?.checkout;
  const checkoutOverride = draft.newSession?.checkout;
  const checkout: DraftCheckout = repo === false ? 'current' : (lockedCheckout ?? checkoutOverride ?? saved.checkout);
  const checkoutDisabled = creating || unresolvedCreate;
  const warnedWorktreeBranch = useRef<string | undefined>(undefined);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
      const current = client.getSnapshot();
      const latest = current.drafts.get(key);
      if (!latest?.newSession?.checkout) return;
      const hasDraft = latest.text.length > 0 || latest.attachments.length > 0 || latest.noteCard !== undefined || !!latest.objectives?.length;
      if (!hasDraft && !latest.worktree && !current.dispatching.has(createKey) && !unresolved(current.operations.get(createKey))) {
        client.setNewSessionCheckout(key, undefined);
      }
    };
  }, [client, key, createKey]);

  const filled = !!draft.text.trim() || uploads.items.length > 0 || !!draft.noteCard;
  const ready = !!config && reads.models.state.kind === 'ready' && repo !== undefined && !reads.branchError;
  const sendDisabled = !online || !filled || !ready || uploads.pending || creating || unresolvedCreate;

  function create() {
    if (!config || !ready || !online) return;
    const submitted = client.getSnapshot().drafts.get(key) ?? emptyDraft;
    const text = submitted.text.trim();
    const attachments = readyAttachments(submitted.attachments);
    if (submitted.attachments.length !== attachments.length || (!text && !attachments.length && !submitted.noteCard)) return;
    const message: SessionSendParams = {
      sessionId: '', text: mcpContextText(taggedMcpServers(text, submitted.mcpTags ?? []), automationOutgoingText(text, submitted.automations ?? [])), ...(attachments.length ? { attachments } : {}), ...(submitted.noteCard ? { presentation: { noteCard: submitted.noteCard } } : {}),
    };
    const restored = picks[0] ?? (operator ? preferred ? {
      harness: preferred.harness, model: preferred.model ?? '', modelSettings: { ...preferred.modelSettings }, runtimeMode: preferred.runtimeMode ?? 'supervised',
    } : config : undefined);
    const selectedCheckout = checkout;
    const preservedCheckout = submitted.newSession?.checkout;
    const nextNewSession = restored || operator || preservedCheckout !== undefined
      ? { ...(restored ? { config: restored } : {}), operator, ...(preservedCheckout !== undefined ? { checkout: preservedCheckout } : {}) }
      : undefined;
    const staged = client.stageSend(createKey, {
      machine: machineKey, draftKey: key, draft: { ...submitted, ...(nextNewSession ? { newSession: nextNewSession } : {}) }, message,
      dispatch: commandId => dispatchCreate(commandId, config, submitted, message, selectedCheckout),
    });
    if (staged) void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
  }
  async function dispatchCreate(commandId: string, selectedConfig: SessionConfig, submitted: Draft, message: SessionSendParams, selectedCheckout: DraftCheckout) {
    try {
      const startBranch = submitted.worktree?.base ?? reads.branches?.current;
      const worktree = selectedCheckout === 'worktree' ? await newWorktree(client, key, { projectId: project.id, ...(startBranch ? { base: startBranch } : {}), env: machineKey }) : undefined;
      const worktreeCwd = worktree?.path ?? project.cwd;
      const params = createParams({
        projectId: project.id, config: selectedConfig, worktreeCwd, ...(worktree ? { autoWorktreeBranch: worktree.branch } : {}), operator,
        objectives: submitted.objectives, text: message.text, attachments: message.attachments ?? [], noteCard: submitted.noteCard,
      });
      const receipt = await client.execute(createKey, 'sessions.create', params, { machine: machineKey, draftRevision: submitted.revision, commandId });
      if (receipt) open(receipt.sessionId);
      else if (worktree && client.getSnapshot().operations.get(createKey)?.kind === 'refused') void dropWorktree(worktree.path);
    } catch (error) {
      toast({ text: errorMessage(error) });
    }
  }
  /**
   * The worktree a refused create's send made goes, as on the desktop (D119): the next send makes a
   * new one from the branch then picked. A create whose answer was lost keeps it for its retry.
   */
  async function dropWorktree(path: string) {
    client.setWorktree(key, undefined);
    try {
      const result = await host.call('worktrees.remove', { projectId: project.id, path, force: false, keepSessions: false }, { env: machineKey });
      if (!result.removed) toast({ text: `The worktree at ${path} stayed: ${result.detail ?? result.reason ?? 'the machine kept it'}` });
    } catch (error) { toast({ text: `The worktree at ${path} stayed: ${errorMessage(error)}` }); }
  }
  function open(sessionId: string) {
    client.clearAccepted(createKey);
    if (!live.current) return;
    onCreated(sessionId, project);
  }

  async function pickProject() {
    const offline = machines.filter(machine => UNREACHABLE.has(machineState(machine, machineConnection(machine.environmentId)).kind)).map(machine => machine.environmentId);
    const choice = await openSheet('projects', { mode: 'new', machineKey, selected: project.id, machines: false });
    if (choice?.kind === 'project' && choice.projectId) onProject(choice.projectId);
    else if (choice?.kind === 'browse') {
      if (offline.includes(machineKey)) { toast({ text: unreachableAddText(machineName) }); return; }
      const added = await openSheet('browse', { machineKey });
      if (added) onProject(added.id);
    }
  }
  async function pickMachine() {
    const choice = await openSheet('machine-pick', { selected: machineKey, connected: true });
    if (choice && choice !== machineKey) onMachine(choice);
  }
  async function pickCheckout() {
    if (repo !== true || checkoutDisabled) return;
    const picked = await openSheet('worktree-choice', { title: 'Run in', choices: CHECKOUT_CHOICES, selected: checkout });
    if (!live.current || (picked !== 'current' && picked !== 'worktree')) return;
    const current = client.getSnapshot();
    if (current.dispatching.has(createKey) || unresolved(current.operations.get(createKey))) return;
    const uncertainBranch = current.drafts.get(key)?.worktree?.branch;
    if (checkout === 'worktree' && picked === 'current' && uncertainBranch && warnedWorktreeBranch.current !== uncertainBranch) {
      warnedWorktreeBranch.current = uncertainBranch;
      toast({ text: `Worktree ${uncertainBranch} may still be on ${machineName}.` });
    }
    client.setNewSessionCheckout(key, picked);
  }
  function choose(next: EffectiveModel) {
    const same = (pick: Omit<SessionConfig, 'runtimeMode'>) => pick.harness === next.harness && pick.model === next.model;
    setSettings(previousSettings => ({ ...previousSettings, [modelKey({ harness: next.harness, id: next.model })]: next.modelSettings }));
    setPicks(previous => [next, ...previous.filter(pick => !same(pick))]);
    remember(next);
  }
  function chooseModel() {
    void openSheet('model', {
      projectId: project.id, machine: machineKey, ...(config ? { selected: modelKey({ harness: config.harness, id: config.model }), settings: config.modelSettings } : {}),
      onChange: ({ model, modelSettings }) => {
        const pick = resolveModelAvailability({ ...reads.models.current(), selection: { kind: 'pick',
          preference: { harness: model.harness, model: model.id, modelSettings }, access: config?.runtimeMode ?? 'supervised' } }).selection;
        if (pick.kind === 'chosen') choose(pick.effective);
      },
    });
  }
  function chooseEffort() {
    const current = config && catalog?.models[config.harness]?.find(item => item.id === config.model);
    if (!config || !current) return;
    void openSheet('effort', { model: current, settings: config.modelSettings, onChange: modelSettings => {
      if (substitute && effectiveKey) {
        setSettings(previous => ({ ...previous, [effectiveKey]: modelSettings }));
      } else choose({ ...config, modelSettings });
    } });
  }
  async function chooseAccess() {
    if (!config || substitute) return;
    const picked = await openSheet('access', { selected: access.shown, modes: access.choices });
    if (!picked || picksAppliedFallback(picked, config.runtimeMode, access)) return;
    if (picks[0] && (picks[0].harness !== config.harness || picks[0].model !== config.model)) return;
    setPicks(previous => [{ ...config, runtimeMode: picked }, ...previous.filter(item => item.harness !== config.harness || item.model !== config.model)]);
    rememberAccess(picked);
  }

  const [dock, setDock] = useState(0);
  const [focused, setFocused] = useState(false);
  const clearFit = useRowEndFit(!away && (uploads.items.length > 0 || !!draft.noteCard));
  const typing = !away && focused;
  const slashing = typing && leadingSlash(draft.text, draft.selection);
  const clearing = typing && !slashing && draft.text !== '';
  const floatingAboveDock = slashing || (clearing && !clearFit.fits);
  const onDock = useCallback((event: LayoutChangeEvent) => setDock(event.nativeEvent.layout.height), []);
  const { header } = useScreenInsets();
  const bannerHeight = useConnectionBannerHeight();
  const bannerClearance = bannerHeight > 0 ? bannerHeight + space.sm : 0;
  const keyboardOffset = floatBottom(insets) - space.bottom;
  const keyboard = useReanimatedKeyboardAnimation();
  const keyboardVisible = useKeyboardState(state => state.isVisible);
  const floatingOffset = !first && floatingAboveDock ? FLOATING_PILL_CLEARANCE : 0;
  const areaBottom = useAnimatedStyle(() => ({
    bottom: dock + floatingOffset + Math.max(0, -keyboard.height.value - keyboard.progress.value * keyboardOffset),
  }), [dock, floatingOffset, keyboardOffset, keyboard]);
  const scrollRef = useRef<ScrollView>(null);
  const alignBottom = useCallback(() => {
    if (!keyboardVisible || first) return;
    scrollRef.current?.scrollToEnd({ animated: false });
  }, [keyboardVisible, first]);
  useEffect(() => {
    if (first) return;
    if (keyboardVisible) scrollRef.current?.scrollToEnd({ animated: false });
    else scrollRef.current?.scrollTo({ y: 0, animated: false });
  }, [keyboardVisible, dock, floatingOffset, first]);
  useConnectionBanner([machineKey]);
  return <CommandKindsContext.Provider value={commandKinds}><View style={styles.screen}>
    {/* Free space: a tap here puts the keyboard away (owner, 2026-10-13); the buttons inside keep their taps. */}
    <Animated.View testID="new-session-area" style={[styles.area, { top: header }, areaBottom]}>
      {first ? <View testID={`turn:${first.id}`} style={styles.firstMessage}>
        <View testID="first-bubble" style={[styles.firstBubble, { maxWidth: userBubbleWidth(first.block.text) }]}><UserBubble machineKey={machineKey} block={first.block} /></View>
        {config && <ChatModelsContext.Provider value={catalog}><TurnLine turn={sentReply(first, config.harness, config.model)} /></ChatModelsContext.Provider>}
      </View> : <ScrollView ref={scrollRef} keyboardShouldPersistTaps="handled" keyboardDismissMode="interactive" showsVerticalScrollIndicator={false}
        onLayout={alignBottom} onContentSizeChange={alignBottom}
        style={styles.scroll} contentContainerStyle={[styles.scrollContent, { paddingTop: space.header + bannerClearance, paddingBottom: space.md }]}>
        <Pressable testID="new-session-space" accessible={false} onPress={() => Keyboard.dismiss()} style={styles.body}>
          <View style={styles.hero}>
            <ProjectMark project={{ cwd: project.cwd, machine: machineKey }} size={HERO_MARK} />
            <Text accessibilityRole="header" style={styles.prompt}>What are we building?</Text>
            {unreachable ? <View style={styles.status}><EmptyState inline testID="machine-offline" icon="wifiOff" title={`${machineName} is offline`} /></View> : <>
              {resolved.kind === 'readFailed' ? <View style={styles.status}><StateView message={resolved.message} onRetry={() => reads.models.reload()} /></View>
                : resolved.kind === 'blocked' ? <View style={styles.status}><StateView message={`${harnessTitle(resolved.failure.harness)}: ${resolved.failure.message}`} onRetry={() => reads.models.reload()} /></View>
                  : resolved.kind === 'empty' && <View style={styles.status}><StateView message={['No models available', ...resolved.failures.map(({ harness, message }) => `${harnessTitle(harness)}: ${message}`)].join('\n')} onRetry={() => reads.models.reload()} /></View>}
              {reads.branchError && <View style={styles.status}><StateView message={reads.branchError} onRetry={reads.retryBranches} /></View>}
            </>}
          </View>
          <View testID="new-session-selectors" style={styles.selectors}>
            <SelectorGroup>
              {hasMachineChoice(environments) ? <SelectorRow title="Machine" value={machineName}
                lead={<MachineIcon machineKey={machineKey} size={size.rowIcon} color={theme.textTertiary} />}
                disabled={creating} accessibilityLabel={`Machine: ${machineName}`}
                onPress={() => { void pickMachine(); }} /> : null}
              <SelectorRow title="Project" value={project.name}
                lead={<Icon name="folder" size={size.rowIcon} color={theme.textTertiary} />}
                disabled={creating} accessibilityLabel={`Project: ${project.name}`}
                onPress={() => { void pickProject(); }} />
              {repo === true ? <SelectorRow title="Run in" value={checkoutLabel(checkout)}
                lead={<Icon name="branch" size={size.rowIcon} color={theme.textTertiary} />}
                disabled={checkoutDisabled} accessibilityLabel={`Run in: ${checkoutLabel(checkout)}`}
                onPress={() => { void pickCheckout(); }} /> : null}
            </SelectorGroup>
          </View>
        </Pressable>
      </ScrollView>}
    </Animated.View>
    <PageHeader title="New session" />
    <KeyboardStickyView style={styles.dock} offset={{ closed: 0, opened: keyboardOffset }}>
      {dock > 0 && <BlurBand position="bottom" height={dock} />}
      <View onLayout={onDock} style={[styles.dockContent, { paddingBottom: floatBottom(insets) }]}>
        <OperationView operationKey={createKey} onAccepted={accepted => { if (accepted.method === 'sessions.create') open(accepted.result.sessionId); }} />
        {!!draft.objectives?.length && <Pressable accessibilityRole="button" accessibilityLabel="Clear objectives" disabled={creating}
          accessibilityState={{ disabled: creating }} onPress={() => client.setObjectives(key, [])} style={({ pressed }) => [styles.objectives, (pressed || creating) && styles.objectivesDim]}>
          <Icon name="target" size={font.meta} />
          <Text style={styles.ctxText}>{`${draft.objectives.length} objective${draft.objectives.length === 1 ? '' : 's'}`}</Text>
          <Icon name="cancel" size={font.meta} />
        </Pressable>}
        <AttachmentRow items={away ? [] : uploads.items} noteCard={away ? undefined : draft.noteCard} onRemove={uploads.remove} onRetry={uploads.retry} onRemoveNote={() => client.setNoteCard(key, undefined)}
          end={clearing && clearFit.fits && <ClearInput ordered onClear={() => client.edit(key, '')} />} onRoom={clearFit.onRoom} />
        <ComposerField text={away ? '' : draft.text} attached={!away && (uploads.items.length > 0 || !!draft.noteCard)} placeholder={online || returning ? 'Ask, build, / for commands' : 'Offline. Your draft stays here.'} editable={(online || returning) && !away}
          mode={!away && filled ? 'send' : 'idle'} selection={away ? { start: 0, end: 0 } : draft.selection} sendDisabled={sendDisabled} attachDisabled={!online || away} operator={operator} operatorToggled
          onChangeText={value => client.edit(key, value)} onSelectionChange={onSelectionChange} onAttach={() => { void attach(); }} onSend={() => { void create(); }} onFocusChange={setFocused} />
        <View style={styles.meta}>
          {config ? <ComposerMeta config={config} shownAccess={access.shown} {...(catalog ? { catalog } : {})} disabled={creating} accessDisabled={substitute} onModel={chooseModel} onEffort={chooseEffort} onAccess={() => { void chooseAccess(); }} />
            : <CtxButton lead={null} label="Choose model" accessibilityLabel="Choose model" disabled={creating} onPress={chooseModel} />}
        </View>
      </View>
      {slashing && <SlashSuggestions draftKey={key} text={draft.text} selection={draft.selection} catalog={{ machine: machineKey, projectId: project.id }} style={styles.slash} />}
      {clearing && !clearFit.fits && <View testID="new-session-clear" style={styles.clear} onLayout={event => clearFit.onWidth(event.nativeEvent.layout.width)}>
        <ClearInput ordered onClear={() => client.edit(key, '')} />
      </View>}
    </KeyboardStickyView>
  </View></CommandKindsContext.Provider>;
}

function SelectorGroup({ children }: { children: ReactNode }) {
  const styles = useStyles(makeStyles);
  const rows = Children.toArray(children);
  return <View style={styles.group}>
    {rows.map((row, index) => <Fragment key={index}>{index > 0 && <View style={styles.divider} />}{row}</Fragment>)}
  </View>;
}

function SelectorRow({ lead, title, value, accessibilityLabel, disabled = false, onPress }: {
  lead: ReactNode; title: string; value: string; accessibilityLabel: string; disabled?: boolean; onPress: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel} accessibilityState={{ disabled }} disabled={disabled} onPress={onPress}
    style={({ pressed }) => [styles.selectorRow, pressed && styles.selectorPressed, disabled && styles.selectorDisabled]}>
    <View style={styles.selectorIcon}>{lead}</View>
    <Text numberOfLines={1} style={styles.selectorTitle}>{title}</Text>
    <Text numberOfLines={1} style={styles.selectorValue}>{value}</Text>
    <Icon name="right" size={14} color={theme.textFaint} />
  </Pressable>;
}

function CtxButton({ lead, label, accessibilityLabel, disabled = false, onPress }: { lead: ReactNode; label: string; accessibilityLabel: string; disabled?: boolean; onPress: () => void }) {
  const styles = useStyles(makeStyles);
  return <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel} accessibilityState={{ disabled }} disabled={disabled} onPress={onPress} style={styles.ctxButton}>
    {({ pressed }) => <>
      {lead}
      <Text numberOfLines={1} style={[styles.ctxText, disabled && styles.ctxDisabled, pressed && styles.ctxPressed]}>{label}</Text>
    </>}
  </Pressable>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  ...composerContextStyles(theme),
  screen: { flex: 1, backgroundColor: theme.bg },
  // 24 pt from the bubble to its turn's line, as the transcript spaces turns without details.
  // The space between the header and the dock: the connection banner, then the hero or the first message.
  area: { position: 'absolute', left: 0, right: 0 },
  firstMessage: { flex: 1, marginHorizontal: 24, justifyContent: 'flex-end', paddingBottom: space.md, gap: 24 },
  firstBubble: { alignSelf: 'flex-end', alignItems: 'flex-end', gap: 6 },
  scroll: { flex: 1 },
  scrollContent: { flexGrow: 1 },
  body: { flexGrow: 1, justifyContent: 'space-between', gap: space.lg },
  hero: { flexGrow: 1, alignItems: 'flex-start', justifyContent: 'center', gap: space.md, paddingHorizontal: space.page, paddingTop: space.md, paddingBottom: space.lg },
  prompt: { color: theme.text, fontSize: 32, fontWeight: '700', letterSpacing: -0.8, lineHeight: 38, maxWidth: 280 },
  status: { alignSelf: 'stretch', marginHorizontal: -space.page },
  selectors: { paddingHorizontal: space.md },
  group: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, overflow: 'hidden' },
  divider: { height: 1, marginLeft: 48, marginRight: 14, backgroundColor: theme.strokeSeparator },
  selectorRow: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: size.groupRow, paddingVertical: 10, paddingHorizontal: 14 },
  selectorPressed: { backgroundColor: theme.fillHover },
  selectorDisabled: { opacity: OPACITY.disabled },
  selectorIcon: { width: 22, height: 22, alignItems: 'center', justifyContent: 'center' },
  selectorTitle: { flexShrink: 0, color: theme.text, fontSize: font.body, fontWeight: '500' },
  selectorValue: { flex: 1, minWidth: 0, textAlign: 'right', color: theme.textTertiary, fontSize: font.meta },
  dock: { position: 'absolute', left: 0, right: 0, bottom: 0, zIndex: 10 },
  dockContent: { paddingHorizontal: 12, zIndex: 9 },
  ctxPressed: { color: theme.text },
  ctxDisabled: { color: theme.textFaint },
  objectives: { flexDirection: 'row', alignItems: 'center', gap: space.xs, alignSelf: 'flex-start', minHeight: size.hit, paddingHorizontal: space.sm, marginBottom: space.sm, borderRadius: radius.md, backgroundColor: theme.fillSubtle },
  objectivesDim: { opacity: 0.6 },
  meta: { flexDirection: 'row', alignItems: 'center', gap: 18, paddingTop: 9, paddingHorizontal: 8, minHeight: 9 + META_ROW },
  // Floats over the hero above the dock's right end, outside the measured dock. It sits in the
  // dock, which has no padding: React Native resolves a percentage inset against the parent's
  // padding-less height, so inside `dockContent` it would land a bottom padding too low.
  clear: { position: 'absolute', right: 12, bottom: '100%', marginBottom: space.sm },
  slash: { left: 12, right: 12 },
});
