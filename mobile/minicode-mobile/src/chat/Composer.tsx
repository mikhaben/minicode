import { useCallback, useContext, useEffect, useEffectEvent, useMemo, useRef, useState } from 'react';
import { AppState, StyleSheet, Text, View, type LayoutRectangle } from 'react-native';
import * as Haptics from 'expo-haptics';
import { useSharedValue, type SharedValue } from 'react-native-reanimated';
import { automationComposerText, automationOutgoingText, canSteer, canUseOperator, readableAutomationText, changedQueuedMessage, editHoldNotice, editHoldNow, followUpMethod, harnessSwitchLabel, isCompactCommand, isCompactingSession, mcpContextText, queuedFiles, SESSION_BUSY, sentPlace, sessionBadges, sessionDisplayTitle, queuedEditChanged, stopAllWork, steerQueues, taggedMcpServers, type AccessMode, type EditHold, type HarnessId, type SessionBadges } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { AgentModel, HostSession, SendingMessage } from '@minicode/protocol';
import { useComposerAnswer, useComposerInUse } from '@minicode/ui-native';
import { canQueueSend, queuedSendWaiting } from '@minicode/client';
import { useClient } from '../app/ClientContext';
import { machineStatus } from '../app/hostRuntime';
import { retained, type LoadState } from '../app/types';
import { draftKey, emptyDraft, firstMessageOf, operationKey, unresolved, type Operation, type ParamsOf } from '../data/commands';
import { jsonEqual } from '../data/storeKit';
import { useAgentMembers } from '../data/agents';
import { useConnection } from '../data/machines';
import { picksAppliedFallback, useHarnessAccess } from '../data/access';
import { useLastAccessPick, useLastUsedPick } from '../data/newChat';
import { useModelCatalog } from '../data/modelCatalog';
import { HARNESSES, failedFirstStart, harnessTitle, modelAuthRequired, resolveModelAvailability } from '@minicode/core';
import { StateView } from '../ui/StateView';
import { usePrefs } from '../data/prefs';
import { sessionState, useSessionSelector } from '../data/sessionStore';
import { modelKey } from '../features/sessionOptions';
import type { AccessSheetProps } from '../sheets/AccessSheet';
import type { ModelChoice } from '../sheets/ModelSheet';
import type { QueueMode } from '../sheets/QueuedMessageSheet';
import { font, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { ClearInput } from '../ui/KeyboardInput';
import { ChatModelsContext, useChat } from './chatContext';
import { ComposerMeta, META_ROW, type SessionConfig } from './ComposerMeta';
import { BADGE_ROOM, ComposerBadges } from './ComposerBadges';
import { OperationView, useQueuedSends } from './OperationView';
import { useSendWorking } from './sendWorking';
import { leadingSlash, SlashSuggestions } from './SlashSuggestions';
import { toast } from '../ui/Toast';
import { copyText } from './copy';
import { attachmentsLabel, QueueStrip, stopRequested, type PendingLine, type QueuedLine } from './QueueStrip';
import { activeRun, runningTurnHarness } from './requestState';
import { ComposerField, useDraftInsert } from './ComposerField';
import { AnswerField } from './AnswerField';
import { AttachmentRow, useRowEndFit } from './attachments/AttachmentRow';
import { ClearOverComposer } from './ClearOverComposer';
import { readyAttachments, sentUploads, useAttach, useUploads } from './attachments/useUploads';
import { heldMessages, heldPlace } from './turns';
import { askingHold, fileSource, keepQueuedVersion, patchQueuedEdit, queuedEditDraftKey, queuedEditOf, queuedEditResult, setQueuedEdit, trackHold, useQueuedEdit, type QueuedEdit, type QueuedEditResult } from './queuedEdits';
import { GONE_NOTICE, QueuedEditNotice } from './QueuedEditNotice';
import { FrostedPill } from '../ui/FrostedPill';
import type { SheetKind, SheetProps, SheetResult } from '../sheets/sheetContext';


/** `cwd` is the folder the session works in, its worktree's when it has one. */
/**
 * `queued` holds every queued message's id, `own` those the user sent: an agent's queued message is
 * not the user's to clear (D237). `agentMode` and `child` decide Operator.
 */
type Live = {
  /** `background`: the background work's titles and how many lead as the agent's own (backend D278). */
  ready: boolean; busy: boolean; compacting: boolean; background: string; runId?: string; turnHarness?: string; config?: SessionConfig; cwd?: string; settings: string; queued: string; own: string;
  /** The queued message the session shows as held, by this iPhone or another device. */
  held: string;
  title: string; agentMode?: string; child: boolean; ask?: boolean; objectives: number;
  /** "Switches to <harness> after this turn" while the running turn is on the harness the session left (D243). */
  switching: string;
  badges: SessionBadges;
};
/**
 * The edit sent as a new message (`queue.send:<session>:<queueId>`, keys starting with `prefix`)
 * that the machine took, under its command id, with where it waits: first when it is a Steer.
 */
function sentEdit(operations: ReadonlyMap<string, Operation>, prefix: string): { key: string; line: PendingLine } | undefined {
  for (const [key, operation] of operations) {
    if (!key.startsWith(prefix) || operation.kind !== 'accepted') continue;
    const { command } = operation;
    if (command.method !== 'sessions.send' && command.method !== 'sessions.queue' && command.method !== 'sessions.steer') continue;
    const { text, attachments } = command.params;
    return { key, line: { id: command.commandId, text: text.trim() || attachmentsLabel(attachments?.length ?? 0), first: command.method === 'sessions.steer' } };
  }
  return undefined;
}
/** Whether the session's queue or transcript holds `id`. */
const shows = (state: LoadState<HostSession>, id: string) => {
  const session = retained(state)?.session;
  return !!session?.queuedMessages?.some(item => item.id === id) || !!session?.blocks?.some(block => block.id === id);
};

/** The messages the machine holds for the session (D276), a refused one excepted. */
function heldOf(state: LoadState<HostSession>): SendingMessage[] {
  const value = retained(state);
  return value ? heldMessages(value.session) : [];
}
function liveOf(state: LoadState<HostSession>): Live {
  const value = retained(state);
  if (!value) return { ready: false, busy: false, compacting: false, background: '', settings: '', queued: '', own: '', held: '', title: '', child: false, switching: '', objectives: 0, badges: sessionBadges({}) };
  const { session } = value;
  const runId = activeRun(value) ?? value.runId ?? undefined;
  const busy = value.status === 'running' || !!session.busy;
  const turnHarness = runningTurnHarness(value) ?? session.harness;
  return {
    ready: state.kind === 'ready', busy, compacting: isCompactingSession(value), background: JSON.stringify([session.backgroundTasks ?? [], session.backgroundAgents ?? 0]), ...(runId ? { runId } : {}),
    config: { harness: session.harness, model: session.model, modelSettings: session.modelSettings, runtimeMode: session.runtimeMode },
    turnHarness,
    cwd: session.worktreeCwd ?? session.cwd,
    settings: JSON.stringify(session.modelSettings),
    queued: (session.queuedMessages ?? []).map(item => item.id).join('\n'),
    own: (session.queuedMessages ?? []).filter(item => !item.agentMessages?.length).map(item => item.id).join('\n'),
    held: session.editingQueuedMessageId ?? '',
    title: sessionDisplayTitle(session.title, session.harness as HarnessId), ...(value.agentMode ? { agentMode: value.agentMode } : {}), child: !canUseOperator(session),
    switching: harnessSwitchLabel(session.harness, turnHarness) ?? '',
    ask: !!session.inboxAsk,
    objectives: value.objectives?.length ?? 0,
    badges: sessionBadges(value),
  };
}
const NO_EXTRA: readonly string[] = [];
const sameLive = (a: Live, b: Live) => a.ready === b.ready && a.busy === b.busy && a.background === b.background && a.runId === b.runId && a.turnHarness === b.turnHarness && a.cwd === b.cwd && a.settings === b.settings && a.queued === b.queued && a.own === b.own && a.held === b.held
  && a.title === b.title && a.agentMode === b.agentMode && a.child === b.child && a.switching === b.switching && a.compacting === b.compacting
  && a.ask === b.ask && a.objectives === b.objectives
  && a.badges.more === b.badges.more && a.badges.shown.length === b.badges.shown.length
  && a.badges.shown.every((badge, index) => badge.key === b.badges.shown[index]?.key && badge.text === b.badges.shown[index]?.text)
  && a.config?.harness === b.config?.harness && a.config?.model === b.config?.model && a.config?.runtimeMode === b.config?.runtimeMode;
function differs(target: SessionConfig, current: SessionConfig) {
  return target.harness !== current.harness || target.model !== current.model || target.runtimeMode !== current.runtimeMode || JSON.stringify(target.modelSettings) !== JSON.stringify(current.modelSettings);
}

export type ComposerSheets = {
  model: (props: { selected: string; settings: Record<string, string>; boundHarness?: string; onChange: (choice: ModelChoice) => void }) => void;
  effort: (props: { model: AgentModel; settings: Record<string, string>; onChange: (settings: Record<string, string>) => void }) => void;
  access: (props: AccessSheetProps) => Promise<AccessMode | undefined>;
  /** The attach flow's sheets; resolves once the sheet has closed. */
  open: <K extends SheetKind>(kind: K, props: SheetProps<K>, stackBehavior?: 'push') => Promise<SheetResult<K> | undefined>;
  /** Attach › Objective: the objectives sheet, or a new objective while the session has none. */
  objective: () => void;
};

/**
 * The chat composer (mockup `composer`, app.js:373-393; D18): Send while idle, Stop while busy or
 * waiting on background work and empty, steer or queue while busy with text per this iPhone's follow-up choice (root D14), which
 * every send and queued message carries so the machine keeps it with the message. A model or effort
 * pick also becomes the session's machine's last used (root D13); the edited last turn
 * with `sessions.editLastTurn` (D19). A changed model or access applies with `sessions.configure`
 * before the next send. Return inserts a newline; only the button sends. Offline keeps the draft
 * and disables sending; while the machine reconnects within its grace the draft stays editable and
 * Send waits for the connection. The + button attaches files, a note or a command (D23); the message
 * carries the uploaded files and the note card, and waits while an upload has not completed.
 * Attach offers Operator to a session the user started: turning it on or off asks first, and
 * while it is on the field wears Operator's border and glyph (D237, D107). Each of the user's queued
 * messages has its line over the field (mockup `qlist`): Steer, and a tap for Steer, Edit, Remove and Clear
 * queue. Edit holds the message (`sessions.queue.hold`) and opens it whole: in the field while the
 * field holds nothing of the user's own, its files over it, Cancel edit in Clear's place and Save
 * in Send's, or else in its sheet (`QueuedEditSheet`), leaving the field and its draft alone
 * (owner, 2026-10-23). The edit stays (`queuedEdits`) until the machine confirmed what became of
 * it: a sheet swiped away, the chat closed or the app sent to the background saves it once its
 * files uploaded, a failed save keeps it with the error, and its line opens a sheet's edit again.
 * Edit on another line saves the open edit first. Every hold is checked against the message as the machine has it under the
 * hold; a change another device made meanwhile shows on the edit, and nothing saves over it until
 * the user keeps a version. A message sent into the running turn's queue (queued behind it, or a Steer that
 * waits for the harness, core `sentPlace`) shows as its line from the moment it is sent, never as
 * a bubble.
 */
export function Composer({ editing, listed = false, onEditDone, onAccepted, sheets, badgeRoom, bubbleRow }: {
  editing: boolean; listed?: boolean; onEditDone: () => void; onAccepted: () => void; sheets: ComposerSheets; badgeRoom?: SharedValue<number>; bubbleRow?: SharedValue<LayoutRectangle | null>;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const chat = useChat();
  const { machineKey, sessionId } = chat;
  const { client, snapshot } = useClient();
  const live = useSessionSelector(machineKey, sessionId, liveOf, sameLive);
  const badged = live.badges.shown.length > 0;
  useEffect(() => { badgeRoom?.set(badged ? BADGE_ROOM : 0); }, [badgeRoom, badged]);
  const connection = useConnection(machineKey);
  const online = connection?.status.kind === 'open';
  const modelRead = useModelCatalog(machineKey, chat.projectId, !!chat.projectId);
  const authHarness = useSessionSelector(machineKey, sessionId, state => {
    const session = retained(state)?.session;
    return session && modelAuthRequired(session.blocks ?? [], session.harness) ? session.harness : undefined;
  });
  const bound = live.config?.harness;
  const boundDecision = bound ? resolveModelAvailability({ ...modelRead.facts,
    selection: { kind: 'bound', harness: bound },
    authRequired: authHarness === bound && (!!modelRead.facts.catalog.errors[bound] || !modelRead.facts.catalog.models[bound]) ? [bound] : [],
    signIn: HARNESSES,
  }).selection : undefined;
  const modelFailure = boundDecision?.kind === 'blocked' ? boundDecision.failure : undefined;
  const firstRefusal = useSessionSelector(machineKey, sessionId, state => failedFirstStart(retained(state)?.session.blocks ?? []));
  const refreshAfterRefusal = useEffectEvent(() => modelRead.reload(HARNESSES.filter(id => id === bound)));
  useEffect(() => { if (firstRefusal) refreshAfterRefusal(); }, [firstRefusal]);
  const resyncing = useSessionSelector(machineKey, sessionId, state => state.kind === 'loading' ? listed : state.kind === 'error' && !!state.previous && !state.previous.archived && !!(state.resyncing || state.offline || state.savedAt !== undefined));
  const waitingAhead = queuedSendWaiting(useQueuedSends(machineKey, sessionId), { environmentId: machineKey, sessionId });
  const queueable = !!connection && canQueueSend(connection.status, resyncing || waitingAhead);
  const known = useSessionSelector(machineKey, sessionId, state => !!retained(state));
  const behavior = usePrefs().prefs.followUp;
  const catalog = useContext(ChatModelsContext);
  const key = draftKey(machineKey, { sessionId });
  const draft = snapshot.drafts.get(key) ?? emptyDraft;
  const answer = useComposerAnswer(key, binding => binding?.id);
  const [pending, setPending] = useState<SessionConfig | undefined>(() => draft.composer?.config);
  const [focused, setFocused] = useState(false);
  const sendKey = operationKey(machineKey, `send:${sessionId}`);
  const stopKey = operationKey(machineKey, `stop:${sessionId}`);
  const configureKey = operationKey(machineKey, `configure:${sessionId}`);
  // The context sheet's Compact goes under the same key, so the two never compact twice at once.
  const compactKey = operationKey(machineKey, `compact:${sessionId}`);
  const available = online && live.ready;
  const text = draft.text;
  const configSettled = !pending || (!!live.config && !differs(pending, live.config));
  const canQueueDraft = queueable && (known || resyncing) && !editing && configSettled;
  const queueReady = canQueueDraft && !isCompactCommand(text);
  const behindWaiting = waitingAhead && !isCompactCommand(text);
  const needsVerifiedLink = editing || !configSettled;
  const sendAvailable = !modelFailure && ((available && !behindWaiting && (!needsVerifiedLink || !connection?.checking)) || queueReady);
  const uploads = useUploads(key, machineKey);
  useComposerInUse(key, focused || !!text || uploads.items.length > 0 || !!draft.noteCard);
  const { onSelectionChange, insert } = useDraftInsert(key);
  const config = pending ?? live.config;
  const access = useHarnessAccess(machineKey, config?.harness, config?.runtimeMode ?? 'supervised');
  const modeKey = operationKey(machineKey, `agentMode:${sessionId}`);
  const offered = live.ready && !live.child;
  const operator = live.agentMode === 'operator';
  const setMode = useCallback((mode: 'operator' | 'orchestrate') => { void client.execute(modeKey, 'sessions.setAgentMode', { sessionId, mode }, { machine: machineKey }); }, [client, modeKey, sessionId, machineKey]);
  const { title } = live;
  // Operator as last asked for here, until the session's mode next changes; the field animates
  // that change only when it is the one asked for.
  const [asked, setAsked] = useState<boolean>();
  const [reached, setReached] = useState({ operator, asked: false });
  if (operator !== reached.operator) {
    setReached({ operator, asked: asked === operator });
    setAsked(undefined);
  }
  const toggleOperator = useCallback(async () => {
    if (!await sheets.open('operator-confirm', { title, machineName: chat.machineName, on: !operator })) return;
    setAsked(!operator);
    setMode(operator ? 'orchestrate' : 'operator');
  }, [operator, setMode, sheets, title, chat.machineName]);
  const onOperator = useCallback(() => { void toggleOperator(); }, [toggleOperator]);
  // MCP tools lists servers for the harness the next send goes to, which a picked model may change.
  const attach = useAttach({ draft: key, machineKey, catalog: { sessionId }, mcp: live.cwd && config ? { cwd: live.cwd, harness: config.harness } : undefined, uploads, open: sheets.open, insert,
    ...(offered ? { operator, onOperator } : {}), ...(!live.ask ? { objectives: live.objectives, onObjective: sheets.objective } : {}) });
  const sent = snapshot.operations.get(sendKey);
  // From the tap until the machine answers, the send is staged. The machine then holds each message
  // for its Undo window (D276); this phone offers Undo, latest first, only for its own, and its ring
  // runs on this phone's clock from the receipt. Another device's shows as sending and locks nothing.
  const inFlight = snapshot.dispatching.get(sendKey);
  const held = useSessionSelector(machineKey, sessionId, heldOf, jsonEqual);
  const holding = held.findLast(message => snapshot.holds.has(message.id));
  const ownHold = holding && snapshot.holds.get(holding.id);
  const deadlineAt = ownHold && ownHold.heldAt + ownHold.undoMs;
  const locked = !!holding;
  const queued = live.queued ? live.queued.split('\n') : [];
  const queuedEdit = useQueuedEdit(machineKey, sessionId);
  // The edit open in the field (`QueuedEdit.inField`) takes the field over from the draft, which stays as it is.
  const fieldEdit = queuedEdit?.inField ? queuedEdit : undefined;
  const editKey = queuedEditDraftKey(machineKey, sessionId, fieldEdit?.queueId ?? '');
  const editUploads = useUploads(editKey, machineKey);
  // A skill picked through Attach lands in the edit, as it does in the edit's sheet.
  const insertIntoEdit = useCallback((word: string) => {
    const edit = queuedEditOf(machineKey, sessionId);
    if (edit?.inField) patchQueuedEdit(machineKey, sessionId, edit.queueId, current =>
      ({ ...current, text: `${current.text}${current.text && !/\s$/.test(current.text) ? ' ' : ''}${word} ` }));
  }, [machineKey, sessionId]);
  const attachToEdit = useAttach({ draft: editKey, machineKey, catalog: { sessionId }, mcp: undefined, uploads: editUploads, open: sheets.open, insert: insertIntoEdit, queuedEdit: true });
  // Attach is open for the edit (its sheet, then the picker): a file it picks lands in the edit afterwards.
  const [attaching, setAttaching] = useState(false);
  const editGone = !!fieldEdit && live.ready && !queued.includes(fieldEdit.queueId);
  const editLocked = !!fieldEdit && (fieldEdit.saving || !!fieldEdit.unconfirmed);
  const editContent = !!fieldEdit && (!!fieldEdit.text.trim() || fieldEdit.kept.length > 0 || editUploads.items.length > 0);
  const editChanged = !!fieldEdit && (attaching || editUploads.items.length > 0
    || queuedEditChanged({ text: fieldEdit.original.text, files: fieldEdit.original.files.map(fileSource) }, { text: automationOutgoingText(fieldEdit.text, fieldEdit.automations ?? []), files: fieldEdit.kept.map(fileSource) }));
  const editAction = !fieldEdit ? undefined
    : fieldEdit.unconfirmed ? { label: 'Send again', icon: 'send' as const }
    : editGone ? { label: 'Send as new message', icon: 'send' as const }
    : editContent ? { label: 'Save', icon: 'tick' as const }
    : { label: 'Remove', icon: 'trash' as const, danger: true };
  const editNotice = fieldEdit && (editGone ? GONE_NOTICE : editHoldNotice(fieldEdit.hold));
  // The new message the field's edit went as, while its Undo window runs: Undo stands in Send's place.
  const editUndo = fieldEdit?.sending && holding?.id === fieldEdit.sending ? holding : undefined;
  useEffect(() => { client.setComposerState(key, { config: pending, editing }); }, [client, key, pending, editing]);
  const queueKey = (command: string, queueId: string) => operationKey(machineKey, `queue.${command}:${sessionId}:${queueId}`);
  // A sent message shows where it goes: its bubble (D109), or its line in the queue when it waits
  // behind the running turn or, a Steer, for the harness. The field reads empty meanwhile, while
  // the draft it came from is unchanged; the draft itself stays until the send is accepted.
  const harness = live.turnHarness;
  const steerable = !!harness && canSteer(harness);
  const switchingHarness = !!live.switching;
  const steerWaits = !!harness && (live.compacting || switchingHarness || steerQueues(harness));
  const travels = sent?.kind === 'pending' && (sent.command.method === 'sessions.send' || sent.command.method === 'sessions.queue'
    || (sent.command.method === 'sessions.steer' && steerWaits));
  const away = sent?.kind === 'pending' && (locked || travels || sent.command.method === 'sessions.steer') && sent.draft?.revision === draft.revision;
  const shownText = away ? '' : text;
  const shownItems = away ? [] : uploads.items;
  const shownNote = away ? undefined : draft.noteCard;
  const filled = !!shownText.trim() || shownItems.length > 0 || !!shownNote;
  const composerAt = useSharedValue<LayoutRectangle | null>(null);
  const clearFit = useRowEndFit(shownItems.length > 0 || !!shownNote);
  // A message sent from here works from the tap (`useSendWorking`), so Stop is there before the
  // daemon names the new run; pressed meanwhile, it waits for that run, as on the desktop.
  const starting = useSendWorking(machineKey, sessionId);
  // Idle with work running under it, Stop is Stop all (backend D283), confirmed first.
  const below = useAgentMembers(machineKey, sessionId, NO_EXTRA).agents;
  const stopWork = useMemo(() => {
    if (live.busy || !live.config) return undefined;
    const [backgroundTasks, backgroundAgents] = JSON.parse(live.background) as [string[], number];
    const work = stopAllWork({ harness: live.config.harness, backgroundTasks, backgroundAgents }, below);
    return work.agents.length + work.commands.length + work.kept.length ? work : undefined;
  }, [live.busy, live.config, live.background, below]);
  const working = live.busy || !!stopWork || (starting && !locked);
  const [stopHeld, setStopHeld] = useState(false);
  const mode = holding ? 'undo' : inFlight ? 'idle' : working && !filled ? 'stop' : filled ? 'send' : 'idle';
  const busyOperation = unresolved(snapshot.operations.get(sendKey)) || unresolved(snapshot.operations.get(configureKey));
  const stopDisabled = !available || locked || stopHeld || unresolved(snapshot.operations.get(stopKey));
  const disabled = mode === 'undo' ? !online : !(mode === 'stop' ? available : sendAvailable) || mode === 'idle' || (mode === 'stop' ? stopDisabled : busyOperation || uploads.pending);
  // The message on its way into the queue, under the id the machine's queue gives it (its command
  // id), first when it is a Steer that waits for the harness: staged while the turn runs, then while
  // it travels, held, and once taken until the machine's queue or transcript has it.
  const place = harness ? sentPlace({ busy: live.busy, behavior, harness, resendEdited: editing, compacting: live.compacting, switchingHarness }) : 'transcript';
  const traveling = sent?.kind === 'pending' || sent?.kind === 'accepted' ? sent.command : undefined;
  const intoQueue = traveling && (traveling.method === 'sessions.queue' || (traveling.method === 'sessions.steer' && steerWaits)
    || (traveling.method === 'sessions.send' && live.compacting)) ? traveling : undefined;
  const takenId = sent?.kind === 'accepted' ? intoQueue?.commandId : undefined;
  const takenShown = useSessionSelector(machineKey, sessionId, (state: LoadState<HostSession>) => !!takenId && shows(state, takenId));
  useEffect(() => { if (takenId && takenShown) client.forget(sendKey); }, [takenId, takenShown, client, sendKey]);
  const queuing = sent?.kind === 'pending' || (takenId && !takenShown) ? intoQueue : undefined;
  const pendingLine: PendingLine | undefined = inFlight && place !== 'transcript'
    ? { id: inFlight.commandId, text: readableAutomationText(inFlight.message.text).trim() || attachmentsLabel(inFlight.message.attachments?.length ?? 0), first: place === 'queueFirst' }
    : queuing && !queued.includes(queuing.commandId) && !held.some(message => message.id === queuing.commandId)
      ? { id: queuing.commandId, text: readableAutomationText(queuing.params.text).trim() || attachmentsLabel(queuing.params.attachments?.length ?? 0), first: queuing.method === 'sessions.steer' }
      : undefined;
  // A held message the machine will queue shows as that queue line, where the machine puts it.
  const heldLines = harness ? held.flatMap((message): PendingLine[] => {
    const at = heldPlace(message, live.busy, harness, live.compacting, switchingHarness);
    return at === 'transcript' || message.id === pendingLine?.id ? [] : [{ id: message.id, text: readableAutomationText(message.text).trim() || attachmentsLabel(message.attachments?.length ?? 0), first: at === 'queueFirst' }];
  }) : [];
  // An edit sent as a new message stands as its queued line, under its command id, until the
  // machine's queue or transcript has it; the edit itself ends once the machine's hold on it does.
  const editSent = sentEdit(snapshot.operations, queueKey('send', ''));
  const editSentId = editSent?.line.id;
  const editSentShown = useSessionSelector(machineKey, sessionId, useCallback((state: LoadState<HostSession>) => !!editSentId && shows(state, editSentId), [editSentId]));
  const editSentKey = editSent?.key;
  useEffect(() => { if (editSentKey && editSentShown) client.forget(editSentKey); }, [editSentKey, editSentShown, client]);
  const placeholder = !online && !queueable ? 'Offline. Your draft stays here.' : live.busy ? steerable && behavior === 'steer' && !live.compacting ? 'Steer the running turn' : 'Queue a message' : 'Ask, build, / for commands';
  const options = { machine: machineKey };
  // Every path that delivers the edit (Send, Retry here, Retry in the machine's unsent commands) ends edit mode.
  useEffect(() => { if (sent?.kind === 'accepted' && sent.method === 'sessions.editLastTurn') onEditDone(); }, [sent, onEditDone]);

  const stopAttempt = useRef(0);
  async function stop() {
    if (stopDisabled) return;
    stopAttempt.current++;
    if (stopWork) {
      if (await sheets.open('stop-all', { work: stopWork })) void client.execute(stopKey, 'sessions.cancel', { sessionId, agents: true }, options);
    } else if (live.busy && live.runId) void client.execute(stopKey, 'sessions.cancel', { sessionId, runId: live.runId }, options);
    else setStopHeld(true);
  }
  // A held Stop becomes the new run's cancel once that run has an id, and lapses when the send
  // started no turn.
  const [cancelRun, setCancelRun] = useState<string>();
  if (stopHeld && live.busy && live.runId) { setStopHeld(false); setCancelRun(live.runId); }
  else if (stopHeld && !starting && !live.busy) setStopHeld(false);
  useEffect(() => {
    if (cancelRun) void client.execute(stopKey, 'sessions.cancel', { sessionId, runId: cancelRun }, { machine: machineKey });
  }, [cancelRun, client, stopKey, sessionId, machineKey]);
  /** Takes back a held message; the first message of the session its create made goes back to the new-session page. */
  function undo(message: SendingMessage) {
    const value = retained(sessionState(machineKey, sessionId));
    // A queued edit sent as new keeps its own copy, which Undo gives back to the edit.
    const fallback = queuedEditOf(machineKey, sessionId)?.sending === message.id ? undefined : { text: message.text, attachments: sentUploads(message.attachments ?? []) };
    void client.undoSending(machineKey, sessionId, message.id, fallback, value && firstMessageOf(value, message), true);
  }
  function submit(expectedAction?: string) {
    if (expectedAction !== undefined) {
      if (expectedAction.startsWith('undo:')) {
        const targetId = expectedAction.slice(5);
        if (!holding || holding.id !== targetId) return;
        undo(holding);
        return;
      }
      if (expectedAction === 'send' && holding) return;
    }
    if (holding && mode === 'undo') { undo(holding); return; }
    if (inFlight) return;
    const submitted = client.getSnapshot().drafts.get(key) ?? emptyDraft;
    const draftRevision = submitted.revision;
    const samePending = sent?.kind === 'pending' && (locked || travels || sent.command.method === 'sessions.steer') && sent.draft?.revision === draftRevision;
    const submittedText = samePending ? '' : submitted.text.trim();
    const attachments = samePending ? [] : readyAttachments(submitted.attachments);
    const hasFreshDraft = !samePending && submitted.attachments.length === attachments.length && (!!submittedText || attachments.length > 0 || !!submitted.noteCard);
    if (mode === 'stop' && !hasFreshDraft) {
      stop();
      return;
    }
    if ((mode !== 'send' && !(hasFreshDraft && sendAvailable && !busyOperation && !uploads.pending)) || modelFailure) return;
    if (submitted.attachments.length !== attachments.length || (!submittedText && !attachments.length && !submitted.noteCard)) return;
    const compact = isCompactCommand(submitted.text);
    // `/compact` alone compacts, as the desktop's composer does; the daemon marks only that a compaction.
    if (!editing && compact && !attachments.length && !submitted.noteCard) {
      void client.execute(compactKey, 'sessions.compact', { sessionId }, options).then(receipt => {
        if (receipt && client.getSnapshot().drafts.get(key)?.revision === draftRevision) client.edit(key, '');
        const answer = client.getSnapshot().operations.get(compactKey);
        // The context sheet's Retry keeps an unconfirmed one; a refusal has nothing left to do.
        if (answer?.kind === 'refused' || answer?.kind === 'uncertain') toast({ text: answer.message ?? 'Compaction not confirmed' });
        if (answer?.kind === 'refused') client.forget(compactKey);
      });
      return;
    }
    const params = {
      sessionId, text: mcpContextText(taggedMcpServers(submittedText, submitted.mcpTags ?? []), automationOutgoingText(submittedText, submitted.automations ?? [])), ...(attachments.length ? { attachments } : {}), ...(submitted.noteCard ? { presentation: { noteCard: submitted.noteCard } } : {}),
    };
    const waitForMachine = client.queuedSends?.holds({ environmentId: machineKey, sessionId });
    if (waitForMachine && needsVerifiedLink) {
      toast({ text: 'Waiting for the machine. Your draft is saved.' });
      return;
    }
    if (!available || (waitingAhead && !compact) || waitForMachine) {
      if (!(canQueueDraft && !compact) && !(available && !editing && configSettled)) return;
      const queued = client.queueSend(key, { environmentId: machineKey, sessionId, behavior, resyncing, observed: retained(sessionState(machineKey, sessionId)), params: method => ({ ...params, ...(method === 'sessions.steer' ? {} : { followUp: behavior }) }) }, draftRevision);
      if (queued) void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      return;
    }
    const staged = client.stageSend(sendKey, {
      machine: machineKey, draftKey: key, draft: { ...submitted, composer: { config: pending, editing } }, message: params,
      dispatch: async (commandId, signal) => {
        const current = liveOf(sessionState(machineKey, sessionId));
        const value = retained(sessionState(machineKey, sessionId));
        if (!current.ready || value?.archived) return;
        const method = followUpMethod({ busy: current.busy, behavior, harness: current.turnHarness, resendEdited: editing });
        if (pending && current.config && differs(pending, current.config)) {
          const configured = await client.execute(configureKey, 'sessions.configure', { sessionId, harness: pending.harness, model: pending.model, modelSettings: pending.modelSettings, runtimeMode: pending.runtimeMode as AccessMode }, { ...options, signal });
          if (!configured) return;
        }
        setPending(undefined);
        const receipt = await client.execute(sendKey, method, { ...params, ...(method === 'sessions.send' || method === 'sessions.queue' ? { followUp: behavior } : {}) }, { ...options, draftRevision, commandId, signal });
        if (receipt) onAccepted();
      },
    });
    if (staged) void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
  }
  // Typing the text away and the Clear pill clear the draft the same way; attachments stay.
  const changeText = (value: string) => {
    client.edit(key, value);
    if (!value && editing) onEditDone();
  };
  const remember = useLastUsedPick(machineKey);
  const rememberAccess = useLastAccessPick(machineKey);
  const onModelChange = useCallback((choice: ModelChoice) => {
    setPending(current => ({
      harness: choice.model.harness, model: choice.model.id, modelSettings: choice.modelSettings, runtimeMode: (current ?? live.config)?.runtimeMode ?? 'supervised',
    }));
    remember({ harness: choice.model.harness, model: choice.model.id, modelSettings: choice.modelSettings });
  }, [live.config, remember]);
  function chooseModel() {
    if (config) sheets.model({ selected: modelKey({ harness: config.harness, id: config.model }), boundHarness: bound, settings: config.modelSettings, onChange: onModelChange });
  }
  function chooseEffort() {
    const model = config && catalog?.models[config.harness]?.find(item => item.id === config.model);
    if (!config || !model) return;
    sheets.effort({ model, settings: config.modelSettings, onChange: modelSettings => {
      setPending(current => ({ ...(current ?? config), modelSettings }));
      remember({ harness: config.harness, model: config.model, modelSettings });
    } });
  }
  async function chooseAccess() {
    if (!config) return;
    const picked = await sheets.access({ selected: access.shown, modes: access.choices });
    if (!picked || picksAppliedFallback(picked, config.runtimeMode, access)) return;
    setPending(current => ({ ...(current ?? config), runtimeMode: picked }));
    rememberAccess(picked);
  }
  const own = live.own ? live.own.split('\n') : [];
  // The machine keeps one hold per session, owned by the client that took it, and refuses a
  // release of any other message, so a session's queued-message commands reach it in the order
  // they were made.
  const order = useRef<Promise<unknown>>(Promise.resolve());
  function inOrder<T>(run: () => Promise<T>): Promise<T> {
    const next = order.current.then(run, run);
    order.current = next.then(() => undefined, () => undefined);
    return next;
  }
  /** Answers the machine's receipt, or undefined once it refused. */
  function queueCommand<M extends 'sessions.queue.remove' | 'sessions.queue.hold' | 'sessions.queue.release' | 'sessions.queue.update' | 'sessions.queue.forceSteer' | 'sessions.queue.move'>(method: M, params: ParamsOf<M> & { queueId: string }, valid?: () => boolean) {
    return inOrder(async () => {
      if (valid && !valid()) return undefined;
      return client.execute(queueKey(method.slice('sessions.queue.'.length), params.queueId), method, params, options);
    });
  }
  function clearQueue() {
    for (const queueId of own) void queueCommand('sessions.queue.remove', { sessionId, queueId });
  }
  function steerQueued(line: QueuedLine) {
    void client.execute(queueKey('steer', line.id), 'sessions.queue.steer', { sessionId, queueId: line.id }, options);
  }

  // A discarded message whose delivery was uncertain comes back: to the field while it holds nothing,
  // else its text to the clipboard first, and it stays queued when the copy fails. Files the draft
  // can't take back (one without a blob, and every file while the draft holds something) are
  // dropped, which `discardLabel` says before the tap.
  const draftEmpty = !fieldEdit && !text && !uploads.items.length && !draft.noteCard;
  const queuedOf = (queueId: string) => retained(sessionState(machineKey, sessionId))?.session.queuedMessages?.find(item => item.id === queueId);
  function discardUncertain(line: QueuedLine) {
    const message = queuedOf(line.id);
    const remove = () => { void queueCommand('sessions.queue.remove', { sessionId, queueId: line.id }); };
    if (!message) return remove();
    if (draftEmpty) { client.recall(key, message.text, sentUploads(message.attachments ?? [])); return remove(); }
    if (!message.text.trim()) return remove();
    void copyText(message.text).then(done => { if (done) remove(); });
  }
  function discardLabel(line: QueuedLine) {
    const message = queuedOf(line.id);
    const files = message?.attachments ?? [];
    const dropped = draftEmpty ? files.length - sentUploads(files).length : files.length;
    if (!dropped) return draftEmpty ? 'Discard' : 'Copy and discard';
    const label = attachmentsLabel(dropped);
    return draftEmpty ? `Discard, drop ${label}` : message?.text.trim() ? `Copy text, drop ${label}` : `Discard ${label}`;
  }
  const stillQueued = (queueId: string) => !!retained(sessionState(machineKey, sessionId))?.session.queuedMessages?.some(item => item.id === queueId);
  const uploadsOf = (queueId: string) => client.getSnapshot().drafts.get(queuedEditDraftKey(machineKey, sessionId, queueId))?.attachments ?? [];
  /**
   * The edit as its sheet would decide it now, or undefined while its files still upload, while it
   * waits for the user to pick a version, or once it went out unconfirmed.
   */
  const resultOf = (edit: QueuedEdit): QueuedEditResult | undefined => {
    const uploads = uploadsOf(edit.queueId);
    return edit.conflict || edit.unconfirmed || uploads.some(item => item.state !== 'ready') ? undefined : queuedEditResult(edit, uploads, !stillQueued(edit.queueId));
  };
  /** Takes the files uploaded for an edit of `queueId` off its draft, a late one an ended edit left included. */
  function dropUploads(queueId: string) {
    const key = queuedEditDraftKey(machineKey, sessionId, queueId);
    for (const item of client.getSnapshot().drafts.get(key)?.attachments ?? []) client.removeUpload(key, item.id);
  }
  /** The edit is done with: its own draft, the files it uploaded and its update's or removal's answer go. */
  function endEdit(queueId: string) {
    dropUploads(queueId);
    for (const command of ['update', 'remove']) client.forget(queueKey(command, queueId));
    if (queuedEditOf(machineKey, sessionId)?.queueId === queueId) setQueuedEdit(machineKey, sessionId, undefined);
  }
  /**
   * Asks the machine to hold `queueId` on connection `connection` and answers what that does to
   * the edit: held on that connection, or not held. The hold only keeps the queue from sending the
   * message while it is edited; whether the edit is still current is the machine's check on the
   * save (backend D275). An ask an earlier answer left uncertain is made anew, since holding again
   * changes nothing. Another device's hold refuses it `queue_held`. One refused `session_busy`
   * answers nothing: the machine is already sending the message, so there is no edit left to make,
   * and its refusal stays for the strip to show the line on its way.
   */
  async function holdAnswer(queueId: string, connection: unknown): Promise<((edit: QueuedEdit) => QueuedEdit) | undefined> {
    const key = queueKey('hold', queueId);
    const receipt = await inOrder(() => { client.abandon(key); return client.execute(key, 'sessions.queue.hold', { sessionId, queueId }, options); });
    const operation = client.getSnapshot().operations.get(key);
    if (operation?.kind === 'refused' && operation.reason === SESSION_BUSY) return undefined;
    const elsewhere = operation?.kind === 'refused' && operation.reason === 'queue_held';
    // The edit's tag and notice say what became of the hold.
    client.forget(key);
    return edit => ({ ...edit, hold: receipt ? { kind: 'held', connection, seen: false } : { kind: 'unheld', elsewhere } });
  }
  /** Asks for the hold and answers it as it stands meanwhile; the answer lands on the edit asked on the same connection only. */
  function askHold(queueId: string): EditHold {
    const connection = machineStatus(machineKey);
    trackHold(machineKey, sessionId, queueId, holdAnswer(queueId, connection).then(apply => {
      const edit = queuedEditOf(machineKey, sessionId);
      if (edit?.queueId !== queueId || edit.hold.kind !== 'asking' || edit.hold.connection !== connection) return;
      if (apply) setQueuedEdit(machineKey, sessionId, apply(edit));
      else endEdit(queueId);
    }));
    return { kind: 'asking', connection };
  }
  /**
   * How far this same update or removal already went: `accepted`, or `uncertain` when it went
   * without an answer. Either way it stands or goes again under its own command, with no hold
   * asked first: the machine answers a command it took with its receipt whatever the queue holds
   * now, while a hold fails once the message left the queue.
   */
  function sentAlready(method: 'sessions.queue.update' | 'sessions.queue.remove', params: { queueId: string }): 'accepted' | 'uncertain' | undefined {
    const earlier = client.getSnapshot().operations.get(queueKey(method.slice('sessions.queue.'.length), params.queueId));
    return (earlier?.kind === 'accepted' || earlier?.kind === 'uncertain') && JSON.stringify(earlier.command.params) === JSON.stringify(params) ? earlier.kind : undefined;
  }
  /**
   * A queued message's update or removal: the same one already taken stands, the one an uncertain
   * answer left goes again under its own command, and only then a changed one. Answers whether
   * the machine took it, and why not.
   */
  async function change<M extends 'sessions.queue.update' | 'sessions.queue.remove'>(method: M, params: ParamsOf<M> & { queueId: string }): Promise<string | undefined> {
    const key = queueKey(method.slice('sessions.queue.'.length), params.queueId);
    const earlier = client.getSnapshot().operations.get(key);
    if (earlier?.kind === 'pending') return 'The last save is still on its way.';
    const same = sentAlready(method, params);
    if (same === 'accepted') return undefined;
    if (earlier?.kind === 'uncertain') {
      if (!await inOrder(() => client.retry(key))) return refused(key, params.queueId);
      if (same) return undefined;
    }
    return await queueCommand(method, params) ? undefined : refused(key, params.queueId);
  }
  /**
   * Why the machine didn't take a save or removal. One it refused because another device changed
   * the message since the edit began shows that version as the edit's `conflict` (backend D275).
   */
  function refused(key: string, queueId: string): string {
    const operation = client.getSnapshot().operations.get(key);
    const newer = changedQueuedMessage(operation?.kind === 'refused' ? operation : undefined);
    if (!newer) return refusalOf(key);
    patchQueuedEdit(machineKey, sessionId, queueId, edit => ({ ...edit, conflict: { text: newer.text, files: newer.attachments ?? [] } }));
    return 'Changed on another device: keep the newer version or your edit.';
  }
  const refusalOf = (key: string) => {
    const operation = client.getSnapshot().operations.get(key);
    if (operation?.kind === 'uncertain') return 'The machine didn’t confirm this save. Save again to repeat it.';
    if (operation?.kind === 'refused' && operation.reason === 'queue_held') return 'Another device is editing this message.';
    return operation?.kind === 'refused' ? operation.message : 'The machine didn’t take this save.';
  };
  /**
   * Gives back the hold this device has, as a new command every time: the machine releases
   * whatever the device holds then (backend `queue::release`). Answers why not when the machine
   * didn't take it, since the queue still waits for the message. One refused because the device
   * holds nothing (another device holds the session's message, or the hold names another one)
   * gives nothing back and so ends the edit; its refusal stays on the strip while the message is queued.
   */
  async function release(queueId: string, again: 'Save' | 'Cancel'): Promise<string | undefined> {
    const key = queueKey('release', queueId);
    if (await inOrder(() => { client.abandon(key); return client.execute(key, 'sessions.queue.release', { sessionId, queueId }, options); })) return undefined;
    const operation = client.getSnapshot().operations.get(key);
    if (operation?.kind === 'refused' && (operation.reason === 'queue_held' || operation.reason === 'hold_mismatch')) return undefined;
    const reason = operation && operation.kind !== 'accepted' && operation.message ? operation.message.replace(/\.$/, '') : 'the machine didn’t answer';
    return `The message is still held: ${reason}. ${again} again to give it back.`;
  }
  /**
   * A save or removal goes out under a hold on the connection it goes out on: it waits for a hold
   * being asked for, asks again for one it lacks or that ended with an earlier connection, and
   * answers why it stops there.
   */
  async function heldForSave(queueId: string): Promise<string | undefined> {
    await askingHold(machineKey, sessionId, queueId);
    let edit = queuedEditOf(machineKey, sessionId);
    if (!edit || edit.queueId !== queueId) return undefined;
    const connection = machineStatus(machineKey);
    if (edit.hold.kind !== 'held' || edit.hold.connection !== connection) {
      const apply = await holdAnswer(queueId, connection);
      if (!apply) { endEdit(queueId); return 'The machine is already sending this message.'; }
      edit = apply(edit);
      const { hold } = edit;
      patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, hold }));
    }
    if (edit.hold.kind === 'unheld') return edit.hold.elsewhere ? 'Another device is editing this message.' : 'The machine didn’t hold this message, so it wasn’t saved.';
    return undefined;
  }
  /**
   * Puts what the edit decided back on the machine and answers whether it went through: the edit
   * ends once the machine confirmed it, and stays with the reason otherwise. A save or removal
   * names the message the edit started from (`original`), so the machine refuses it once another
   * device changed that message. A save releases the message only after the machine took it, and
   * Cancel gives back the hold it has; a release the machine didn't take keeps the edit, since the
   * queue still waits for the message. The same save or removal again, after one that went
   * (`sentAlready`), stands or goes again under its own command before any new hold, and a new
   * release follows, which also gives back a hold taken since.
   */
  async function settleEdit(queueId: string, result: QueuedEditResult): Promise<boolean> {
    const edit = queuedEditOf(machineKey, sessionId);
    if (edit?.queueId !== queueId || edit.saving || (edit.conflict && result.action !== 'cancel')) return false;
    patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, saving: true, error: undefined }));
    const expected = { text: edit.original.text, ...(edit.original.files.length ? { attachments: [...edit.original.files] } : {}) };
    let error: string | undefined;
    if (result.action === 'send') error = await sendEdit(queueId, result);
    else if (result.action === 'remove') {
      const params = { sessionId, queueId, expected };
      error = (sentAlready('sessions.queue.remove', params) ? undefined : await heldForSave(queueId)) ?? await change('sessions.queue.remove', params);
    } else if (result.action === 'save') {
      const params = { sessionId, queueId, text: result.text, ...(result.attachments ? { attachments: result.attachments } : {}), expected };
      const sent = sentAlready('sessions.queue.update', params);
      error = (sent ? undefined : await heldForSave(queueId)) ?? await change('sessions.queue.update', params);
      if (!error) error = await release(queueId, 'Save');
    } else {
      // A hold still being asked for may answer that the machine is already sending the message, which ends the edit.
      await askingHold(machineKey, sessionId, queueId);
      const now = queuedEditOf(machineKey, sessionId);
      if (now?.queueId !== queueId) return true;
      if (stillQueued(queueId) && now.hold.kind !== 'unheld') error = await release(queueId, 'Cancel');
    }
    const sending = result.action === 'send' && error === undefined ? heldSend(queueId) : undefined;
    if (sending) patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, sending }));
    else if (error === undefined) endEdit(queueId);
    else {
      const unconfirmed = result.action === 'send' && client.getSnapshot().operations.get(queueKey('send', queueId))?.kind === 'uncertain';
      patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, saving: false, error, unconfirmed }));
    }
    return error === undefined;
  }
  /**
   * An edit whose message left the queue goes as a new message, as the composer's own would; the
   * draft stays. One the machine didn't confirm goes again only as the same command.
   */
  async function sendEdit(queueId: string, result: Extract<QueuedEditResult, { action: 'send' }>): Promise<string | undefined> {
    const key = queueKey('send', queueId);
    const earlier = client.getSnapshot().operations.get(key);
    if (earlier?.kind === 'pending') return 'The message is still on its way.';
    let accepted: boolean;
    if (earlier?.kind === 'uncertain') accepted = !!await client.retry(key);
    else {
      const current = liveOf(sessionState(machineKey, sessionId));
      const method = followUpMethod({ busy: current.busy, behavior, harness: current.turnHarness });
      const params = { sessionId, text: result.text, ...(result.attachments.length ? { attachments: result.attachments } : {}) };
      accepted = !!await client.execute(key, method, { ...params, ...(method === 'sessions.send' || method === 'sessions.queue' ? { followUp: behavior } : {}) }, { ...options, preserveDraft: true });
    }
    const operation = client.getSnapshot().operations.get(key);
    if (accepted) { onAccepted(); return undefined; }
    if (operation?.kind === 'uncertain') return 'The machine didn’t confirm this message. Send it again to repeat it.';
    return operation?.kind === 'refused' ? operation.message : 'The message wasn’t sent; your edit is still here.';
  }
  /** The command of the new message an edit of `queueId` went as, while the machine holds it for its Undo window. */
  function heldSend(queueId: string): string | undefined {
    const operation = client.getSnapshot().operations.get(queueKey('send', queueId));
    const commandId = operation?.kind === 'accepted' ? operation.command.commandId : undefined;
    return commandId && client.getSnapshot().holds.has(commandId) ? commandId : undefined;
  }
  // Once the machine's hold on the new message ends, the edit ends, unless Undo took the message
  // back, which forgets its send and gives the edit back as it was.
  useEffect(() => {
    if (!queuedEdit?.sending || snapshot.holds.has(queuedEdit.sending)) return;
    const { queueId } = queuedEdit;
    if (snapshot.operations.has(queueKey('send', queueId))) endEdit(queueId);
    else patchQueuedEdit(machineKey, sessionId, queueId, current => ({ ...current, saving: false, sending: undefined }));
  });
  /**
   * Opens the session's edit in its sheet, unless the field shows it. Closed without a decision,
   * the edit goes back as Save would take it once its files uploaded; until then, or when its
   * message left the queue, it stays for its line to open again.
   */
  const sheetOpen = useRef(false);
  async function openEdit() {
    const edit = queuedEditOf(machineKey, sessionId);
    if (!edit || sheetOpen.current || edit.inField) return;
    sheetOpen.current = true;
    const decided = await sheets.open('queued-edit', { machineKey, sessionId, queueId: edit.queueId, decide: result => settleEdit(edit.queueId, result),
      openAttachment: (kind, props) => sheets.open(kind, props, 'push') });
    sheetOpen.current = false;
    const left = queuedEditOf(machineKey, sessionId);
    if (decided || left?.queueId !== edit.queueId || left.saving || !stillQueued(edit.queueId)) return;
    const result = resultOf(left);
    if (result) void settleEdit(edit.queueId, result);
  }
  /**
   * Edits `line`'s message: in the field while it holds nothing of the user's own, else in its
   * sheet. An edit already open is saved first; while it can't be, it opens again instead.
   */
  async function startEdit(line: QueuedLine) {
    const inField = !answer && !text.trim() && uploads.items.length === 0 && !draft.noteCard && !editing && !locked;
    const open = queuedEditOf(machineKey, sessionId);
    if (open && open.queueId !== line.id) {
      const result = !open.saving && stillQueued(open.queueId) ? resultOf(open) : undefined;
      if (!result || !await settleEdit(open.queueId, result)) { void openEdit(); return; }
    }
    if (queuedEditOf(machineKey, sessionId)?.queueId !== line.id) {
      const message = retained(sessionState(machineKey, sessionId))?.session.queuedMessages?.find(item => item.id === line.id);
      if (!message) return;
      const files = message.attachments ?? [];
      // A file an ended edit picked lands in the draft after it ended; it is none of this edit's.
      dropUploads(line.id);
      setQueuedEdit(machineKey, sessionId, { queueId: line.id, inField, original: { text: message.text, files }, ...automationComposerText(message.text), kept: files, saving: false, hold: askHold(line.id) });
    }
    void openEdit();
  }
  /** Save, Remove, Send as new message or Send again for the edit in the field, as its sheet's primary button. */
  function decideFieldEdit() {
    const edit = queuedEditOf(machineKey, sessionId);
    if (!edit?.inField || edit.saving) return;
    void settleEdit(edit.queueId, queuedEditResult(edit, editUploads.items, !stillQueued(edit.queueId)));
  }
  function cancelFieldEdit() {
    const edit = queuedEditOf(machineKey, sessionId);
    if (edit?.inField && !edit.saving) void settleEdit(edit.queueId, { action: 'cancel' });
  }
  function attachFieldEdit() {
    setAttaching(true);
    void attachToEdit().finally(() => setAttaching(false));
  }
  // After a `conflict`, the newer version replaces the edit, the files added to it included; or the edit is kept, to save over it.
  function keepFieldVersion(newer: boolean) {
    if (!fieldEdit?.conflict || fieldEdit.saving) return;
    if (newer) for (const item of editUploads.items) editUploads.remove(item.id);
    keepQueuedVersion(machineKey, sessionId, fieldEdit.queueId, newer);
  }
  /**
   * The field's edit goes back as Save would take it, as a swiped sheet's does, when the chat
   * closes or the app goes to the background before the dropped connection ends the hold; it
   * stays while a file still uploads or is being picked, or its message left the queue.
   */
  const leaveFieldEdit = useEffectEvent(() => {
    const edit = queuedEditOf(machineKey, sessionId);
    if (!edit?.inField || edit.saving || attaching || !stillQueued(edit.queueId)) return;
    const result = resultOf(edit);
    if (result) void settleEdit(edit.queueId, result);
  });
  useEffect(() => {
    const subscription = AppState.addEventListener('change', next => { if (next === 'background') leaveFieldEdit(); });
    return () => { subscription.remove(); leaveFieldEdit(); };
  }, []);
  // Edit on the last turn fills the draft, so the field's edit goes back as leaving would take it
  // and moves to its line, whose tap opens its sheet while it is still open.
  const yieldFieldEdit = useEffectEvent(() => {
    const edit = queuedEditOf(machineKey, sessionId);
    if (!edit?.inField) return;
    leaveFieldEdit();
    patchQueuedEdit(machineKey, sessionId, edit.queueId, current => ({ ...current, inField: false }));
  });
  useEffect(() => { if (editing) yieldFieldEdit(); }, [editing]);
  // An untouched edit whose message left the queue has nothing left to decide.
  useEffect(() => { if (fieldEdit && editGone && !editChanged && !fieldEdit.saving) cancelFieldEdit(); });
  async function openQueued(line: QueuedLine, mode: QueueMode, clearable: boolean, moveBefore?: string) {
    const before = retained(sessionState(machineKey, sessionId));
    if (!before) return;
    const stops = stopAttempt.current;
    const action = await sheets.open('queued-message', { machineKey, text: line.text, mode, clearable, movable: !!moveBefore,
      ...(mode === 'discard' ? { discardLabel: discardLabel(line) } : {}) });
    if (!action) return;
    const valid = () => {
      const state = sessionState(machineKey, sessionId);
      const current = retained(state);
      const interrupted = (action === 'force' || action === 'steer') &&
        (stopAttempt.current !== stops || unresolved(client.getSnapshot().operations.get(stopKey)) || stopRequested(state));
      if (!interrupted && current && current.runId === before.runId && current.status === before.status && current.session.busy === before.session.busy
        && current.session.editingQueuedMessageId === before.session.editingQueuedMessageId
        && isCompactingSession(current) === isCompactingSession(before)
        && current.session.queueStatus === before.session.queueStatus
        && jsonEqual(current.session.queuedMessages, before.session.queuedMessages)
        && jsonEqual(current.session.uncertainQueueIds, before.session.uncertainQueueIds)) return true;
      toast({ text: 'The queue changed. Check the message again.' });
      return false;
    };
    if (action === 'force' && (mode === 'force' || mode === 'stop')) return void queueCommand('sessions.queue.forceSteer', { sessionId, queueId: line.id }, valid);
    if (action === 'move' && moveBefore) return void queueCommand('sessions.queue.move', { sessionId, queueId: line.id, beforeQueueId: moveBefore }, valid);
    if (!valid()) return;
    if (action === 'discard' && ((client.getSnapshot().drafts.get(key) ?? emptyDraft).revision !== draft.revision || queuedEditOf(machineKey, sessionId) !== queuedEdit)) {
      toast({ text: 'Your draft changed. Reopen the message to discard it.' });
      return;
    }
    if (action === 'steer' && mode === 'steer') steerQueued(line);
    else if (action === 'discard' && mode === 'discard') discardUncertain(line);
    else if (action === 'edit') void startEdit(line);
    else if (action === 'remove') void queueCommand('sessions.queue.remove', { sessionId, queueId: line.id });
    else if (action === 'clear' && clearable) clearQueue();
  }
  // The hold as the machine shows it now: a hold ends with the connection that took it, and once
  // the session stops showing it (backend D274). A save under way decides for itself.
  const status = connection?.status;
  useEffect(() => {
    if (!queuedEdit || queuedEdit.saving) return;
    const hold = editHoldNow(queuedEdit.hold, queuedEdit.queueId, { connection: machineStatus(machineKey), editingId: live.held || undefined });
    if (hold !== queuedEdit.hold) patchQueuedEdit(machineKey, sessionId, queuedEdit.queueId, edit => ({ ...edit, hold }));
  }, [queuedEdit, status, live.held, machineKey, sessionId]);
  // An edit that lost its hold asks again once the machine is back and still queues its message,
  // once per connection and per change of who holds it; another device's hold waits for its release.
  const reasked = useRef<{ connection: unknown; held: string } | undefined>(undefined);
  useEffect(() => {
    if (!queuedEdit || queuedEdit.saving || queuedEdit.hold.kind !== 'unheld' || status?.kind !== 'open') return;
    if (queuedEdit.hold.elsewhere && live.held) return;
    if (!queued.includes(queuedEdit.queueId)) return;
    if (reasked.current?.connection === status && reasked.current.held === live.held) return;
    reasked.current = { connection: status, held: live.held };
    patchQueuedEdit(machineKey, sessionId, queuedEdit.queueId, edit => ({ ...edit, hold: askHold(edit.queueId) }));
  });
  // Over the field, nothing is said twice: the conflict's own row stands for its error, and a
  // refusal the strip shows is not repeated.
  const editError = fieldEdit?.error && !fieldEdit.conflict && !['update', 'remove', 'release'].some(command => {
    const operation = snapshot.operations.get(queueKey(command, fieldEdit.queueId));
    return operation?.kind === 'refused' && operation.message === fieldEdit.error;
  }) ? fieldEdit.error : undefined;
  // An edit sent as new shows as that new message's line while its Undo window runs.
  const editLine = queuedEdit && !queuedEdit.sending && {
    id: queuedEdit.queueId,
    text: readableAutomationText(automationOutgoingText(queuedEdit.text, queuedEdit.automations ?? [])).trim() || attachmentsLabel(queuedEdit.kept.length),
    files: queuedFiles(queuedEdit.kept), filesOnly: !queuedEdit.text.trim() && queuedEdit.kept.length > 0,
    ...(queuedEdit.unconfirmed ? { status: 'Not confirmed' }
      : !queued.includes(queuedEdit.queueId) ? { status: queuedEdit.saving ? 'Sending…' : 'No longer queued' }
      : queuedEdit.saving ? { status: 'Saving…' }
      : queuedEdit.conflict && !queuedEdit.inField ? { status: 'Changed on another device' }
      : queuedEdit.error ? { status: 'Not saved' }
      : queuedEdit.hold.kind === 'asking' ? { status: 'Holding…' }
      : queuedEdit.hold.kind === 'unheld' ? { status: 'Not held' } : {}),
  };
  // The composer's own message on its way and an edit sent as new can both wait for the machine's echo.
  // A held message already stands as its held line, an edit's sent as new included.
  const pendingLines = [...(pendingLine ? [pendingLine] : []), ...heldLines,
    ...(editSent && !editSentShown && !heldLines.some(line => line.id === editSent.line.id) ? [editSent.line] : [])];
  const typing = !answer && !fieldEdit && !locked && focused;
  const slashing = typing && leadingSlash(shownText, draft.selection);
  const clearing = typing && !slashing && shownText !== '';
  return <View testID="composer" onLayout={event => { composerAt.set(event.nativeEvent.layout); }}>
    <OperationView operationKey={configureKey} />
    {modelFailure && <StateView message={`${harnessTitle(modelFailure.harness)}: ${modelFailure.message}`}
      actionLabel={modelFailure.action === 'signIn' ? 'Sign in' : 'Retry'}
      onRetry={() => modelFailure.action === 'signIn' ? chat.signIn(modelFailure.harness) : modelRead.reload(HARNESSES.filter(id => id === bound))} />}
    {/* A sent message's bubble or queue line shows it travelling; a steered one has the pending line. */}
    <OperationView operationKey={sendKey} onAccepted={onAccepted} pending={!travels} />
    <OperationView operationKey={stopKey} />
    {/* The field's border and glyph show the mode once the session has it; a pending line would only flash above the field. */}
    <OperationView operationKey={modeKey} pending={false} />
    <QueueStrip disabled={!available || locked} {...(editLine ? { edit: editLine } : {})} pendingLines={pendingLines}
      onOpen={openQueued} onOpenEdit={() => { void openEdit(); }} />
    {live.switching && live.config && <View style={styles.switching}>
      <HarnessLogo harness={live.config.harness} size={font.meta} color={theme.textTertiary} />
      <Text numberOfLines={1} style={styles.switchingText}>{live.switching}</Text>
    </View>}
    {live.badges.shown.length > 0 && <ComposerBadges badges={live.badges} />}
    {answer && <AnswerField answerKey={key} machineKey={machineKey} sessionId={sessionId} open={sheets.open} onFocusChange={setFocused} />}
    {!answer && fieldEdit && <>
      <QueuedEditNotice conflict={!editGone && !!fieldEdit.conflict} {...(editNotice ? { notice: editNotice } : {})}
        {...(editError ? { error: editError } : {})} saving={fieldEdit.saving} onKeep={keepFieldVersion} style={styles.editNotice} />
      {/* Cancel edit stands at the files' end, in the band Clear floats in, so it covers no queued line. */}
      <View style={styles.editBar}>
        <View style={styles.editFiles}>
          <AttachmentRow kept={fieldEdit.kept} items={editUploads.items}
            onRemoveKept={file => { if (!editLocked) patchQueuedEdit(machineKey, sessionId, fieldEdit.queueId, current => ({ ...current, kept: current.kept.filter(item => item !== file) })); }}
            onRemove={id => { if (!editLocked) editUploads.remove(id); }} onRetry={editUploads.retry} onRemoveNote={() => {}} />
        </View>
        <FrostedPill tone="edit" icon="cancel" label={editGone ? 'Discard' : 'Cancel edit'} accessibilityLabel={editGone ? 'Discard' : 'Cancel edit'} disabled={fieldEdit.saving} onPress={cancelFieldEdit} style={styles.cancelEdit} />
      </View>
      <ComposerField text={fieldEdit.text} attached={fieldEdit.kept.length > 0 || editUploads.items.length > 0} placeholder="Queued message" editable={!editLocked && (online || queueable)}
        mode={editUndo ? 'undo' : 'send'} actionKey={editUndo ? `undo:${editUndo.id}` : editAction ? `edit:${editAction.label}` : 'send'} deadlineAt={editUndo ? deadlineAt : undefined}
        sendDisabled={editUndo ? !online : !online || fieldEdit.saving || (!editGone && !!fieldEdit.conflict) || (editGone && !editContent) || editUploads.pending || attaching}
        attachDisabled={!available || editLocked || attaching} operator={operator} operatorToggled={reached.asked}
        onStop={working ? stop : undefined} stopDisabled={stopDisabled}
        onChangeText={value => patchQueuedEdit(machineKey, sessionId, fieldEdit.queueId, current => ({ ...current, text: value }))} onSelectionChange={() => {}}
        onAttach={attachFieldEdit} onSend={expectedAction => {
          if (expectedAction?.startsWith('undo:')) {
            if (editUndo && expectedAction === `undo:${editUndo.id}`) undo(editUndo);
            return;
          }
          if (editUndo) undo(editUndo);
          else decideFieldEdit();
        }} onFocusChange={setFocused} {...(editAction ? { edit: editAction } : {})} />
    </>}
    {/* Direct children rather than a Fragment: a Fragment here costs a render as the chat opens (journeys.perf J3, 573 against 572). */}
    {!answer && !fieldEdit && <AttachmentRow items={shownItems} noteCard={shownNote} onRemove={uploads.remove} onRetry={uploads.retry} onRemoveNote={() => client.setNoteCard(key, undefined)}
      end={clearing && clearFit.fits && <ClearInput ordered onClear={() => changeText('')} />} onRoom={clearFit.onRoom} />}
    {!answer && !fieldEdit && <ComposerField text={shownText} attached={shownItems.length > 0 || !!shownNote} placeholder={placeholder} editable={online || queueable} mode={mode} actionKey={holding ? `undo:${holding.id}` : mode} deadlineAt={deadlineAt} selection={draft.selection} sendDisabled={disabled} attachDisabled={!available || locked} operator={operator} operatorToggled={reached.asked}
        onStop={!locked && working && mode !== 'stop' ? stop : undefined} stopDisabled={stopDisabled}
        onChangeText={changeText} onSelectionChange={onSelectionChange}
        onAttach={() => { void attach(); }} onSend={submit} onFocusChange={setFocused} />}
    <View style={styles.meta}>
      {config && <ComposerMeta config={config} shownAccess={access.shown} catalog={catalog} disabled={!live.ready || locked || !!answer} onModel={chooseModel} onEffort={chooseEffort} onAccess={() => { void chooseAccess(); }} />}
    </View>
    {/* A `/word` at the start floats its suggestions in Clear's place; deleting the word clears it as well. */}
    {slashing && <SlashSuggestions draftKey={key} text={shownText} selection={draft.selection} catalog={{ machine: machineKey, sessionId }} />}
    {clearing && !clearFit.fits && <ClearOverComposer composer={composerAt} bubbleRow={bubbleRow} onClear={() => changeText('')} onWidth={clearFit.onWidth} />}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  // The row keeps its height before the session loads, so the composer does not grow under the transcript.
  meta: { flexDirection: 'row', alignItems: 'center', gap: 18, paddingTop: 9, paddingHorizontal: 8, minHeight: 9 + META_ROW },
  // QueueStrip's line: the same inset and muted meta text.
  switching: { flexDirection: 'row', alignItems: 'center', gap: 8, marginHorizontal: 6, marginBottom: 8 },
  switchingText: { flex: 1, color: theme.textTertiary, fontSize: font.meta },
  editNotice: { marginHorizontal: 6, marginBottom: 8 },
  editBar: { flexDirection: 'row', alignItems: 'flex-end', gap: space.sm },
  editFiles: { flex: 1, minWidth: 0 },
  // Level with the files' bottom edge (AttachmentRow's 10 pt), or that far over the field without files.
  cancelEdit: { marginBottom: 10 },
});
