import { Profiler, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ComponentProps, type Ref } from 'react';
import { AppState, StyleSheet, View, type LayoutChangeEvent, type LayoutRectangle } from 'react-native';
import { KeyboardController, KeyboardEvents, KeyboardStickyView } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useSharedValue } from 'react-native-reanimated';
import { useFocusEffect, useIsFocused } from '@react-navigation/native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { host } from '@minicode/host';
import { machineStatus, onMachineStatus } from '../app/hostRuntime';
import { FeedLinkScope, FileOpenProvider, useFeedLinkScope } from '@minicode/ui-native';
import { builtinRunsReader, canEditLastTurn, fileFromReference, HARNESS_TITLE, hostSessionBusy, isCompactingSession, runningTurnHarness, sentPlace, sessionDisplayTitle, SIGN_IN_NOT_ACTIVATED_READ_MS, signInNotActivated, sessionMascot, type BuiltinRun, type FilePreviewFile, type FilePreviewLocation, type HarnessId, type SessionRow } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { isKnownBlock, type Block, type HostSession, type SessionSendParams, type WatchedSession, type WatchedTombstone } from '@minicode/protocol';
import { openAutomation } from '../app/AppNavigator';
import { traceCommit, traceOpen } from '../app/openTrace';
import { useClientCommands } from '../app/ClientContext';
import { retained, type LoadState, type Routes } from '../app/types';
import { AgentBubble } from '../chat/AgentBubble';
import { AgentRequests } from '../chat/AgentRequests';
import { PendingAgentMessages } from '../chat/PendingAgentMessages';
import { agentMessageTurns } from '../chat/agentMessageTurns';
import { AnsweredQuestionsContext, StickyAnswersBefore } from '../chat/AnsweredQuestion';
import { AFTER_TRANSCRIPT, placeStickyAnswers } from '../chat/answeredQuestions';
import { UnavailableCard } from '../chat/UnavailableCard';
import { promptsOf } from '../chat/prompts';
import { AgentPlacementContext, AgentReportContext, runsByTurn, turnWindows, type AgentPlacement, type AgentReportPlacement } from '../chat/AgentRows';
import { ArchivedBar } from '../chat/ArchivedBar';
import { ChatBackground } from '../chat/ChatBackground';
import { ChatContext, ChatModelsContext, type ChatActions, type NoteSource } from '../chat/chatContext';
import { useProjectModels } from '../chat/ComposerMeta';
import { ChatHeader } from '../chat/ChatHeader';
import { Composer, type ComposerSheets } from '../chat/Composer';
import { HostDraftRecovery } from '../chat/HostDraftActions';
import { RequestRecovery } from '../chat/RequestCard';
import { approvals } from '../chat/requestState';
import { Transcript, type ChatScrollInputs, type TranscriptHandle } from '../chat/Transcript';
import { heldMessages, heldPlace, sentReply, sentTurn, turnsOfSession, type Turn, type UserTurnView } from '../chat/turns';
import { useSendWorking } from '../chat/sendWorking';
import { sentUploads } from '../chat/attachments/useUploads';
import { NotSentCards } from '../chat/NotSentCards';
import { QueuedSendCard, useQueuedSends } from '../chat/OperationView';
import { queuedSendProjected } from '@minicode/client';
import { useChildStarts, useWatching } from '../data/agents';
import { draftKey, operationKey, returnedKey } from '../data/commands';
import { noteRecentMachine, UNREACHABLE, useMachineOpen, useMachineState, type MachineKey } from '../data/machines';
import { usePrefs } from '../data/prefs';
import { getSessionIndex, useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { chained, jsonEqual } from '../data/storeKit';
import { turnHeights } from '../data/turnHeights';
import { acquireSession, loadOlderSession, retrySession, sessionState, sessionSynced, subscribeSession, useSessionSelector, type SessionState } from '../data/sessionStore';
import { unarchiveSession, type SessionTarget } from '../features/home/sessionActions';
import { runSessionMenu, type MenuSession } from '../features/home/sessionMenu';
import { removeMessageNote, saveMessageNote } from '../features/notes/saveMessageNote';
import { useNoteSources } from '../features/notes/useNoteSources';
import { usePinsFeed } from '../features/pins/feed';
import { CommandKindsContext, useCommandKindsStore } from '../chat/CommandKinds';
import { closeSheet, openSheet, openSheetUntilClosed, sheets as sheetHost, type SheetKind, type SheetProps, type SheetResult } from '../sheets/sheetContext';
import { space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { BlurBand } from '../ui/BlurBand';
import { floatBottom } from '../ui/Fab';
import { LoadingState } from '../ui/LoadingState';
import { useScreenInsets } from '../ui/PageHeader';
import { useConnectionBanner, useConnectionBannerVisible, useStatusBanner } from '../ui/ConnectionBanner';
import { ErrorState } from '../ui/ErrorState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { toast } from '../ui/Toast';
import { useAnnouncement } from '../ui/useAnnouncement';


type Header = { title: string; needs: boolean; working: boolean; ready: boolean };
type ChatSheetFocus = {
  owner: object;
  requests: Set<object>;
  menuPending?: boolean;
};
function headerOf(state: LoadState<HostSession>): Header | undefined {
  const value = retained(state);
  if (!value) return undefined;
  const needs = !!value.session.pendingQuestion || approvals(value).some(request => request.runId === value.runId && value.status === 'running');
  return { title: sessionDisplayTitle(value.session.title, value.session.harness as HarnessId), needs, working: hostSessionBusy(value) && !needs, ready: state.kind === 'ready' };
}
const sameHeader = (a?: Header, b?: Header) => a === b || (!!a && !!b && a.title === b.title && a.needs === b.needs && a.working === b.working && a.ready === b.ready);
function lastKnownUserBlock(blocks: readonly Block[] | undefined) {
  if (!blocks) return undefined;
  for (let index = blocks.length - 1; index >= 0; index--) {
    const block = blocks[index]!;
    if (isKnownBlock(block) && block.role === 'user' && !block.draft) return block;
  }
  return undefined;
}
function lastUserTurnWithTurn(blocks: readonly Block[] | undefined) {
  if (!blocks) return undefined;
  for (let index = blocks.length - 1; index >= 0; index--) {
    const block = blocks[index]!;
    if (isKnownBlock(block) && block.role === 'user' && block.turn) return block;
  }
  return undefined;
}
/** The last user turn's state, to see a viewed turn settle. */
function turnStateOf(state: LoadState<HostSession>): string | undefined {
  const last = lastUserTurnWithTurn(retained(state)?.session.blocks);
  return last ? `${last.id}:${last.turn?.state}` : undefined;
}
const SETTLED = /:(settled|failed|stopped|interrupted)$/;
/** The last turn's failure, announced once when it fails while the chat is open. */
function failureOf(state: LoadState<HostSession>): string | undefined {
  if (state.kind !== 'ready') return undefined;
  const last = lastUserTurnWithTurn(state.data.session.blocks);
  return last?.turn?.state === 'failed' ? last.turn.error || 'Turn failed' : undefined;
}


/** Silent by design (D68): a failed mark repeats on the next open. */
function markSeen(machine: MachineKey, projectId: string, sessionId: string) {
  if (machineStatus(machine).kind !== 'open') return;
  host.call('sessions.markSeen', { projectId, sessionId }, { env: machine }).catch(() => {});
}

const messageGone = () => toast({ text: 'That message is gone' });

type Windows = ReturnType<typeof turnWindows>;
/** The turns' windows, the previous object while no agent turn started or moved, so a streaming delta re-places no rows. */
function windowsOf(turns: readonly Turn[], previous: Windows | undefined): Windows {
  const replies = new Set(turns.filter(turn => turn.kind === 'agent').map(turn => turn.id));
  // Core omits an empty settled reply; its initiating message still owns a child-placement window.
  const windows = turns.flatMap<Parameters<typeof turnWindows>[0][number]>(turn => {
    if (turn.kind !== 'user' || !turn.block.turn || replies.has(`agent:${turn.block.id}`)) return [turn];
    const startedAt = turn.block.turn.startedAt ?? turn.block.startedAt;
    return startedAt == null ? [turn] : [{ kind: 'agent', id: turn.id, startedAt }];
  });
  const next = turnWindows(windows);
  const same = previous && previous.turnStarts.length === next.turnStarts.length && previous.turnStarts.every((at, index) => at === next.turnStarts[index])
    && [...next.turnIndex].every(([id, index]) => previous.turnIndex.get(id) === index);
  return same ? previous : next;
}

function tombstonesOf(watching: readonly WatchedSession[] | undefined, previous: ReadonlyMap<string, WatchedTombstone> | undefined): ReadonlyMap<string, WatchedTombstone> {
  const next = new Map((watching ?? []).flatMap(item => item.relation === 'child' && item.tombstone?.createdAt != null ? [[item.sessionId, item.tombstone] as const] : []));
  return previous && jsonEqual([...previous], [...next]) ? previous : next;
}


/** The session as its menu needs it (D22), from the session snapshot and whether its list row is pinned. */
function menuSessionOf(value: HostSession, pinned: boolean): MenuSession {
  const { id, harness, title, cwd, branch, providerSessionId } = value.session;
  const fallback = { disabled: !!value.session.fallbackDisabled, models: value.session.fallbackModels ?? [], primary: value.session.model };
  return { id, projectId: value.projectId, harness, title, cwd, pinned, archived: !!value.archived, fallback, ...(branch ? { branch } : {}), ...(providerSessionId ? { providerSessionId } : {}) };
}
/** The session's pending reminder on its machine (D20), read when its menu opens; none when it cannot be read. */
function reminderOf(machine: MachineKey, sessionId: string): Promise<number | undefined> {
  return host.call('reminders.list', {}, { env: machine }).then(rows => rows.find(row => row.sessionId === sessionId && row.firedAt == null)?.dueAt, () => undefined);
}

/**
 * The messages on their way into this session, as the turns their echoes will be (D109): one this
 * phone staged until the machine answers; each the machine holds (D276), from any device, where the
 * machine will put it, so one bound for the queue shows only as its queue line; and a send the
 * machine took but this phone's copy of the session doesn't show yet. Each goes in the same frame
 * as its echo, which has the same turn id, and an accepted send is cleared once the session has
 * its receipt's revision and no longer holds it. An edit of the last turn adds none: the turn it
 * edits stands in for it, as on the desktop.
 */
function useSentTurns(machineKey: MachineKey, sessionId: string, all: readonly Turn[], value: HostSession | undefined, queues: boolean): { sent: readonly UserTurnView[]; waiting: readonly UserTurnView[] } {
  const client = useClientCommands();
  const queued = useQueuedSends(machineKey, sessionId);
  const key = operationKey(machineKey, `send:${sessionId}`);
  const operation = useSyncExternalStore(client.subscribe, () => client.getSnapshot().operations.get(key));
  const staged = useSyncExternalStore(client.subscribe, () => client.getSnapshot().dispatching.get(key));
  const session = value?.session;
  const held = useMemo(() => session ? heldMessages(session) : [], [session]);
  const machineHas = (id: string) => held.some(message => message.id === id) || all.some(turn => turn.id === `user:${id}`)
    || !!value?.session.queuedMessages?.some(message => message.id === id);
  const busy = !!value && (value.status === 'running' || !!value.session.busy);
  const compacting = !!value && isCompactingSession(value);
  const harness = value ? runningTurnHarness(value) ?? value.session.harness : undefined;
  const switchingHarness = harness !== value?.session.harness;
  const into = (operation?.kind === 'pending' || operation?.kind === 'accepted') ? operation.command : undefined;
  // A steer that joins the running turn shows in it, like a send; one bound for the queue is its queue line.
  const command = into && ((into.method === 'sessions.send' && !compacting) || (into.method === 'sessions.steer' && harness && sentPlace({ busy, behavior: 'steer', harness, compacting, switchingHarness }) === 'transcript')) ? into : undefined;
  const receipt = operation?.kind === 'accepted' && command && (operation.method === 'sessions.send' || operation.method === 'sessions.steer') ? operation.result.revision : undefined;
  const reached = receipt !== undefined && !!value && value.revision >= receipt;
  const settled = reached && !held.some(message => message.id === command?.commandId);
  useEffect(() => { if (settled) client.clearAccepted(key); }, [settled, client, key]);
  const stagedId = staged && !queues && !staged.draft.composer?.editing && !machineHas(staged.commandId) ? staged.commandId : undefined;
  const commandId = command && !reached && !machineHas(command.commandId) ? command.commandId : undefined;
  const arrived = queued.filter(send => (send.phase === 'accepted' || send.phase === 'uncertain') && queuedSendProjected(send, value)).map(send => send.commandId).join('\n');
  useEffect(() => { for (const id of arrived ? arrived.split('\n') : []) client.queuedSends?.settle(id); }, [arrived, client]);
  const sent = useMemo(() => {
    const views: UserTurnView[] = [];
    if (staged && stagedId) views.push(sentTurn(stagedId, staged.message));
    for (const message of held) {
      if (harness && message.method !== 'editLastTurn' && heldPlace(message, busy, harness, compacting, switchingHarness) === 'transcript') views.push(sentTurn(message.id, message));
    }
    if (command && commandId && !views.some(view => view.block.id === commandId)) views.push(sentTurn(commandId, command.params));
    return views;
  }, [staged, stagedId, held, harness, busy, compacting, switchingHarness, command, commandId]);
  const waiting = useMemo(() => queued.filter(send => !queuedSendProjected(send, value))
    .map(send => sentTurn(send.commandId, send.params as SessionSendParams)), [queued, value]);
  return useMemo(() => ({ sent, waiting }), [sent, waiting]);
}

/**
 * The transcript as turns, reusing every turn a delta did not touch (D44); the only part of the
 * screen a delta re-renders. The turns place the rows of the agents this session started, in the
 * order `agents.watching` lists them (D237), and of the harness's own runs each turn spawned.
 */
function ChatTranscript({ machineKey, sessionId, target, inputs, transcript, onOpenAgent, onOpenSender, onOpenRun }: {
  machineKey: MachineKey; sessionId: string; target?: string; inputs: ChatScrollInputs; transcript: Ref<TranscriptHandle>;
  onOpenAgent: (row: SessionRow) => void; onOpenSender: (id: string, projectId?: string) => void; onOpenRun: (run: BuiltinRun) => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const focused = useIsFocused();
  const linkColors = useMemo(() => ({ ink: theme.link, surface: theme.bg, open: theme.done, merged: theme.command, closed: theme.failed, draft: theme.textTertiary, running: theme.textSecondary }), [theme]);
  const machineOpen = useMachineOpen(machineKey);
  const transcriptTop = useScreenInsets().transcript;
  const state = useSessionSelector(machineKey, sessionId, value => value);
  const unreachable = useUnreachable(machineKey);
  const notes = useNoteSources(machineKey, sessionId);
  const heights = useMemo(() => turnHeights(machineKey, sessionId), [machineKey, sessionId]);
  const [turnsOf] = useState(() => chained((session: HostSession['session'], previous: readonly Turn[] | undefined) => turnsOfSession(session, previous)));
  const value = retained(state);
  const all = useMemo(() => value ? turnsOf(value.session) : [], [turnsOf, value]);
  const agentMessages = useMemo(() => value ? agentMessageTurns(all, value) : undefined, [all, value]);
  const hasOlder = state.history?.hasOlder ?? false;
  const pins = usePinsFeed(machineKey, sessionId, state => state.notes);
  const [placeAnswers] = useState(() => chained(placeStickyAnswers));
  const answered = useMemo(() => placeAnswers(pins, agentMessages?.turns ?? all, hasOlder), [placeAnswers, pins, agentMessages, all, hasOlder]);
  const linkScope = useFeedLinkScope({ call: host.call, env: machineKey, sessionId, cwd: value?.session.cwd ?? '',
    fileCwd: value?.session.worktreeCwd ?? value?.session.cwd, active: !!value && focused && machineOpen, colors: linkColors });
  const followUp = usePrefs().prefs.followUp;
  const running = !!value && (value.status === 'running' || !!value.session.busy);
  const turnHarness = value && (runningTurnHarness(value) ?? value.session.harness);
  const { sent, waiting } = useSentTurns(machineKey, sessionId, all, value, !!value && sentPlace({
    busy: running, behavior: followUp, harness: turnHarness ?? value.session.harness, compacting: isCompactingSession(value),
    switchingHarness: turnHarness !== value.session.harness,
  }) !== 'transcript');
  const harness = value?.session.harness ?? '', model = value?.session.model ?? '';
  // A message into the running turn joins that turn's work (L1), so only a new turn gets a reply row.
  const turns = useMemo(() => {
    const accepted = agentMessages?.turns ?? all;
    const shown = sent.length ? [...accepted, ...sent, ...running ? [] : [sentReply(sent.at(-1)!, harness, model)]] : accepted;
    const pending = agentMessages?.waiting ?? [];
    return waiting.length || pending.length ? [...shown, ...waiting, ...pending] : shown;
  }, [agentMessages, all, sent, waiting, running, harness, model]);
  const editableId = useMemo(() => {
    if (!value) return undefined;
    const block = lastKnownUserBlock(value.session.blocks);
    if (!block || !canEditLastTurn(value.session, [block])) return undefined;
    // A compaction's message has no bubble to edit, and the message before it is no longer the
    // last; neither is one before an agent's report, nor a message another session sent.
    const last = all.findLast(turn => turn.kind === 'user' ? !turn.block.draft : !!turn.compact);
    const actor = last?.kind === 'user' ? last.block.actor ?? last.block.turn?.provenance?.initiatedBy : undefined;
    return last?.kind === 'user' && !last.envelope && actor?.kind !== 'agent' ? last.id : undefined;
  }, [value, all]);
  // An Operator's chat also shows the requests of the sessions it drives, as its machine's index follows them.
  const driven = useIndexValue(useSessionIndex(machineKey), index => index.getWatched(sessionId));
  // After the last turn, what other sessions queued for it, then its agents' requests; the same
  // element while its inputs hold, so a list update that changes no turn skips the transcript.
  // The queued part and the refused messages mount only while there is one, so a chat without one renders nothing more (J3).
  const incoming = useMemo(() => value && agentMessages && (agentMessages.queue.length > 0 || agentMessages.reports.length > 0)
    ? <PendingAgentMessages queue={agentMessages.queue} reports={agentMessages.reports} state={state} value={value} /> : null, [agentMessages, state, value]);
  const refused = !!value?.session.sending?.some(message => message.refused);
  const failed = state.kind === 'error' && !state.resyncing && !state.offline && state.savedAt === undefined;
  const reason = failed ? state.reason ?? state.message : undefined, gone = failed && !!state.gone;
  const queued = useQueuedSends(machineKey, sessionId);
  const hasTrailingAnswers = answered.has(AFTER_TRANSCRIPT);
  const footer = useMemo(() => <>{hasTrailingAnswers && <StickyAnswersBefore anchor={AFTER_TRANSCRIPT} />}{incoming}{refused && <NotSentCards />}{queued.map(send => <QueuedSendCard key={send.commandId} send={send} />)}<AgentRequests rootId={sessionId} extra={driven} />
    {reason !== undefined && <UnavailableCard reason={reason} gone={gone} />}</>, [hasTrailingAnswers, incoming, refused, queued, sessionId, driven, reason, gone]);
  const watching = useWatching(machineKey, sessionId, true);
  const [orderOf] = useState(() => chained<[readonly WatchedSession[] | undefined], readonly string[] | undefined>((items, previous) => {
    if (!items?.length) return undefined;
    if (previous && previous.length === items.length && items.every((item, index) => item.sessionId === previous[index])) return previous;
    return items.map(item => item.sessionId);
  }));
  const order = useMemo(() => orderOf(watching), [orderOf, watching]);
  const [readTombstones] = useState(() => chained(tombstonesOf));
  const tombstones = useMemo(() => readTombstones(watching), [readTombstones, watching]);
  const [placeOf] = useState(() => chained(windowsOf));
  const windows = useMemo(() => placeOf(all), [placeOf, all]);
  const [runsOf] = useState(builtinRunsReader);
  const [placeRuns] = useState(() => chained(runsByTurn));
  const runs = useMemo(() => placeRuns(all, runsOf(value)), [placeRuns, runsOf, all, value]);
  const children = useChildStarts(machineKey, sessionId);
  const historyStart = !windows.turnStarts.length ? Infinity : hasOlder ? windows.turnStarts[0]! : -Infinity;
  const historyEnd = value && state.kind !== 'ready' ? value.updatedAt + 1 : Infinity;
  const [rowedOf] = useState(() => chained<[number, number, readonly { id: string; createdAt: number }[], ReadonlyMap<string, WatchedTombstone>], ReadonlySet<string> | undefined>((
    start,
    end,
    list,
    deleted,
    previous,
  ) => {
    if (start >= end) return undefined;
    const next = new Set<string>();
    for (const row of list) if (row.createdAt >= start && row.createdAt < end && !deleted.has(row.id)) next.add(row.id);
    for (const [id, row] of deleted) if (row.createdAt != null && row.createdAt >= start && row.createdAt < end) next.add(id);
    if (previous && previous.size === next.size) {
      let same = true;
      for (const id of next) if (!previous.has(id)) { same = false; break; }
      if (same) return previous;
    }
    return next;
  }));
  const rowed = useMemo(() => rowedOf(historyStart, historyEnd, children, tombstones), [rowedOf, historyStart, historyEnd, children, tombstones]);
  const placement = useMemo<AgentPlacement>(() => ({ machineKey, parentId: sessionId, ...windows, historyStart, historyEnd, ...(order ? { order } : {}), open: onOpenAgent, openSender: onOpenSender, runs, openRun: onOpenRun, rowed, tombstones }),
    [machineKey, sessionId, windows, historyStart, historyEnd, order, onOpenAgent, onOpenSender, runs, onOpenRun, rowed, tombstones]);
  const reportPlacement = useMemo<AgentReportPlacement>(() => ({ rowed, tombstones, openSender: onOpenSender }), [rowed, tombstones, onOpenSender]);
  const loadingOlder = state.history?.loadingOlder ?? false;
  const onLoadOlder = useCallback(() => { void loadOlderSession(machineKey, sessionId); }, [machineKey, sessionId]);
  const synced = useSyncExternalStore(useCallback((listener: () => void) => subscribeSession(machineKey, sessionId, listener), [machineKey, sessionId]),
    () => sessionSynced(machineKey, sessionId));
  useStatusBanner(state.kind === 'error' && state.resyncing ? { tone: 'info', title: state.message, busy: true } : undefined);
  if (value) return <View style={styles.state}><FeedLinkScope key={sessionId} value={linkScope}>
    <AgentPlacementContext.Provider value={placement}>
      <AgentReportContext.Provider value={reportPlacement}>
        <AnsweredQuestionsContext.Provider value={answered}>
          <Transcript ref={transcript} sessionId={sessionId} turns={turns} editableId={editableId} notes={notes} inputs={inputs} headerInset={transcriptTop} heights={heights}
            hasOlder={hasOlder} loadingOlder={loadingOlder} onLoadOlder={onLoadOlder}
            {...(target === undefined ? {} : { target, synced, onTargetGone: messageGone })} footer={footer} {...(sent.length ? { sent: sent.at(-1)!.id } : {})} />
        </AnsweredQuestionsContext.Provider>
      </AgentReportContext.Provider>
    </AgentPlacementContext.Provider>
  </FeedLinkScope></View>;
  // Nothing saved to show from a machine that cannot answer: the page says so, in place of the banner.
  return <View style={[styles.state, { paddingTop: transcriptTop }]}>
    {unreachable ? <Unreachable sessions machineKey={machineKey} machineName={unreachable.name} state={unreachable.state} />
      : failed ? <ErrorState context="session" error={state.message} {...(state.gone ? {} : { onRetry: () => retrySession(machineKey, sessionId) })} />
      : <LoadingState label="Loading conversation" />}
    {queued.map(send => <QueuedSendCard key={send.commandId} send={send} />)}
  </View>;
}

/** A chat opened without its project (from a note or search, D63) stays read-only until the session says which project it is in. */
function ChatPending({ machineKey, sessionId }: { machineKey: MachineKey; sessionId: string }) {
  const styles = useStyles(makeStyles);
  const { transcript } = useScreenInsets();
  const state = useSessionSelector(machineKey, sessionId, value => value);
  const unreachable = useUnreachable(machineKey);
  return <View style={[styles.screen, { paddingTop: transcript }]}>
    {unreachable ? <Unreachable sessions machineKey={machineKey} machineName={unreachable.name} state={unreachable.state} />
      : state.kind === 'error' && !state.resyncing && !state.offline ? <ErrorState context="session" error={state.message} {...(state.gone ? {} : { onRetry: () => retrySession(machineKey, sessionId) })} />
      : <LoadingState label="Loading conversation" />}
  </View>;
}

function isSessionRefreshing(state: SessionState): boolean {
  return state.kind === 'error' && !!state.previous && !!(state.resyncing || state.offline || state.savedAt !== undefined);
}

function useChatCatchUp(machineKey: MachineKey, navigation: ChatProps['navigation']): boolean {
  const [waitingRound, setWaitingRound] = useState<number>();
  useEffect(() => {
    let away = false;
    const appState = AppState.addEventListener('change', next => {
      if (next === 'background') away = true;
      else if (next === 'active' && away) {
        away = false;
        if (navigation.isFocused()) setWaitingRound(current => (current ?? 0) + 1);
      }
    });
    const blur = navigation.addListener('blur', () => setWaitingRound(undefined));
    return () => { appState.remove(); blur(); };
  }, [navigation]);
  useEffect(() => {
    if (waitingRound === undefined) return;
    const abort = new AbortController();
    let inFlight: AbortController | undefined;
    const ping = () => {
      if (abort.signal.aborted || machineStatus(machineKey).kind !== 'open') return;
      inFlight?.abort();
      const current = inFlight = new AbortController();
      host.call('backend.ping', {}, { env: machineKey, signal: current.signal }).then(() => {
        if (abort.signal.aborted || current.signal.aborted) return;
        setWaitingRound(round => round === waitingRound ? undefined : round);
      }, () => {
        if (abort.signal.aborted || current.signal.aborted) return;
        if (machineStatus(machineKey).kind === 'open') setWaitingRound(round => round === waitingRound ? undefined : round);
      });
    };
    ping();
    const stop = onMachineStatus(machineKey, status => {
      if (status.kind === 'open') ping();
      else { inFlight?.abort(); inFlight = undefined; }
    });
    return () => { abort.abort(); inFlight?.abort(); stop(); };
  }, [waitingRound, machineKey]);
  return waitingRound !== undefined;
}

function ChatSyncHeader({ machineKey, sessionId, blank, navigation, ...props }: Omit<ComponentProps<typeof ChatHeader>, 'syncing'> & {
  sessionId: string; blank: boolean; navigation: ChatProps['navigation'];
}) {
  const refreshing = useSessionSelector(machineKey, sessionId, isSessionRefreshing);
  const returning = useChatCatchUp(machineKey, navigation);
  const bannerVisible = useConnectionBannerVisible();
  const machineState = useMachineState(machineKey);
  const unanswering = machineState !== undefined && UNREACHABLE.has(machineState.state.kind);
  const syncing = !blank && !unanswering && !bannerVisible && (refreshing || returning);
  return <ChatHeader {...props} machineKey={machineKey} syncing={syncing} />;
}

type ChatProps = NativeStackScreenProps<Routes, 'Chat'>;

/**
 * A conversation (R4, mockup app.js:402-406): the header and its session sheet, the transcript
 * opening at the bottom under its machine's connection card (D15), and the composer band on the
 * keyboard, or the Unarchive bar for an archived session. The header's ••• opens the session menu.
 * It holds the session topic while open (D46) and marks the session seen when it opens,
 * when a turn it shows settles, and when it closes (D68). A route without `projectId` takes it
 * from the session's home row, else from the session itself once loaded (D63).
 */
export function ChatScreen(props: ChatProps) {
  const { machine: machineKey, sessionId, projectId: routed } = props.route.params;
  useEffect(() => acquireSession(machineKey, sessionId), [machineKey, sessionId]);
  useEffect(() => noteRecentMachine(machineKey), [machineKey]);
  const loaded = useSessionSelector(machineKey, sessionId, state => retained(state)?.projectId);
  const index = useSessionIndex(machineKey);
  const indexed = useIndexValue(index, current => current.getSummary(sessionId)?.projectId);
  const projectId = routed ?? indexed ?? loaded;
  if (projectId === undefined) return <ChatPending machineKey={machineKey} sessionId={sessionId} />;
  return <Chat {...props} projectId={projectId} machineKey={machineKey} />;
}

function Chat({ route, navigation, projectId, machineKey }: ChatProps & { projectId: string; machineKey: MachineKey }) {
  const styles = useStyles(makeStyles);
  const insets = useSafeAreaInsets();
  const { sessionId, blockId } = route.params;
  const machineName = useMachineState(machineKey)?.name ?? machineKey;
  const client = useClientCommands();
  // A first message taken back or refused went back to its project's new-session page (D9); so does its chat.
  const returnedTo = useSyncExternalStore(client.subscribe, () => client.getSnapshot().returned.get(returnedKey(machineKey, sessionId)));
  useEffect(() => {
    if (returnedTo === undefined) return;
    client.takeReturned(returnedKey(machineKey, sessionId));
    navigation.replace('NewSession', { machine: machineKey, projectId: returnedTo });
  }, [returnedTo, client, machineKey, sessionId, navigation]);
  const appState = useRef(AppState.currentState);
  useEffect(() => {
    const subscription = AppState.addEventListener('change', state => {
      const before = appState.current;
      appState.current = state;
      if (state === 'active' && before !== 'active' && navigation.isFocused()) markSeen(machineKey, projectId, sessionId);
    });
    return () => subscription.remove();
  }, [navigation, machineKey, projectId, sessionId]);

  // The open's mark waits until the push has finished or the transcript is up and the app idle: it
  // updates the session list, and Home under the chat would re-derive its rows inside the open.
  // Leaving marks it in any case.
  useEffect(() => {
    let pending = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const mark = () => {
      if (timer !== undefined) { clearTimeout(timer); timer = undefined; }
      if (pending && appState.current === 'active') markSeen(machineKey, projectId, sessionId);
      pending = false;
    };
    const settled = navigation.addListener('transitionEnd', mark);
    timer = setTimeout(mark, OPEN_MARK_FALLBACK_MS);
    return () => {
      if (timer !== undefined) clearTimeout(timer);
      settled();
      pending = false;
      if (appState.current === 'active') markSeen(machineKey, projectId, sessionId);
    };
  }, [navigation, machineKey, projectId, sessionId]);
  const turnState = useSessionSelector(machineKey, sessionId, turnStateOf);
  const seenState = useRef(turnState);
  useEffect(() => {
    const before = seenState.current;
    seenState.current = turnState;
    if (appState.current === 'active' && navigation.isFocused() && before !== undefined && before !== turnState && turnState && SETTLED.test(turnState)) markSeen(machineKey, projectId, sessionId);
  }, [turnState, machineKey, projectId, sessionId, navigation]);

  const header = useSessionSelector(machineKey, sessionId, headerOf, sameHeader);
  const sending = useSendWorking(machineKey, sessionId);
  const savedAt = useSessionSelector(machineKey, sessionId, value => value.savedAt);
  // Without a conversation to keep, the transcript's place holds the unreachable state and its action.
  const blank = useSessionSelector(machineKey, sessionId, value => !retained(value));
  const bannerMachines = useMemo(() => blank ? [] : [machineKey], [blank, machineKey]);
  useConnectionBanner(bannerMachines, savedAt);
  useAnnouncement(useSessionSelector(machineKey, sessionId, failureOf));
  const sessionCwd = useSessionSelector(machineKey, sessionId, value => retained(value)?.session.cwd);
  const archived = useSessionSelector(machineKey, sessionId, value => !!retained(value)?.archived);
  const projectInfo = getSessionIndex(machineKey).getProjects().find(item => item.id === projectId);
  const summary = getSessionIndex(machineKey).getSummary(sessionId);
  const index = useSessionIndex(machineKey);
  const listed = useIndexValue(index, current => {
    const row = current.getSummary(sessionId);
    return !!row && !row.archived && !row.parentSessionId;
  });
  // A child keeps its parent identity in the header.
  const ownParent = useSessionSelector(machineKey, sessionId, value => retained(value)?.session.parentSessionId ?? undefined);
  const listedParent = useIndexValue(index, current => current.getSummary(sessionId)?.parentSessionId ?? undefined);
  const parentId = ownParent ?? listedParent;
  const parentTitle = useIndexValue(index, current => {
    const row = parentId === undefined ? undefined : current.getSummary(parentId);
    return row && sessionDisplayTitle(row.title, row.harness as HarnessId);
  });
  const ownMascot = useSessionSelector(machineKey, sessionId, value => { const held = retained(value); return held && sessionMascot(held); });
  const mascot = ownMascot ?? summary?.mascot;
  const cwd = projectInfo?.cwd ?? sessionCwd ?? '';
  const project = useMemo(() => ({ cwd, machine: machineKey }), [cwd, machineKey]);
  const sessionWorktree = useSessionSelector(machineKey, sessionId, value => retained(value)?.session.worktreeCwd ?? undefined);
  const files = useMemo(() => ({
    openFile: (file: FilePreviewFile) => navigation.navigate('File', { machine: machineKey, file }),
    openReference: (reference: string, location?: FilePreviewLocation) => navigation.navigate('File', { machine: machineKey, file: fileFromReference(reference, sessionWorktree ?? sessionCwd ?? cwd, location) }),
  }), [navigation, machineKey, sessionWorktree, sessionCwd, cwd]);

  const transcript = useRef<TranscriptHandle>(null);
  const [editing, setEditing] = useState(() => client.getSnapshot().drafts.get(draftKey(machineKey, { sessionId }))?.composer?.editing ?? false);
  const freeze = useSharedValue(false);
  const composerHeight = useSharedValue(0);
  const badgeRoom = useSharedValue(0);
  const bubbleRow = useSharedValue<LayoutRectangle | null>(null);
  const [bandHeight, setBandHeight] = useState(0);
  // The dock and the transcript rise by the same amount with the keyboard.
  const keyboardOffset = floatBottom(insets) - space.bottom;
  const inputs = useMemo<ChatScrollInputs>(() => ({ composerHeight, badgeRoom, freeze, offset: keyboardOffset }), [composerHeight, badgeRoom, freeze, keyboardOffset]);

  const sheetOwner = useMemo(() => ({ machineKey, sessionId, projectId }), [machineKey, sessionId, projectId]);
  const sheetFocus = useRef<ChatSheetFocus | undefined>(undefined);
  const keyboardHide = useRef<{ focus: ChatSheetFocus; done: Promise<void>; finish: () => void } | undefined>(undefined);
  useFocusEffect(useCallback(() => {
    const focus: ChatSheetFocus = { owner: sheetOwner, requests: new Set() };
    sheetFocus.current = focus;
    return () => {
      sheetFocus.current = undefined;
      if (keyboardHide.current?.focus === focus) keyboardHide.current.finish();
      sheetHost.closeWhere(request => focus.requests.has(request.props));
      freeze.set(false);
    };
  }, [sheetOwner, freeze]));
  const holdSheet = useCallback((props: object, focus = sheetFocus.current) => {
    if (!focus || sheetFocus.current !== focus || focus.owner !== sheetOwner || !navigation.isFocused() || focus.requests.has(props)) return undefined;
    if (focus.requests.size === 0) {
      if (KeyboardController.isVisible()) {
        let settle = () => {};
        const done = new Promise<void>(resolve => { settle = resolve; });
        const subscription = KeyboardEvents.addListener('keyboardDidHide', () => {
          if (keyboardHide.current?.done !== done) return;
          keyboardHide.current.finish();
          freeze.set(true);
        });
        keyboardHide.current = { focus, done, finish: () => { keyboardHide.current = undefined; subscription.remove(); settle(); } };
      } else freeze.set(true);
    }
    focus.requests.add(props);
    return () => {
      if (!focus.requests.delete(props) || focus.requests.size) return;
      if (keyboardHide.current?.focus === focus) keyboardHide.current.finish();
      if (sheetFocus.current === focus) freeze.set(false);
    };
  }, [sheetOwner, navigation, freeze]);

  /** Opens a chat sheet with the transcript frozen until it has closed (D41, D52). */
  const present = useCallback(async <K extends SheetKind>(kind: K, props: SheetProps<K>, focus = sheetFocus.current): Promise<SheetResult<K> | undefined> => {
    const release = holdSheet(props, focus);
    if (!release) return undefined;
    try {
      return await openSheet(kind, props, { onDismissed: release });
    } catch (error) {
      release();
      throw error;
    }
  }, [holdSheet]);
  /** The same, resolving once the sheet has closed, for the composer's attach flow (D04). */
  const presentClosed = useCallback(async <K extends SheetKind>(kind: K, props: SheetProps<K>, stackBehavior?: 'push') => {
    const focus = sheetFocus.current;
    const release = holdSheet(props, focus);
    if (!release) return undefined;
    const hidden = keyboardHide.current?.done;
    try {
      const result = await openSheetUntilClosed(kind, props, stackBehavior ? { stackBehavior } : undefined);
      if (result !== undefined) await hidden;
      return sheetFocus.current === focus && navigation.isFocused() ? result : undefined;
    } finally { release(); }
  }, [holdSheet, navigation]);
  const latest = useRef({ navigation, route });
  useLayoutEffect(() => { latest.current = { navigation, route }; });
  const chat = useMemo<ChatActions>(() => ({
    machineKey, sessionId, projectId, project, machineName,
    editLast: text => {
      const session = retained(sessionState(machineKey, sessionId))?.session;
      if (client.getSnapshot().dispatching.has(operationKey(machineKey, `send:${sessionId}`)) || (session && heldMessages(session).length)) return;
      const block = lastKnownUserBlock(session?.blocks);
      client.recall(draftKey(machineKey, { sessionId }), text, sentUploads(block?.attachments ?? []));
      setEditing(true);
    },
    note: (source: NoteSource) => {
      if (source.noteId !== undefined) { void removeMessageNote({ machineKey, noteId: source.noteId }); return; }
      const value = retained(sessionState(machineKey, sessionId));
      if (!value) return;
      const { id, title, harness, cwd } = value.session;
      void saveMessageNote({ machineKey, session: { id, title, harness, cwd, projectId: value.projectId }, blockId: source.blockId, text: source.text });
    },
    signIn: harness => {
      if (harness !== 'claude' && harness !== 'codex' && harness !== 'antigravity') { latest.current.navigation.push('Accounts', { machine: machineKey }); return; }
      const sheet = harness === 'codex' ? present('signin-device', { machine: machineKey }) : present('signin-code', { machine: machineKey, provider: harness });
      void sheet.then(landed => {
        if (!landed) return;
        const notActivated = signInNotActivated(landed);
        toast(notActivated ? { text: notActivated, duration: SIGN_IN_NOT_ACTIVATED_READ_MS } : { text: `Signed in to ${HARNESS_TITLE[harness]}` });
      });
    },
  }), [machineKey, sessionId, projectId, project, machineName, client, present]);
  const models = useProjectModels(projectId, machineKey);
  const commandKinds = useCommandKindsStore(machineKey, { sessionId });
  /** The objectives sheet (D107); its pick opens the editor on that objective or a new one. */
  const openObjectives = useCallback(async () => {
    const pick = await present('objectives', { machineKey, sessionId });
    if (pick) latest.current.navigation.push('Objective', { machine: machineKey, sessionId, ...(typeof pick === 'object' && 'objectiveId' in pick ? { objectiveId: pick.objectiveId } : {}) });
  }, [present, machineKey, sessionId]);
  const sheets = useMemo<ComposerSheets>(() => ({
    model: props => { void present('model', { projectId, machine: machineKey, ...props }); },
    effort: props => { void present('effort', props); },
    access: props => present('access', props),
    open: presentClosed,
    objective: () => {
      if (retained(sessionState(machineKey, sessionId))?.objectives?.length) void openObjectives();
      else latest.current.navigation.push('Objective', { machine: machineKey, sessionId });
    },
  }), [present, presentClosed, projectId, machineKey, sessionId, openObjectives]);
  /** Another session's chat from a sheet: the session that started this one, or one of its agents. */
  const openSession = useCallback((id: string, project: string) => { closeSheet(); latest.current.navigation.push('Chat', { machine: machineKey, sessionId: id, projectId: project }); }, [machineKey]);
  const openDetails = useCallback(() => {
    const session = retained(sessionState(machineKey, sessionId))?.session;
    const cwd = session?.worktreeCwd ?? session?.cwd ?? project.cwd;
    void present('context', { machineKey, sessionId, projectId, machineName, cwd, onOpenAutomation: id => { closeSheet(); openAutomation(machineKey, id); }, onOpenSession: openSession });
  }, [present, machineKey, sessionId, projectId, machineName, project.cwd, openSession]);
  /** A harness's own run, read-only on its own page. */
  const openRun = useCallback((runId: string) => { closeSheet(); latest.current.navigation.push('Run', { machine: machineKey, sessionId, runId }); }, [machineKey, sessionId]);
  const openRunRow = useCallback((run: BuiltinRun) => openRun(run.id), [openRun]);
  const openAgents = useCallback(() => { void present('agents', { machineKey, sessionId, onOpenSession: openSession, onOpenRun: openRun }); },
    [present, machineKey, sessionId, openSession, openRun]);
  const showObjectives = useCallback(() => { void openObjectives(); }, [openObjectives]);
  const showPrompts = useCallback(() => {
    const prompts = promptsOf(retained(sessionState(machineKey, sessionId))?.session.blocks ?? []);
    void present('prompts', { prompts }).then(turnId => { if (turnId) transcript.current?.reveal(turnId); });
  }, [present, machineKey, sessionId]);
  const showPinned = useCallback(() => { void present('pinned', { machineKey, sessionId }); }, [present, machineKey, sessionId]);
  const target: SessionTarget = useMemo(() => ({ machine: machineKey }), [machineKey]);
  const openMenu = useCallback(async () => {
    const focus = sheetFocus.current;
    if (!focus || focus.menuPending || focus.owner !== sheetOwner || !navigation.isFocused()) return;
    const value = retained(sessionState(machineKey, sessionId));
    if (!value) return;
    focus.menuPending = true;
    try {
      const reminderAt = value.archived ? undefined : reminderOf(machineKey, sessionId);
      const done = await runSessionMenu(client, target, menuSessionOf(value, !!getSessionIndex(machineKey).getSummary(sessionId)?.pinned),
        { machineName, ...(reminderAt === undefined ? {} : { reminderAt }) }, (kind, props) => present(kind, props, focus));
      if ((done === 'archive' || done === 'delete') && sheetFocus.current === focus && navigation.isFocused()) navigation.goBack();
    } finally { focus.menuPending = false; }
  }, [machineKey, sessionId, sheetOwner, navigation, present, client, target, machineName]);
  const showMenu = useCallback(() => { void openMenu(); }, [openMenu]);
  const unarchive = useCallback(() => {
    const value = retained(sessionState(machineKey, sessionId));
    if (value) void unarchiveSession(client, target, menuSessionOf(value, false));
  }, [machineKey, sessionId, client, target]);
  const followLatest = useCallback(() => transcript.current?.followLatest(), []);
  const openAgent = useCallback((row: SessionRow) => latest.current.navigation.push('Chat', { machine: machineKey, sessionId: row.id, projectId: row.projectId }), [machineKey]);
  const openSender = useCallback((id: string, project?: string) => {
    const nav = latest.current.navigation;
    if (!nav.isFocused()) return;
    const stack = nav.getState();
    const at = stack.routes.findLastIndex(route => {
      if (route.name !== 'Chat') return false;
      const { machine, sessionId } = route.params as Routes['Chat'];
      return machine === machineKey && sessionId === id;
    });
    if (at === stack.index) return;
    if (at >= 0) nav.pop(stack.index - at);
    else nav.push('Chat', { machine: machineKey, sessionId: id, projectId: project });
  }, [machineKey]);
  const endEditing = useCallback(() => setEditing(false), []);
  const setBand = useCallback((height: number) => {
    composerHeight.set(height);
    setBandHeight(height);
  }, [composerHeight]);
  const onBand = useCallback((event: LayoutChangeEvent) => setBand(event.nativeEvent.layout.height), [setBand]);
  // Read before the first frame (Fabric lays out in the commit and answers `measure` at once), so
  // the frosted band comes in with the push and the transcript's dock space is right when it
  // mounts; onLayout follows later changes.
  const dock = useRef<View>(null);
  useLayoutEffect(() => traceOpen(sessionId, 'screen commit'), [sessionId]);
  useLayoutEffect(() => { dock.current?.measure((_x, _y, _width, height) => { if (height > 0) setBand(height); }); }, [setBand]);

  // The transcript mounts in the task after the screen's, so the push starts on the header and
  // composer alone and the transcript renders while the screen mounts on the main thread.
  const [transcriptShown, showTranscript] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => showTranscript(true), 0);
    return () => clearTimeout(timer);
  }, []);
  // The daemon stores a title after its harness (`claude · …`); the header shows the title alone, as Home's rows do.
  const title = header?.title ?? (summary ? sessionDisplayTitle(summary.title, summary.harness as HarnessId) : '');
  return <FileOpenProvider value={files}><ChatContext.Provider value={chat}><ChatModelsContext.Provider value={models}><CommandKindsContext.Provider value={commandKinds}><Profiler id="chat" onRender={() => traceCommit(sessionId)}>
    <View style={styles.screen}>
      <ChatBackground project={project} />
      <View style={styles.column}>
        {transcriptShown && <ChatTranscript machineKey={machineKey} sessionId={sessionId} target={blockId} inputs={inputs} transcript={transcript} onOpenAgent={openAgent} onOpenSender={openSender} onOpenRun={openRunRow} />}
      </View>
      <ChatSyncHeader title={title} projectName={projectInfo?.name ?? ''} project={project} machineKey={machineKey} machineName={machineName}
        sessionId={sessionId} blank={blank} navigation={navigation}
        {...(parentId === undefined ? {} : { parent: parentTitle ?? '', agentMascot: mascot })}
        needs={header?.needs ?? false} working={!!header?.working || sending && !header?.needs} onDetails={openDetails} onMenu={showMenu} menuDisabled={!header?.ready} />
      <KeyboardStickyView style={styles.dock} offset={{ closed: 0, opened: keyboardOffset }}>
        {bandHeight > 0 && <BlurBand testID="composer-blur" position="bottom" height={bandHeight} />}
        <View ref={dock} testID="composer-band" onLayout={onBand} style={[styles.dockContent, { paddingBottom: floatBottom(insets) }]}>
          {archived ? <ArchivedBar disabled={!header?.ready} onUnarchive={unarchive} /> : <>
            <HostDraftRecovery />
            <RequestRecovery />
            <Composer listed={listed} editing={editing} onEditDone={endEditing} onAccepted={followLatest} sheets={sheets} badgeRoom={badgeRoom} bubbleRow={bubbleRow} />
          </>}
        </View>
      </KeyboardStickyView>
      <AgentBubble machineKey={machineKey} sessionId={sessionId} composerHeight={composerHeight} keyboardOffset={keyboardOffset} bubbleRow={bubbleRow} onAgents={openAgents} onObjectives={showObjectives} onPrompts={showPrompts} onPinned={showPinned} />
    </View>
  </Profiler></CommandKindsContext.Provider></ChatModelsContext.Provider></ChatContext.Provider></FileOpenProvider>;
}

const OPEN_MARK_FALLBACK_MS = 220;

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  screen: { flex: 1, backgroundColor: theme.bg },
  state: { flex: 1 },
  column: { flex: 1 },
  dock: { position: 'absolute', left: 0, right: 0, bottom: 0, zIndex: 10 },
  dockContent: { paddingHorizontal: 12, zIndex: 9 },
});
