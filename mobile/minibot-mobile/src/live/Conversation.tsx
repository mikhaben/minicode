import { Fragment, createContext, memo, useCallback, useContext, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { AppState, FlatList, type CellRendererProps, type ListRenderItemInfo, Image, Keyboard, Linking, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useIsFocused } from '@react-navigation/native';
import Animated, { Easing, Keyframe, useAnimatedStyle, withTiming } from 'react-native-reanimated';
import * as Haptics from 'expo-haptics';
import { useStoreSelector } from '@minicode/client/react';
import { ANSWER_PLACEHOLDER, FeedLinkRow, FeedLinksProvider, FileOpenProvider, answerFieldLabel, createFeedLinkViewport, useCalmShown, useClock, useComposerAnswer, useComposerInUse, useGrowingHeight, userBubbleWidth } from '@minicode/ui-native';
import { useLastRead, useMascots } from '@minicode/minibot/react';
import { queuedSendProjected, type QueuedSendView, type SessionRef } from '@minicode/client';
import { agentReceipts, archiveConversation, confirmDeleteArchived, conversationQueueable, deleteConversation, unarchiveConversation, conversationStatus, failureCopy, queuedAutomation, queuedMessageCopy, receiptsByTurn, retryableTurnId, subagentPanel, turnActivity, type Mascot, type BackgroundCommandRow, type AgentReceipt as Receipt, type SubagentPanel, type SubagentRow } from '@minicode/minibot';
import { AgentReceipt } from './AgentReceipt';
import { ArchivedBar } from './ArchivedBar';
import {
  STOP_AND_ARCHIVE, canSteer, sessionDisplayTitle, type HarnessId, type SessionRow, compactionLine, fileFromReference, type FilePreviewFile, type FilePreviewLocation, agentSender,
  composerPrimaryAction, followUpMethod, harnessTitle, isAgentSteer, isEffortSettingId, planCancel, queuedFiles, readableAutomationText, runningTurnHarness,
  turnFoot, turnsOfSession, wakeLine, type AgentEnvelope, type AgentTurnView, type Turn,
  failedFirstStart, LOGIN_PROVIDERS, modelAuthRequired, resolveModelAvailability, type LoginProvider,
} from '@minicode/core';
import { isKnownBlock, type AgentModel, type Attachment, type Block, type FollowUpBehavior, type HostSession, type MinibotProfile } from '@minicode/protocol';
import { refKey } from '../app/source';
import { hideSplash } from '../app/splash';
import { CAMERA_DENIED, pickFrom } from '../composer/pickers';
import { useFeedOpen } from '../composer/useFeedOpen';
import { useThreadPosition } from '../composer/useThreadPosition';
import { liveModals as modals, type LiveModalDefs } from '../modals/modals';
import { Button } from '../ui/Button';
import { FloatSurface } from '../ui/FloatSurface';
import { Icon } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { useMessageMenu } from '../home/MessageMenu';
import { DockSurface } from '../composer/DockSurface';
import { MiniFace, TaskChrome, useMini } from './Chrome';
import { Markdown } from './Markdown';
import { TranscriptAttachment } from './Attachment';
import { VisualPart } from './VisualPart';
import { FileChip } from './FileChip';
import { EffortChip, ModelChip } from './ModelChip';
import { useSessionAgent } from './sessionAgent';
import { StatePanel } from '../ui/StatePanel';
import { LiveDots } from '../ui/LiveDots';
import { IconButton } from '../settings/controls';
import { Asked, openSubagent, SentText, SubagentsPill, SubagentRuntime } from './SubagentParts';
import { SessionFace } from './SessionFace';
import { Batch, LiveBatch } from './Activity';
import { BackgroundTask } from './BackgroundTasks';
import { CommandStatus, QueuedSendStatus, Requests, UnconfirmedActions } from './Requests';
import { useLease, useLiveNavigation, useScreenShown, useShownLease, useModelPickerShown, useRuntime, useShownOffline, type LiveRoutes } from './runtime';
import { ISLAND_ROOM, MachineIsland } from './MachineIsland';
import { useReducedMotion } from '../ui/useReducedMotion';
import { useArrivingTurns } from './useArrivingTurns';
import { TurnErrors } from './TurnErrors';
import { Note } from './Note';
import { RESYNCING, useBannerAction, useMachineBanner, useMachineWarning, useStatusBanner } from './connectionNotices';
import { UnavailableCard } from './UnavailableCard';

/** Minicode iOS Transcript.tsx MESSAGE_ENTER / REPLY_ENTER and theme/type.ts motion timings. */
const MESSAGE_ENTER = new Keyframe({
  0: { opacity: 0, transform: [{ scale: 0.85 }, { translateY: 6 }] },
  100: { opacity: 1, transform: [{ scale: 1 }, { translateY: 0 }], easing: Easing.bezier(0.2, 1.2, 0.4, 1) },
}).duration(380);
const REPLY_ENTER = new Keyframe({
  0: { opacity: 0, transform: [{ translateY: 10 }] },
  100: { opacity: 1, transform: [{ translateY: 0 }], easing: Easing.bezier(0.22, 1, 0.36, 1) },
}).duration(320);

/** Minicode iOS theme/type.ts motion.fade and motion.ease, as its composer field grows. */
const FIELD_MOTION = { duration: 220, easing: Easing.bezier(0.22, 1, 0.36, 1) };
/** One 22 pt line in the input's 10 + 4 pt padding; past 160 pt it scrolls. */
const INPUT_MIN = 36, INPUT_MAX = 160;
/** The buttons' 46 pt row. */
const ROW = 46;
/** Calm, the input's text starts 48 pt in and ends 58 pt from the end, between + and Send, less the input's 10 pt inset. */
const CALM_LEFT = 38, CALM_RIGHT = 48;
/** Calm, its 36 pt centers its text in the row: 2 pt above and 8 pt below, since the padding is 10 + 4 pt. */
const CALM_TOP = 2, CALM_BOTTOM = 8;

function ReportQueueAction({ target, queueId, enabled }: { target: SessionRef; queueId?: string; enabled: boolean }) {
  const { source } = useRuntime(), [accepted, setAccepted] = useState(false);
  const key = `${refKey(target)}:queue:${queueId ?? 'resume'}`;
  const outcome = useStoreSelector(source.client.commands, values => values.get(key));
  const disabled = !enabled || accepted || outcome?.kind === 'pending' || outcome?.kind === 'uncertain';
  return <View><Button small label={queueId ? 'Discard' : 'Resume'} variant="ghost" disabled={disabled} onPress={() => {
    if (disabled) return;
    const result = queueId ? source.client.commands.execute(key, target.environmentId, 'sessions.queue.remove', { sessionId: target.sessionId, queueId })
      : source.client.commands.execute(key, target.environmentId, 'sessions.queue.resume', { sessionId: target.sessionId });
    void result.then(value => setAccepted(value.kind === 'accepted'));
  }} /><CommandStatus operation={key} onAccepted={() => setAccepted(true)} /></View>;
}

/** Each turn's sub-agents by the user block that opened it. Rows that read the same keep their array, so a streamed update re-renders no other turn (`TurnRow` is memoized). */
function subagentsByTurn(rows: readonly SubagentRow[], previous: ReadonlyMap<string, { key: string; rows: readonly SubagentRow[] }>) {
  const byTurn = new Map<string, SubagentRow[]>();
  for (const row of rows) if (row.turnId !== undefined) byTurn.set(row.turnId, [...byTurn.get(row.turnId) ?? [], row]);
  return new Map([...byTurn].map(([turnId, list]) => {
    const key = JSON.stringify(list), kept = previous.get(turnId);
    return [turnId, kept?.key === key ? kept : { key, rows: list }];
  }));
}
const MEMOIZED_ITEM_RENDERER = { strictMode: true };
function sameEntries<K, V>(next: ReadonlyMap<K, V>, previous: ReadonlyMap<K, V>): ReadonlyMap<K, V> {
  if (next.size !== previous.size) return next;
  for (const [key, value] of next) if (previous.get(key) !== value) return next;
  return previous;
}
function keptByKey<T>(key: (value: T) => string) {
  let kept: { key: string; value: T } | undefined;
  return (value: T) => {
    const next = key(value);
    if (kept?.key !== next) kept = { key: next, value };
    return kept.value;
  };
}
type Sender = { title: string | null | undefined; harness?: string | null };
const sendersOf = (rows: readonly SessionRow[]) => new Map<string, Sender>(rows.map(row => [row.id, { title: row.title, harness: row.harness }]));
const taskStatus: Record<string, string> = { completed: 'Done', in_progress: 'In progress', pending: 'Pending' };
const accountsFor = (environmentId: string, harness: string): LiveRoutes['Accounts'] =>
  (LOGIN_PROVIDERS as readonly string[]).includes(harness) ? { environmentId, provider: harness as LoginProvider } : { environmentId };
const ComposerSignIn = createContext<string | undefined>(undefined);
/**
 * An agent turn's reply and settled work in transcript order, then the work in flight (owner pick 5C). Its sub-agents' pill
 * follows its last batch of work (round-6 mock, feed signal A).
 */
function AgentTurn({ turn, target, mascot, enabled, menu, copy, profile, retryableId, main, nativeAgents, onBackground, subagents, entrance }: { turn: AgentTurnView; target: SessionRef; mascot?: Mascot; enabled: boolean; menu(): void; copy(): void; profile?: MinibotProfile; retryableId?: string; main: boolean; nativeAgents?: HostSession['session']['nativeAgents']; onBackground(row: BackgroundCommandRow): void; subagents?: readonly SubagentRow[]; entrance?: typeof REPLY_ENTER }) {
  const { source } = useRuntime(), environmentId = target.environmentId, sessionId = target.sessionId;
  const navigation = useLiveNavigation(), composerSignIn = useContext(ComposerSignIn);
  const scope = useMemo(() => ({ source, environmentId, sessionId }), [source, environmentId, sessionId]);
  const { entries, live, status } = useMemo(() => turnActivity(turn, nativeAgents), [turn, nativeAgents]);
  const pill = subagents && <SubagentsPill target={target} enabled={enabled} rows={subagents} />;
  const lastBatch = live ? -1 : entries.map(entry => entry.kind).lastIndexOf('batch');
  const foot = turnFoot(turn, useClock());
  const compaction = turn.compact && turn.user && !turn.continuation ? compactionLine(turn.user, turn.state === 'running') : undefined;
  const wake = !turn.continuation && turn.wake;
  const closing = !turn.continues;
  if (!closing && !wake && !compaction && !entries.length && !turn.notices?.length) return null;
  return <Animated.View testID={`enter:${turn.id}`} entering={entrance} style={styles.turn}><View style={styles.messageContent}>
    {wake && <Note text={wakeLine(wake)} />}
    {compaction && <Note text={compaction} />}
    {entries.map((entry, index) => entry.kind === 'batch' ? <Fragment key={entry.batch.id}><Batch batch={entry.batch} />{index === lastBatch && pill}</Fragment>
      : entry.kind === 'background' ? <BackgroundTask key={entry.row.id} row={entry.row} settled={!enabled} onOpen={() => onBackground(entry.row)} />
      : entry.part.kind === 'markdown' ? <View key={entry.part.id} style={styles.bot}><Markdown text={entry.part.text} streaming={!!turn.streaming} onMenu={menu} /></View>
      : entry.part.kind === 'image' ? <TranscriptAttachment key={entry.part.id} file={{ ...entry.part.block.image, kind: 'image' }} environmentId={target.environmentId} />
      : entry.part.kind === 'visual' ? <View key={entry.part.id} style={styles.bot}><VisualPart block={entry.part.block} /></View>
      : <View key={entry.part.id}>{!!entry.part.block.text && <Text style={type.body}>{entry.part.block.text}</Text>}{entry.part.block.explanation && <Text style={type.meta}>{entry.part.block.explanation}</Text>}
        <View accessibilityLabel="Tasks" style={styles.tasks}>{entry.part.block.items.map(item => <View key={item.id ?? item.text} style={styles.task}><Text style={type.body}>•</Text><Text style={[type.body, styles.taskText]}>{item.text}<Text style={type.meta}> · {taskStatus[item.status] ?? item.status}</Text></Text></View>)}</View></View>)}
    {lastBatch < 0 && pill}
    {live && <LiveBatch live={live} view={enabled ? status : { ...status, work: { ...status.work, live: false, wave: false } }} scope={scope} face={main ? <MiniFace profile={profile} size={26} stateTone={enabled ? status.tone : 'quiet'} /> : <SessionFace sessionId={target.sessionId} mascot={mascot} size={26} stateTone={enabled ? status.tone : 'quiet'} />} />}
    <TurnErrors turn={turn} target={target} retryableId={retryableId} enabled={enabled} />
    {closing && turn.authRequired && <View style={styles.signIn}><Text accessibilityRole="alert" style={type.body}>Sign in to continue with this provider.</Text>{composerSignIn !== turn.harness && <Button small label="Sign in" onPress={() => navigation.navigate('Accounts', accountsFor(environmentId, turn.harness))} />}</View>}
    {closing && turn.retry && <Note text={turn.retry} />}
    {closing && turn.requestOpen && turn.request && <Requests target={target} request={turn.request} enabled={enabled} />}
    {foot && (turn.copyText || foot.finished) && <View testID="reply-footer" style={styles.replyFoot}>{!!turn.copyText && <View style={styles.replyCopy}><IconButton icon="copy" label="Copy" onPress={copy} /></View>}{foot.finished && <Text style={type.meta}>{foot.finished}</Text>}</View>}
  </View></Animated.View>;
}
/** The chat whose agent asks this conversation's agent for work; its tasks show as it asking. */
type Asker = { name: string; face: ReactNode };
/** The end counts as in view this near it, the distance `useThreadPosition` keeps following within. */
const END_IN_VIEW = 120;
function feedKey(turns: readonly Turn[]) {
  const last = turns[turns.length - 1];
  return [turns.length, turns[0]?.id, last?.id, last?.kind === 'agent' ? last.state : '', last?.copyText.length].join('\n');
}
const inForeground = () => AppState.currentState !== 'background';
const subscribeAppState = (listener: () => void) => { const held = AppState.addEventListener('change', listener); return () => held.remove(); };

const TurnRow = memo(function TurnRow({ turn, target, mascot, enabled, profile, enters, receipts, onOpenRun, retryableId, main, nativeAgents, onBackground, sender, subagents }: { turn: Turn; target: SessionRef; mascot?: Mascot; enabled: boolean; profile?: MinibotProfile; enters: boolean; receipts?: readonly Receipt[]; onOpenRun(id: string): void; retryableId?: string; main: boolean; nativeAgents?: HostSession['session']['nativeAgents']; onBackground(row: BackgroundCommandRow): void; sender?(envelope: AgentEnvelope): Asker; subagents?: readonly SubagentRow[] }) {
  const { synthetic } = useRuntime();
  const [entrance] = useState(enters ? turn.kind === 'user' && !receipts ? MESSAGE_ENTER : REPLY_ENTER : undefined);
  const menu = useMessageMenu(readableAutomationText(turn.copyText), () => modals.openUntilClosed('message-menu', {}), synthetic);
  const actions = { accessibilityActions: [{ name: 'menu', label: 'Message actions' }], onAccessibilityAction: menu.open };
  if (receipts) return receipts.length ? <Animated.View testID={`enter:${turn.id}`} entering={entrance} style={styles.turn}>{receipts.map(receipt => { const rowId = receipt.rowId; return <AgentReceipt key={receipt.sessionId} receipt={receipt} onOpen={rowId ? () => onOpenRun(rowId) : undefined} />; })}</Animated.View> : null;
  if (turn.kind === 'agent') return <AgentTurn turn={turn} target={target} mascot={mascot} enabled={enabled} menu={menu.open} copy={menu.copy} profile={profile} retryableId={retryableId} main={main} nativeAgents={nativeAgents} onBackground={onBackground} subagents={subagents} entrance={entrance} />;
  const from = turn.envelope?.kind === 'message' ? turn.envelope.from : undefined, mine = !from;
  return <Animated.View testID={`enter:${turn.id}`} entering={entrance} style={[styles.turn, mine && styles.user]}>{mine && !!turn.block.attachments?.length && <View style={styles.sentFiles}>{turn.block.attachments.map(file => <TranscriptAttachment key={file.blobId ?? file.name} file={file} environmentId={target.environmentId} sent />)}</View>}{(!mine || !!turn.copyText.trim()) && <View style={[styles.messageContent, mine && [styles.bubble, { maxWidth: userBubbleWidth(turn.copyText) }]]}>
    {from && sender && turn.envelope ? <Asked {...sender(turn.envelope)} text={readableAutomationText(turn.copyText)} actions={actions} />
      : <SentText text={readableAutomationText(turn.copyText)} actions={actions} style={[type.body, { color: colors.userInk }]} ink={colors.userInk} />}
  </View>}</Animated.View>;
});

const NO_QUEUED: readonly QueuedSendView[] = [];
const subscribeNothing = () => () => {};
export function LiveComposer({ target, session, busy = !!session?.session.busy, enabled, queueable = false, onFocus, onSent, onStop, stopDisabled = false, waiting = false, placeholder = "Message Mini", inputRef, answerKey, onSignIn }: { target: SessionRef; session?: HostSession; busy?: boolean; enabled: boolean; queueable?: boolean; onFocus(value: boolean): void; onSent(): void; onStop?(): void; stopDisabled?: boolean; waiting?: boolean; placeholder?: string; inputRef?: import('react').RefObject<TextInput | null>; answerKey?: string; onSignIn?(harness: string | undefined): void }) {
  const runtime = useRuntime(), { source, drafts } = runtime;
  const draft = useSyncExternalStore(drafts.subscribe, () => drafts.read(target));
  const offline = useShownOffline(target.environmentId);
  const answer = useComposerAnswer(answerKey);
  const fieldText = answer ? answer.text : draft.text;
  const files = answer ? [] : draft.files;
  const [focused, setFocused] = useState(false);
  useComposerInUse(answerKey, focused || !!draft.text || draft.files.length > 0);
  const key = `${refKey(target)}:send`;
  const operation = useStoreSelector(source.client.commands, state => state.get(key));
  const queuedSends = source.client.queuedSends;
  const [behavior, setBehavior] = useState<FollowUpBehavior>(), [settingsReady, setSettingsReady] = useState(false);
  const picking = useRef(false), alive = useRef(true), ownInput = useRef<TextInput>(null), input = inputRef ?? ownInput;
  const { profile, home } = useMini();
  const agent = useSessionAgent(target.environmentId, target.sessionId, home?.sessionId === target.sessionId ? profile : undefined);
  const navigation = useLiveNavigation();
  const { shown: showPickers } = useModelPickerShown();
  /** One row while the field is empty; with text or files the field takes the full width and + and Send move under it (Minicode mobile's ComposerField). */
  const tall = !!files.length || fieldText !== '';
  const { height, pin, measure } = useGrowingHeight(INPUT_MIN, INPUT_MAX, FIELD_MOTION);
  // The first frame takes the layout as it stands (Reanimated resolves a style's first animations to their targets); later changes animate.
  const place = useAnimatedStyle(() => ({
    marginLeft: withTiming(tall ? 0 : CALM_LEFT, FIELD_MOTION),
    marginRight: withTiming(tall ? 0 : CALM_RIGHT, FIELD_MOTION),
    marginTop: withTiming(tall ? 0 : CALM_TOP, FIELD_MOTION),
    marginBottom: withTiming(tall ? ROW : CALM_BOTTOM, FIELD_MOTION),
  }), [tall]);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const focusAnswer = answer?.focus ? answer.id : undefined;
  useEffect(() => { if (focusAnswer) input.current?.focus(); }, [focusAnswer, input]);
  useEffect(() => {
    const apply = (value: import('@minicode/protocol').SettingsState) => { setBehavior(value.settings['sessions.followUpBehavior']); setSettingsReady(true); };
    const sub = runtime.machines.subscribe('settings', {}, { snapshot: apply, event: apply, end: () => setSettingsReady(false) }, target.environmentId);
    return () => sub.close();
  }, [runtime, target.environmentId]);
  const pending = operation?.kind === 'pending' || operation?.kind === 'uncertain';
  const hasValue = !!draft.text.trim() || !!draft.files.length;
  const harness = session ? runningTurnHarness(session) ?? session.session.harness : undefined;
  const bound = session?.session.harness;
  const auth = bound && modelAuthRequired(session?.session.blocks ?? [], bound);
  const facts = agent.agents?.available;
  const refusal = failedFirstStart(session?.session.blocks ?? []), agentsReady = !!agent.agents;
  const refreshAfterRefusal = useEffectEvent(() => agent.agents?.retry());
  useEffect(() => { if (refusal && agentsReady) refreshAfterRefusal(); }, [refusal, agentsReady]);
  const settledAuth = bound && auth && (facts?.catalog.errors[bound] || !facts?.catalog.models[bound]);
  const decision = enabled && facts && bound ? resolveModelAvailability({ ...facts, selection: { kind: 'bound', harness: bound },
    authRequired: settledAuth ? [bound] : [], signIn: ['claude', 'codex', 'antigravity'],
  }).selection : undefined;
  const modelFailure = decision?.kind === 'blocked' ? decision.failure : undefined;
  const signInHarness = modelFailure?.action === 'signIn' ? modelFailure.harness : undefined;
  useEffect(() => {
    if (!onSignIn) return;
    onSignIn(signInHarness);
    return () => onSignIn(undefined);
  }, [onSignIn, signInHarness]);
  const needsFollowUpSettings = busy && canSteer(harness) && !settingsReady;
  const sendDisabled = !hasValue || draft.files.some(file => file.state !== 'ready') || needsFollowUpSettings || !!modelFailure;
  const sendable = enabled || queueable;
  const action = composerPrimaryAction({ disabled: !sendable || pending, sendDisabled, busy, waiting, hasValue, allowBusySubmit: true });
  const stopping = !!onStop && action === 'stop';
  const disabled = !sendable || pending || sendDisabled;
  const cannotStop = !enabled || pending || stopDisabled;
  function accepted(revision: number | undefined) {
    if (revision !== undefined) drafts.accepted(target, revision);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    if (alive.current) onSent();
  }
  async function send() {
    if (disabled) return;
    const revision = draft.revision;
    if (!enabled || queuedSends?.holds(target)) {
      const queued = queuedSends?.queue({ environmentId: target.environmentId, sessionId: target.sessionId, behavior, resyncing: queueable, observed: session,
        params: () => ({ sessionId: target.sessionId, text: draft.text.trim(), attachments: draft.files.flatMap(file => file.attachment ? [file.attachment] : []) }) });
      if (queued) accepted(revision);
      return;
    }
    drafts.submitted(target, revision);
    const method = followUpMethod({ busy, behavior, harness });
    const outcome = await source.client.commands.execute(key, target.environmentId, method, { sessionId: target.sessionId, text: draft.text.trim(), attachments: draft.files.flatMap(file => file.attachment ? [file.attachment] : []) });
    if (outcome.kind === 'accepted') accepted(revision);
  }
  async function attach() {
    if (picking.current) return; picking.current = true; Keyboard.dismiss();
    try {
      const chosen = await modals.openUntilClosed('attach', {});
      if (!chosen || !alive.current) return;
      const files = runtime.synthetic ? await runtime.pickAttachments?.(chosen) ?? [] : await pickFrom(chosen);
      if (alive.current) drafts.add(target, files);
    } catch (error) { if (alive.current) drafts.fail(target, String(error instanceof Error ? error.message : error)); }
    finally { picking.current = false; }
  }
  const plus = <Pressable accessibilityRole="button" accessibilityLabel="Attach" disabled={!enabled || !!answer} accessibilityState={{ disabled: !enabled || !!answer }} onPress={() => { void attach(); }} style={[styles.icon, !!answer && styles.inert]}><Icon name="plus" size={24} /></Pressable>;
  const answerBlocked = !answer || answer.submitDisabled || !answer.editable;
  const primary = answer ? <Pressable key="answer" accessibilityRole="button" accessibilityLabel="Continue" disabled={answerBlocked} accessibilityState={{ disabled: answerBlocked }} onPress={answer.submit} style={[styles.send, answerBlocked && styles.inert]}><Icon name="arrow-up" size={22} color={colors.sendInk} /></Pressable>
    : stopping ? <Pressable key="stop" accessibilityRole="button" accessibilityLabel="Stop" disabled={cannotStop} accessibilityState={{ disabled: cannotStop }} onPress={onStop} style={[styles.send, styles.stop, { opacity: cannotStop ? 0.35 : 1 }]}><Icon name="square" size={18} color={colors.canvas} /></Pressable>
          : <Pressable key="send" accessibilityRole="button" accessibilityLabel="Send" disabled={disabled} accessibilityState={{ disabled }} onPress={() => { void send(); }} style={[styles.send, { opacity: disabled && (draft.text.trim() || draft.files.length) ? 0.35 : 1 }]}><Icon name="arrow-up" size={22} color={colors.sendInk} /></Pressable>;
  return <View>
    {draft.error && <FloatSurface radius={14} style={styles.composerError}><Text accessibilityRole="alert" style={[type.meta, styles.error]}>{draft.error}</Text>{draft.error === CAMERA_DENIED && <Button small label="Open Settings" variant="ghost" onPress={() => { if (runtime.synthetic) drafts.fail(target, 'System settings are not opened in previews.'); else void Linking.openSettings().catch(error => drafts.fail(target, String(error))); }} />}</FloatSurface>}
    {needsFollowUpSettings && <Text accessibilityRole="alert" style={type.meta}>Follow-up settings unavailable. Reconnect this machine before sending.</Text>}
    {modelFailure && <FloatSurface radius={14} style={styles.composerError}>
      <Text accessibilityRole="alert" style={[type.meta, styles.error]}>{harnessTitle(modelFailure.harness)}: {modelFailure.message}</Text>
      <Button small label={modelFailure.action === 'signIn' ? 'Sign in' : 'Retry'} onPress={() => modelFailure.action === 'signIn' ? navigation.navigate('Accounts', accountsFor(target.environmentId, modelFailure.harness)) : agent.agents?.retry()} />
    </FloatSurface>}
    <CommandStatus operation={key} onAccepted={() => accepted(draft.submitted)} />
    <CommandStatus operation={agent.operation} />
    {agent.error && <Text accessibilityRole="alert" style={type.meta}>{agent.error}</Text>}
    <FloatSurface radius={32} style={[styles.composer, !!answer && styles.answering]}>
      {!!files.length && <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" contentContainerStyle={styles.uploads}>
        {files.map(file => <View key={file.id} style={[styles.upload, file.file.mimeType.startsWith('image/') && styles.uploadImage]}>
          {file.file.mimeType.startsWith('image/') ? <Image accessibilityLabel={file.file.name} source={{ uri: file.file.uri }} style={styles.thumbnail} /> : <FileChip compact name={file.file.name} mimeType={file.file.mimeType} size={file.file.size ?? 0} />}
          <Pressable accessibilityRole="button" accessibilityLabel={`Remove ${file.file.name}`} hitSlop={8} onPress={() => drafts.remove(target, file.id)} style={styles.remove}><Icon name="x" size={12} /></Pressable>
          {file.state !== 'ready' && <View style={styles.uploadStatus}><Text numberOfLines={1} style={styles.uploadText}>{file.state === 'failed' ? 'Failed' : file.progress}</Text></View>}
          {file.state === 'failed' && <Pressable accessibilityRole="button" accessibilityLabel={`Retry ${file.file.name}: ${file.error}`} onPress={() => drafts.retry(target, file.id)} style={styles.retry}><Icon name="rotate-cw" size={16} /></Pressable>}
        </View>)}
      </ScrollView>}
      <View>
        {/* A trailing zero-width space makes a final newline count as a line, as it does in the input. */}
        <Text testID="composer-measure" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" pointerEvents="none" onLayout={event => measure(event.nativeEvent.layout.height)} style={[type.body, styles.input, styles.measure]}>{fieldText}{'\u200b'}</Text>
        {plus}
        <Animated.View testID="composer-input" style={[{ height }, pin, place]}>
          <TextInput ref={input} testID="live-composer" accessibilityLabel={answer ? answerFieldLabel(answer.prompt) : placeholder} value={fieldText} editable={!answer || answer.editable} onChangeText={text => { if (answer) answer.write(text); else drafts.change(target, text); }} placeholder={answer ? ANSWER_PLACEHOLDER : enabled || queueable || !offline ? placeholder : 'Machine offline'} placeholderTextColor={colors.ink3} multiline submitBehavior="newline" onSubmitEditing={event => { if ('isComposing' in event.nativeEvent && event.nativeEvent.isComposing) return; if (answer) { if (!answerBlocked) answer.submit(); } else void send(); }} onFocus={() => { setFocused(true); onFocus(true); }} onBlur={() => { setFocused(false); onFocus(false); }} style={[type.body, styles.input]} />
        </Animated.View>
        {primary}
      </View>
    </FloatSurface>
    {showPickers && !!agent.row && <View style={styles.pickers}><ModelChip environmentId={target.environmentId} agent={agent} disabled={!enabled || !!answer} /><EffortChip agent={agent} disabled={!enabled || !!answer} /></View>}
  </View>;
}

/** `main` is the bot's home session: it never archives; `notice` is its failed ensure, `onRepair` ensures it again and `models` names its model. */
export function Conversation({ target, main = false, notice, onRepair, models }: { target: SessionRef; main?: boolean; notice?: string; onRepair?: () => void; models?: Partial<Record<string, AgentModel[]>> }) {
  const { source, machines, reconnect, machineList, synthetic, backgroundPreview, host } = useRuntime(), navigation = useLiveNavigation(), { profile, ref: home } = useMini(), name = profile?.name ?? 'Mini';
  const placeholder = main ? `Message ${name}` : 'Message';
  const machine = useSyncExternalStore(machineList.subscribe, machineList.getSnapshot).machines.find(item => item.environmentId === target.environmentId)?.name ?? 'This machine';
  const focused = useIsFocused(), shown = useScreenShown();
  const chat = useMemo(() => source.client.sessions.acquire(target, { view: 'chat', retention: 'opened' }), [source, target]);
  const state = useShownLease(chat, shown);
  useEffect(() => source.showing(target), [source, target]);
  const stopLease = useMemo(() => source.backgroundStops.acquire(target), [source, target]);
  const backgroundStop = useShownLease(stopLease, shown);
  const owner = useMemo(() => ({ source, environmentId: target.environmentId, sessionId: target.sessionId, requests: new Set<object>() }), [source, target.environmentId, target.sessionId]);
  const activeOwner = useRef<typeof owner | null>(null);
  useEffect(() => { activeOwner.current = owner; return () => { activeOwner.current = null; modals.closeWhere(request => owner.requests.has(request.props)); }; }, [owner]);
  const openBackground = useCallback((row: BackgroundCommandRow) => {
    const props = { source, target, blockId: row.id, title: row.title };
    owner.requests.add(props);
    void modals.openUntilClosed('background-output', props).finally(() => owner.requests.delete(props));
  }, [source, target, owner]);
  const watched = useLease(useMemo(() => source.client.agents.acquire(target), [source, target]));
  const index = useLease(useMemo(() => source.client.indexes.acquire(target.environmentId), [source, target.environmentId]));
  const status = useSyncExternalStore(fn => machines.subscribeStatus(target.environmentId, () => fn()), () => machines.status(target.environmentId));
  const savedAt = state.kind === 'stale' && state.cause === 'saved' ? state.savedAt : undefined;
  const warning = useMachineWarning(target.environmentId, machine, savedAt), runBanner = useBannerAction();
  useStatusBanner(state.kind === 'stale' && state.cause === 'resync' ? RESYNCING : undefined);
  const savedCopy = useCalmShown(status.kind === 'open' && state.kind === 'stale' && state.cause === 'saved');
  const { list, setList, nearBottom, dockHeight, setDockHeight, showJump, jump, follow, hold, setFocused, scroll, beginDrag } = useThreadPosition<Turn, FlatList<Turn>>(false), inset = useSafeAreaInsets();
  const mascots = useMascots(target.environmentId);
  const session = useMemo(() => {
    const value = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
    if (!value || state.kind !== 'stale' || state.cause !== 'saved') return value;
    return { ...value, status: value.status === 'running' ? 'idle' as const : value.status, session: { ...value.session, busy: false, blocks: value.session.blocks?.map((block): Block => {
      if (isKnownBlock(block) && block.role === 'user' && block.turn && ['running', 'submitted'].includes(block.turn.state)) return { ...block, turn: { ...block.turn, state: 'unknown' } };
      return { ...block, streaming: false } as Block;
    }) } };
  }, [state]);
  useMachineBanner([target.environmentId], state.kind === 'loading' && !session ? { header: true } : { header: true, island: true });
  // Each grouping reuses the previous one's unchanged turns, so a streamed update renders only the turn it changes.
  const [group] = useState(() => { let previous: readonly Turn[] | undefined; return (next: HostSession['session']) => (previous = turnsOfSession(next, previous)); });
  const turns = useMemo(() => session ? group(session.session) : [], [group, session]);
  const feed = useFeedOpen(turns, !!session), shownTurns = useMemo(() => turns.slice(feed.first), [turns, feed.first]);
  const helpers = useMemo(() => {
    if (!session) return undefined;
    const value = watched.kind === 'live' || watched.kind === 'stale' ? watched.value : watched.kind === 'error' ? watched.previous : undefined;
    return subagentPanel(session, value, undefined, index.rows, { sessionId: home?.sessionId, shape: profile?.shape, color: profile?.color });
  }, [session, watched, index.rows, home?.sessionId, profile?.shape, profile?.color]);
  const subagents = useMemo(() => helpers ? [...helpers.agents, ...helpers.builtin, ...helpers.earlier] : [], [helpers]);
  const [groupSubagents] = useState(() => {
    let previous: ReadonlyMap<string, { key: string; rows: readonly SubagentRow[] }> = new Map();
    return (rows: readonly SubagentRow[]) => previous = sameEntries(subagentsByTurn(rows, previous), previous);
  });
  const turnSubagents = useMemo(() => groupSubagents(subagents), [groupSubagents, subagents]);
  const [groupReceipts] = useState(() => {
    let previous: ReadonlyMap<string, readonly Receipt[]> = new Map();
    return (next: readonly Turn[], panel: SubagentPanel | undefined) => previous = sameEntries(receiptsByTurn(next, panel, previous), previous);
  });
  const receipts = useMemo(() => groupReceipts(turns, helpers), [groupReceipts, turns, helpers]);
  // A receipt can name an archived child, which the pills leave out.
  const runs = useRef(helpers);
  useLayoutEffect(() => { runs.current = helpers; });
  const openRun = useCallback((runId: string) => {
    const panel = runs.current, row = panel && [...panel.children, ...panel.builtin, ...panel.earlier].find(item => item.id === runId);
    if (row) openSubagent(navigation, target, row);
  }, [navigation, target]);
  const [keepSenders] = useState(() => keptByKey((rows: readonly SessionRow[]) => JSON.stringify(rows.map(row => [row.id, row.title, row.harness]))));
  const senderSource = useMemo(() => keepSenders(index.rows), [keepSenders, index.rows]);
  const senderRows = useMemo(() => sendersOf(senderSource), [senderSource]);
  const sender = useCallback((envelope: AgentEnvelope): Asker => {
    const mini = home?.environmentId === target.environmentId && home.sessionId === envelope.from;
    const who = agentSender(envelope, mini ? { title: name } : senderRows.get(envelope.from), 'Another session');
    return { name: who.name, face: who.automation ? <Icon name="zap" size={18} color={colors.ink2} /> : mini ? <MiniFace profile={profile} size={18} /> : <SessionFace sessionId={envelope.from} mascot={mascots(envelope.from)} size={18} /> };
  }, [home, target.environmentId, name, profile, senderRows, mascots]);
  const mascot = useMemo(() => main ? undefined : mascots(target.sessionId), [main, mascots, target.sessionId]);
  const [keepAgents] = useState(() => keptByKey((agents: HostSession['session']['nativeAgents']) => JSON.stringify(agents ?? null)));
  const nativeAgents = useMemo(() => keepAgents(session?.session.nativeAgents), [keepAgents, session]);
  const placed = useMemo(() => new Set(turns.filter((turn): turn is AgentTurnView => turn.kind === 'agent' && !turn.continues).map(turn => turn.user?.id)), [turns]);
  const reduced = useReducedMotion(), plays = focused && !reduced;
  const foreground = useSyncExternalStore(subscribeAppState, inForeground);
  const arriving = useArrivingTurns(refKey(target), turns, state.kind === 'live', plays);
  const enabled = state.kind === 'live' && status.kind === 'open';
  const queueable = conversationQueueable(status, session, state.kind === 'stale');
  const queuedSends = source.client.queuedSends;
  const allQueued = useSyncExternalStore(queuedSends?.subscribe ?? subscribeNothing, () => queuedSends?.getSnapshot() ?? NO_QUEUED);
  const queuedHere = useMemo(() => allQueued.filter(send => send.environmentId === target.environmentId && send.sessionId === target.sessionId
    && !queuedSendProjected(send, session)), [allQueued, target, session]);
  const arrived = allQueued.filter(send => send.environmentId === target.environmentId && send.sessionId === target.sessionId && (send.phase === 'accepted' || send.phase === 'uncertain')
    && queuedSendProjected(send, session)).map(send => send.commandId).join('\n');
  useEffect(() => { for (const id of arrived ? arrived.split('\n') : []) queuedSends?.settle(id); }, [arrived, queuedSends]);
  const retryableId = retryableTurnId(session, state.kind === 'live' && !session?.session.parentSessionId && !session?.archived);
  /** The turn the feed holds at its top, as content above it settles, until the reader drags or goes to the end. */
  const unread = useRef<string | undefined>(undefined), latestShown = useRef(shownTurns), measured = useRef({ content: 0, viewport: 0, offset: 0, feed: '' }), cellTops = useRef(new Map<string, number>());
  const shownRead = useRef(state);
  useLayoutEffect(() => { latestShown.current = shownTurns; shownRead.current = state; });
  const island = warning ? { title: warning.title, detail: warning.detail, action: warning.action && { label: warning.action.label, pair: warning.action.kind !== 'retry', onPress: () => runBanner(warning.action!.kind, target.environmentId) } }
    : savedCopy ? { title: 'Saved copy', detail: undefined, action: { label: 'Retry', onPress: () => source.client.sessions.retry(target, 'chat') } } : undefined;
  const [fits, setFits] = useState(false), room = island && fits ? ISLAND_ROOM : 0;
  const feedTop = Math.max(54, inset.top) + 60 + room;
  const holdUnread = () => {
    const at = latestShown.current.findIndex(turn => turn.id === unread.current);
    if (at < 0) return;
    const top = cellTops.current.get(unread.current!);
    feed.anchorAt(top === undefined ? null : top - feedTop);
    list.current?.scrollToIndex({ index: at, animated: false, viewOffset: feedTop });
  };
  const latestHold = useRef(holdUnread);
  useLayoutEffect(() => { latestHold.current = holdUnread; });
  const readEnd = useLastRead({
    target, value: session, turns, live: state.kind === 'live', visible: focused && foreground, reading: () => !nearBottom.current && !unread.current,
    seesEnd: () => measured.current.feed === feedKey(latestShown.current) && measured.current.content > 0 && measured.current.content - measured.current.viewport - measured.current.offset <= END_IN_VIEW,
    settled: () => feed.placed && chat.getSnapshot() === shownRead.current && cellTops.current.has(latestShown.current[latestShown.current.length - 1]?.id ?? ''),
    place(turnId) {
      unread.current = turnId; hold();
      feed.anchorAt(null);
      feed.reveal(turns.findIndex(turn => turn.id === turnId));
      holdUnread();
    },
  });
  const reportCellTop = useCallback((turnId: string, top: number) => {
    cellTops.current.set(turnId, top);
    if (turnId === unread.current) latestHold.current();
    readEnd();
  }, [readEnd]);
  useEffect(() => { if (feed.placed) readEnd(); }, [feed.placed, readEnd]);
  const toEnd = () => { unread.current = undefined; feed.anchorAt(undefined); jump(); };
  const sessionCwd = session?.session.worktreeCwd ?? session?.session.cwd;
  const files = useMemo(() => ({
    openFile: (file: FilePreviewFile) => navigation.navigate('File', { environmentId: target.environmentId, file }),
    openReference: (reference: string, location?: FilePreviewLocation) => navigation.navigate('File', { environmentId: target.environmentId, file: fileFromReference(reference, sessionCwd ?? '', location) }),
  }), [navigation, target.environmentId, sessionCwd]);
  useEffect(() => { if (focused && feed.placed) hideSplash(); }, [focused, feed.placed]);
  const composerInput = useRef<TextInput>(null), archiving = useRef(false), deleting = useRef(false), seenUnarchived = useRef(false);
  const archiveKey = `${refKey(target)}:archive`, stopKey = `${refKey(target)}:stop`, restoreKey = `${refKey(target)}:restore`, deleteKey = `${refKey(target)}:delete`;
  const retryKey = `${refKey(target)}:retry`;
  const retryOutcome = useStoreSelector(source.client.commands, commands => commands.get(retryKey));
  const retryPending = retryOutcome?.kind === 'pending' || retryOutcome?.kind === 'uncertain';
  const usageLimitKey = `${refKey(target)}:usageLimit`;
  const usageLimitOutcome = useStoreSelector(source.client.commands, commands => commands.get(usageLimitKey));
  const [composerSignIn, setComposerSignIn] = useState<string>();
  const stopOperation = useStoreSelector(source.client.commands, commands => commands.get(stopKey));
  const stopLocked = backgroundStop.command?.kind === 'pending' || backgroundStop.command?.kind === 'uncertain' || stopOperation?.kind === 'pending' || stopOperation?.kind === 'uncertain';
  const stoppable = backgroundStop.scope.kind !== 'none';
  const stopDisabled = !enabled || stopLocked || (backgroundStop.scope.kind === 'idle-all' && !backgroundStop.ready);
  useEffect(() => {
    if (state.kind === 'live' && !state.value.archived) seenUnarchived.current = true;
    if (!main && state.kind === 'missing' && !deleting.current) navigation.navigate('Home');
    // An archive made elsewhere shows Archives; this page's own archive goes Home instead. An archived sub-agent stays readable from its parent.
    else if (!main && !archiving.current && seenUnarchived.current && state.kind === 'live' && state.value.archived && !state.value.session.parentSessionId) navigation.replace('Archives');
  }, [main, state, navigation]);
  const restoreOutcome = useStoreSelector(source.client.commands, commands => commands.get(restoreKey)?.kind);
  const deleteOutcome = useStoreSelector(source.client.commands, commands => commands.get(deleteKey)?.kind);
  const archivedPending = [restoreOutcome, deleteOutcome].some(kind => kind === 'pending' || kind === 'uncertain');
  const [links] = useState(createFeedLinkViewport);
  const viewableLinks = useCallback(({ viewableItems }: { viewableItems: { item: Turn; isViewable: boolean }[] }) => {
    links.show(viewableItems.filter(row => row.isViewable).map(row => row.item.id));
  }, [links]);
  const linkInk = colors.ink, linkSurface = colors.bg, linkOpen = colors.ok, linkMerged = colors.tone1, linkClosed = colors.attn, linkDraft = colors.ink3, linkRunning = colors.ink2;
  const linkColors = useMemo(() => ({ ink: linkInk, surface: linkSurface, open: linkOpen, merged: linkMerged, closed: linkClosed, draft: linkDraft, running: linkRunning }), [linkInk, linkSurface, linkOpen, linkMerged, linkClosed, linkDraft, linkRunning]);
  const renderTurn = useCallback(({ item }: ListRenderItemInfo<Turn>) => <FeedLinkRow viewport={links} id={item.id}><TurnRow turn={item} target={target} mascot={mascot} enabled={enabled} profile={profile} enters={arriving.has(item.id)} receipts={receipts.get(item.id)} onOpenRun={openRun} retryableId={retryableId} main={main} nativeAgents={nativeAgents} onBackground={openBackground} sender={item.kind === 'user' && item.envelope ? sender : undefined} subagents={item.kind === 'agent' && item.user && !item.continues ? turnSubagents.get(item.user.id)?.rows : undefined} /></FeedLinkRow>,
    [links, target, mascot, enabled, profile, arriving, receipts, openRun, retryableId, main, nativeAgents, openBackground, sender, turnSubagents]);
  const turnKey = useCallback((turn: Turn) => `${refKey(target)}:${turn.id}`, [target]);
  const retry = () => machines.status(target.environmentId).kind === 'open' ? source.client.sessions.retry(target, 'chat') : reconnect(target.environmentId);
  const waitingMessages = queuedHere.map(send => {
    const params = send.params as { text?: string; attachments?: Attachment[] }, text = params.text ?? '';
    return <View key={send.commandId} style={styles.queuedMessage}>
      {!!params.attachments?.length && <View style={styles.queuedFiles}>{queuedFiles(params.attachments).map(({ key, file }) => <TranscriptAttachment key={key} file={file} environmentId={target.environmentId} sent />)}</View>}
      {!!text.trim() && <View style={[styles.bubble, styles.queuedBubble, { maxWidth: userBubbleWidth(text) }]}><Text selectable style={[type.body, { color: colors.ink }]}>{text}</Text></View>}
      <QueuedSendStatus target={target} send={send} open={status.kind === 'open'} />
    </View>;
  });
  if (state.kind === 'loading' && !session) {
    const row = index.rows.find(item => item.id === target.sessionId);
    const canCompose = row && !row.archived && !row.parentSessionId && status.kind !== 'failed';
    const label = main ? `Loading ${name}` : 'Loading conversation';
    return <FileOpenProvider value={files}><View style={styles.screen}>
      <View accessible accessibilityRole="progressbar" accessibilityLabel={label} onLayout={focused ? hideSplash : undefined} style={[StyleSheet.absoluteFill, styles.loading]}>
        {main && <MiniFace profile={profile} size={84} live />}
        <FloatSurface style={styles.loadingPill}><LiveDots /><Text style={styles.loadingText}>{label}</Text></FloatSurface>
      </View>
      {canCompose && <View style={styles.loadingComposer}>
        {waitingMessages}
        <DockSurface showJump={false} onHeight={setDockHeight} onJump={toEnd}>
          <LiveComposer target={target} busy={row.status === 'running'} enabled={false} queueable onFocus={setFocused} onSent={toEnd} />
        </DockSurface>
      </View>}
      {!main && <TaskChrome target={target} title="Conversation" />}
    </View></FileOpenProvider>;
  }
  if (!session) {
    const failure = failureCopy(state.kind === 'error' ? state.message : 'not_found', machine);
    return <View style={styles.screen}>
      <ScrollView onLayout={focused ? hideSplash : undefined} contentContainerStyle={[styles.state, styles.centered, { paddingTop: Math.max(54, inset.top) + 60, paddingBottom: inset.bottom + 40 }]}>
        <StatePanel mood="sad" badge={state.kind === 'error' && state.message === 'environment_offline' ? 'wifi-off' : state.kind === 'error' && state.message === 'forbidden' ? 'lock' : undefined} title={failure.title} detail={failure.detail}
          action={failure.retry ? { label: 'Try again', onPress: retry } : main && onRepair ? { label: 'Try again', onPress: onRepair } : undefined}
          secondary={main ? undefined : { label: `Back to ${name}`, onPress: () => navigation.popTo('Home') }} />
      </ScrollView>
      {!main && <TaskChrome target={target} title="Conversation" />}
    </View>;
  }
  const child = !!session.session.parentSessionId;
  async function archive() {
    if (!await modals.openUntilClosed('confirm', { title: 'Archive conversation?', body: 'This also archives its attached descendants.', yes: 'Archive', danger: true })) return;
    archiving.current = true;
    const result = await archiveConversation(source.client.commands, archiveKey, target.environmentId, { projectId: session!.projectId, sessionId: target.sessionId },
      async () => !!await modals.openUntilClosed('confirm', { ...STOP_AND_ARCHIVE, danger: true }));
    // An uncertain archive's retry stays reachable on Home (UnconfirmedActions).
    if (result.kind === 'refused') archiving.current = false;
    else navigation.navigate('Home');
  }
  async function unarchive() {
    await unarchiveConversation(source.client.commands, restoreKey, target.environmentId, { projectId: session!.projectId, sessionId: target.sessionId });
  }
  async function remove() {
    const { projectId, archivedAt } = session!;
    if (!await confirmDeleteArchived(props => {
      owner.requests.add(props);
      return modals.openUntilClosed('confirm', props).finally(() => owner.requests.delete(props));
    })) return;
    if (activeOwner.current !== owner) return;
    const current = chat.getSnapshot();
    if (machines.status(target.environmentId).kind !== 'open' || current.kind !== 'live'
      || !current.value.archived || current.value.archivedAt !== archivedAt || current.value.projectId !== projectId
      || current.value.session.id !== target.sessionId) {
      const error = { message: 'The archived conversation changed. Nothing was deleted.' };
      owner.requests.add(error);
      void modals.openUntilClosed('backend-error', error).finally(() => owner.requests.delete(error));
      return;
    }
    deleting.current = true;
    const result = await deleteConversation(source.client.commands, deleteKey, target.environmentId, { projectId, sessionId: target.sessionId });
    if (result.kind !== 'accepted') { deleting.current = false; return; }
    if (navigation.canGoBack()) navigation.goBack();
    else navigation.navigate('Home');
  }
  async function stop() {
    if (activeOwner.current !== owner || machines.status(target.environmentId).kind !== 'open') return;
    const foreground = source.client.commands.getSnapshot().get(stopKey);
    if (foreground?.kind === 'pending' || foreground?.kind === 'uncertain') return;
    const current = stopLease.getSnapshot();
    if (current.command?.kind === 'pending' || current.command?.kind === 'uncertain') return;
    if (current.scope.kind === 'foreground') {
      const read = current.session;
      const params = read.kind === 'live' ? planCancel(read.value, false) : undefined;
      if (params) await source.client.commands.execute(stopKey, target.environmentId, 'sessions.cancel', params);
    } else if (current.scope.kind === 'idle-all' && current.ready) {
      const props: LiveModalDefs['background-stop']['props'] = { source, target, onConfirm: async () => {
        if (activeOwner.current !== owner) return;
        const result = await source.backgroundStops.confirm(target);
        modals.closeWhere(request => request.props === props);
        await closed;
        if (result?.kind === 'refused' && activeOwner.current === owner) {
          const error = { message: String(result.error instanceof Error ? result.error.message : result.error) };
          owner.requests.add(error);
          void modals.openUntilClosed('backend-error', error).finally(() => owner.requests.delete(error));
        }
      } };
      owner.requests.add(props);
      const closed = modals.openUntilClosed('background-stop', props).finally(() => owner.requests.delete(props));
    }
  }
  const agent = `${harnessTitle(session.session.harness)} · ${models?.[session.session.harness]?.find(model => model.id === session.session.model)?.name ?? session.session.model}`;
  async function actions() {
    const action = await modals.openUntilClosed('conversation-actions', { title: main ? name : sessionDisplayTitle(session!.session.title, session!.session.harness as HarnessId), detail: agent, enabled, stoppable: stoppable && !stopDisabled, archivable: !main && !session!.archived });
    if (machines.status(target.environmentId).kind !== 'open') return;
    if (action === 'archive') await archive();
    else if (action === 'stop') await stop();
  }
  return <FeedLinksProvider key={refKey(target)} call={host.call} env={target.environmentId} cwd={session.session.cwd} fileCwd={sessionCwd} active={shown && foreground && status.kind === 'open'} colors={linkColors}><FileOpenProvider value={files}><CellTop.Provider value={reportCellTop}><ComposerSignIn.Provider value={composerSignIn}><View testID="conversation" style={styles.screen}>
    <FlatList ref={setList} testID="live-transcript" style={{ opacity: feed.placed ? 1 : 0 }} data={shownTurns} CellRendererComponent={TurnCell} initialNumToRender={feed.initialCount} maintainVisibleContentPosition={KEEP_VISIBLE} onLayout={event => { measured.current.viewport = event.nativeEvent.layout.height; setFits(measured.current.content > 0 && measured.current.content - room <= event.nativeEvent.layout.height); feed.onViewport(event.nativeEvent.layout.height); readEnd(); }} keyExtractor={turnKey} renderItem={renderTurn} onViewableItemsChanged={viewableLinks} {...MEMOIZED_ITEM_RENDERER}
      ListFooterComponent={<View style={styles.footer}><SubagentsPill target={target} enabled={enabled} rows={subagents.filter(row => row.turnId === undefined || !placed.has(row.turnId))} />
        {session.session.queuedMessages?.map(message => {
          const reports = agentReceipts(message, helpers);
          const steered = isAgentSteer(message, !!session.session.busy);
          const { text, note } = queuedMessageCopy(message, session.session.queueStatus === 'paused');
          const automated = queuedAutomation(message, session.session);
          if (automated) return <View key={message.id} style={styles.receiptQueue}>
            <Asked face={<Icon name="zap" size={18} color={colors.ink2} />} name={automated.name} text={automated.body} />
            {automated.note && <View style={styles.queuedNote}><Icon name="clock" size={13} color={colors.ink3} /><Text style={type.meta}>{automated.note}</Text></View>}
            {automated.discardable && <ReportQueueAction target={target} queueId={message.id} enabled={enabled} />}
          </View>;
          return reports ? <View key={message.id} style={styles.receiptQueue}><View style={styles.receiptQueueReports}>{reports.map(receipt => { const rowId = receipt.rowId; return <AgentReceipt key={receipt.sessionId} receipt={receipt} queued={!steered} onOpen={rowId ? () => openRun(rowId) : undefined} />; })}</View>{session.session.queueStatus === 'paused' && !steered && <ReportQueueAction target={target} queueId={message.id} enabled={enabled} />}</View>
            : <View key={message.id} style={styles.queuedMessage}>
              {!!message.attachments?.length && <View style={styles.queuedFiles}>{queuedFiles(message.attachments).map(({ key, file }) => <TranscriptAttachment key={key} file={file} environmentId={target.environmentId} sent />)}</View>}
              {!!text.trim() && <View style={[styles.bubble, styles.queuedBubble, { maxWidth: userBubbleWidth(text) }]}><Text selectable style={[type.body, { color: colors.ink }]}>{readableAutomationText(text)}</Text></View>}
              <View style={styles.queuedNote}><Icon name="clock" size={13} color={colors.ink3} /><Text style={type.meta}>{note}</Text></View>
              {session.session.queuePause === 'edit' && session.session.queuedMessages?.[0]?.id === message.id && <ReportQueueAction target={target} queueId={message.id} enabled={enabled} />}
            </View>;
        })}{session.session.queueStatus === 'paused' && !!session.session.queuedMessages?.length && <View style={styles.queuePause}><Text style={styles.queuePauseText}>Queue paused</Text><ReportQueueAction target={target} enabled={enabled} /></View>}
        {waitingMessages}
        {state.kind === 'error' && <UnavailableCard reason={state.message} machine={machine} onRetry={retry} />}
      </View>}
      ListHeaderComponent={<View style={styles.threadHeader}>
        {__DEV__ && synthetic && backgroundPreview && <Button small label="Advance background preview" variant="quiet" onPress={backgroundPreview.advance} />}
        <CommandStatus operation={archiveKey} /><CommandStatus operation={stopKey} /><CommandStatus operation={retryKey} /><CommandStatus operation={restoreKey} /><CommandStatus operation={deleteKey} />
        {(backgroundStop.command?.kind === 'pending' || backgroundStop.command?.kind === 'uncertain') && <CommandStatus operation={backgroundStop.key} />}
        {!session.session.usageLimit && (usageLimitOutcome?.kind === 'pending' || usageLimitOutcome?.kind === 'uncertain') && <CommandStatus operation={usageLimitKey} retryContext="Usage limit" />}
        {notice && <Text accessibilityRole="alert" style={[type.body, styles.error]}>{notice}</Text>}
        <UnconfirmedActions except={target} />
        {main && <View style={styles.actions}><IconButton icon="chevron-down" label="Conversation actions" onPress={() => { void actions(); }} /></View>}
      </View>}
      contentContainerStyle={{ flexGrow: 1, paddingHorizontal: 16, paddingTop: feedTop, paddingBottom: child ? 8 : dockHeight + Math.max(28, inset.bottom) + 16 }}
      automaticallyAdjustKeyboardInsets keyboardDismissMode="on-drag" keyboardShouldPersistTaps="handled" onTouchEnd={() => Keyboard.dismiss()} onScroll={event => { measured.current = { ...measured.current, offset: event.nativeEvent.contentOffset.y, content: event.nativeEvent.contentSize.height, viewport: event.nativeEvent.layoutMeasurement.height, feed: feedKey(latestShown.current) }; feed.onOffset(event.nativeEvent.contentOffset.y); scroll(event); readEnd(); }} onScrollBeginDrag={() => { unread.current = undefined; feed.anchorAt(undefined); beginDrag(); }} onScrollToIndexFailed={missed => list.current?.scrollToOffset({ offset: missed.averageItemLength * missed.index, animated: false })} scrollEventThrottle={16} onContentSizeChange={(_width, height) => { measured.current = { ...measured.current, content: height, feed: feedKey(latestShown.current) }; setFits(height - room <= measured.current.viewport); if (unread.current) holdUnread(); else if (nearBottom.current) follow(); feed.onContentHeight(height); readEnd(); }} ListEmptyComponent={state.kind !== 'live' || session.session.queuedMessages?.length || queuedHere.length ? null : main ? <View style={styles.hello}><MiniFace profile={profile} size={84} live /><Text style={styles.helloText}>Say hi to {name}</Text></View> : <StatePanel mood="empty" badge="message-circle" title="No messages yet" />} />
    {child ? <View style={{ paddingBottom: inset.bottom }}><SubagentRuntime harness={session.session.harness} model={models?.[session.session.harness]?.find(model => model.id === session.session.model)?.name ?? session.session.model} effort={Object.entries(session.session.modelSettings ?? {}).find(([key]) => isEffortSettingId(key))?.[1]} stop={stoppable ? { disabled: stopDisabled, onPress: () => { void stop(); } } : undefined} /></View> : <DockSurface showJump={showJump} onHeight={setDockHeight} onJump={toEnd}>
      {session.archived ? <ArchivedBar disabled={!enabled || archivedPending} onUnarchive={unarchive} onDelete={remove} /> : <LiveComposer key={refKey(target)} inputRef={composerInput} answerKey={refKey(target)} target={target} session={session} enabled={enabled && !retryPending} queueable={queueable} onFocus={setFocused} onSent={toEnd} waiting={backgroundStop.scope.kind === 'idle-all'} stopDisabled={stopDisabled} onStop={stoppable ? () => { void stop(); } : undefined} placeholder={placeholder} onSignIn={setComposerSignIn} />}
    </DockSurface>}
    {island && <MachineIsland top={Math.max(54, inset.top) + 58} connecting={false} title={island.title} detail={island.detail} action={island.action} />}
    {!main && <TaskChrome target={target} title={sessionDisplayTitle(session.session.title, session.session.harness as HarnessId)} status={conversationStatus(index.rows.find(row => row.id === target.sessionId), session, turns)} read={state} readOnly={child && (state.kind !== 'stale' || state.cause === 'resync')} onActions={() => { void actions(); }} />}
  </View></ComposerSignIn.Provider></CellTop.Provider></FileOpenProvider></FeedLinksProvider>;
}
const CellTop = createContext<(turnId: string, top: number) => void>(() => {});
function TurnCell({ item, style, onLayout, children }: CellRendererProps<Turn>) {
  const report = useContext(CellTop);
  return <View testID={`turn-cell-${item.id}`} style={style} onLayout={event => { onLayout?.(event); report(item.id, event.nativeEvent.layout.y); }}>{children}</View>;
}
/** Earlier turns joining above leave the reader's place alone. Index 0 is the list's header: anchored on it at the top, they would push the reader's turn down (RCTScrollViewComponentView _prepareForMaintainVisibleScrollPosition). */
const KEEP_VISIBLE = { minIndexForVisible: 1 };
const styles = themed(() => StyleSheet.create({
  loading: { alignItems: 'center', justifyContent: 'center', gap: 18 },
  loadingComposer: { flex: 1, justifyContent: 'flex-end' },
  loadingPill: { height: 34, paddingHorizontal: 14, flexDirection: 'row', alignItems: 'center', gap: 8 },
  loadingText: { ...type.label, fontSize: 13, color: colors.ink2 },
  // The desktop's .thread gap between turns, .bot-col gap between a turn's parts and .bubble (apps/minibot-pc/src/styles/base.css).
  turn: { gap: 8, marginBottom: 16 },
  messageContent: { gap: 8 },
  user: { alignItems: 'flex-end', transformOrigin: 'bottom right' },
  sentFiles: { maxWidth: '70%', flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'flex-end', gap: 6 },
  bubble: { backgroundColor: colors.user, borderRadius: 24, borderBottomRightRadius: 8, paddingVertical: 12, paddingHorizontal: 16 },
  bot: { alignSelf: 'stretch' },
  replyFoot: { flexDirection: 'row', alignItems: 'center', alignSelf: 'flex-start' },
  signIn: { gap: 8, alignItems: 'flex-start' },
  replyCopy: { marginLeft: -10 },
  tasks: { gap: 2, marginTop: 8 },
  task: { flexDirection: 'row', gap: 8 },
  taskText: { flex: 1 },
  footer: { gap: 16 },
  queuedMessage: { alignItems: 'flex-end', gap: 8 },
  queuedFiles: { maxWidth: '70%', flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'flex-end', gap: 6 },
  queuedBubble: { backgroundColor: colors.sunk },
  queuedNote: { flexDirection: 'row', alignItems: 'center', gap: 4 },
  receiptQueue: { flexDirection: 'row', alignItems: 'flex-start', gap: 12 },
  receiptQueueReports: { flex: 1, minWidth: 0, gap: 8 },
  queuePause: { flexDirection: 'row', alignItems: 'center', gap: 8, marginTop: 8 },
  queuePauseText: { ...type.meta, fontSize: 13 },
  composer: { padding: 7 },
  answering: { outlineColor: colors.ask },
  inert: { opacity: 0.35 },
  error: { color: colors.attn }, composerError: { padding: 12, marginBottom: 8, gap: 8 },
  input: { flex: 1, minWidth: 0, paddingTop: 10, paddingBottom: 4, paddingHorizontal: 10, fontSize: 15.5, lineHeight: 22, textAlignVertical: 'top' },
  measure: { position: 'absolute', left: 0, right: 0, top: 0, flex: 0, opacity: 0 },
  icon: { position: 'absolute', left: 0, bottom: 0, width: 40, height: ROW, alignItems: 'center', justifyContent: 'center' },
  send: { position: 'absolute', right: 0, bottom: 0, width: ROW, height: ROW, borderRadius: 999, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.send },
  stop: { backgroundColor: colors.ink },
  uploads: { gap: 8, padding: 6, paddingBottom: 10 },
  upload: { height: 72, borderRadius: 12, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.sunk },
  uploadImage: { width: 72 },
  pickers: { flexDirection: 'row', alignItems: 'center', gap: 2, marginTop: 2, paddingHorizontal: 6 },
  thumbnail: { width: '100%', height: '100%', borderRadius: 12 },
  fileTile: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 4 },
  fileName: { ...type.meta, fontSize: 10, color: colors.ink },
  remove: { position: 'absolute', right: -3, top: -3, width: 22, height: 22, borderRadius: 11, backgroundColor: colors.raised, alignItems: 'center', justifyContent: 'center' },
  uploadStatus: { position: 'absolute', bottom: 0, left: 0, right: 0, backgroundColor: colors.surface, borderBottomLeftRadius: 12, borderBottomRightRadius: 12, padding: 3 },
  uploadText: { ...type.meta, fontSize: 9, textAlign: 'center' },
  retry: { position: 'absolute', top: 8, left: 8, padding: 6, borderRadius: 999, backgroundColor: colors.raised },
  threadHeader: { gap: 12, paddingBottom: 14 },
  hello: { alignItems: 'center', gap: 18, paddingTop: 72 },
  helloText: { ...type.title, fontSize: 30, lineHeight: 34.5, letterSpacing: -1.05, textAlign: 'center' },
  actions: { alignItems: 'flex-end' },
  screen: { flex: 1 }, state: { flexGrow: 1, paddingHorizontal: 14 }, centered: { justifyContent: 'center' },
}));
