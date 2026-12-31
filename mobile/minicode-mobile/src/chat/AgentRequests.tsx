import { memo, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { chainLabel, pinAnswer, pinQuestion, projectTitle, sessionDisplayTitle, sessionPinGroups, type HarnessId, type SessionRow } from '@minicode/core';
import type { QuestionReply, SessionNote } from '@minicode/protocol';
import type { ThemeTokens } from '@minicode/theme';
import { useClient } from '../app/ClientContext';
import { retained } from '../app/types';
import { useAgentMembers } from '../data/agents';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { useMachineOpen, type MachineKey } from '../data/machines';
import { draftKey, operationKey } from '../data/commands';
import { dismissPin, respondPin } from '../features/pins/actions';
import { usePinsFeed, type PinsState } from '../features/pins/feed';
import { followSession, sessionState, subscribeSession, useSessionSelector, type SessionState } from '../data/sessionStore';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Mascot } from '../ui/Mascot';
import { ProjectMark } from '../ui/ProjectMark';
import { useChat } from './chatContext';
import { OperationView } from './OperationView';
import { QuestionCard, RequestCard, requestKey } from './RequestCard';
import { waitingRequests } from './requestState';
import type { TurnRequest } from './turns';


const NONE: readonly TurnRequest[] = [];
const NO_EXTRA: readonly string[] = [];
function requestsOf(state: SessionState): readonly TurnRequest[] {
  const value = retained(state);
  return value ? waitingRequests(value) : NONE;
}
const sameRequests = (a: readonly TurnRequest[], b: readonly TurnRequest[]) => JSON.stringify(a) === JSON.stringify(b);

/**
 * Who asks, at the top of its card (mockup `.rfrom`): an agent by its mascot and the way down to
 * it, a session an Operator drives by its project's coloured mascot.
 */
function From({ row, label, project }: { row: SessionRow; label: string; project?: { cwd: string; machine: MachineKey } }) {
  const styles = useStyles(makeStyles);
  return <View style={styles.from}>
    {project ? <ProjectMark project={project} size={FROM_MASCOT} /> : <Mascot mascot={row.mascot} size={FROM_MASCOT} />}
    <Text numberOfLines={1} style={styles.fromText}>{label}</Text>
  </View>;
}
/** The asker's mascot beside 13 pt text (mockup `.rfrom .masc`). */
const FROM_MASCOT = 13;

/** One waiting session's cards: it is followed while it waits, for what it waits on. */
function AskerCards({ machineKey, row, label, project }: { machineKey: MachineKey; row: SessionRow; label: string; project?: { cwd: string; machine: MachineKey } }) {
  useEffect(() => followSession(machineKey, row.id), [machineKey, row.id]);
  const requests = useSessionSelector(machineKey, row.id, requestsOf, sameRequests);
  return <>{requests.map(request => <RequestCard key={request.kind === 'approval' ? request.requestId : request.question.requestId} request={request} sessionId={row.id}
    from={<From row={row} label={label} {...(project ? { project } : {})} />} />)}</>;
}

const notesOf = (state: PinsState) => state.notes;

function AskerPins({ machineKey, row, label }: { machineKey: MachineKey; row: SessionRow; label: string }) {
  const notes = usePinsFeed(machineKey, row.id, notesOf);
  const open = useMemo(() => sessionPinGroups(notes).open, [notes]);
  return <>{open.map(note => <AskedPin key={note.id} machineKey={machineKey} row={row} label={label} note={note} />)}</>;
}

const AskedPin = memo(function AskedPin({ machineKey, row, label, note }: { machineKey: MachineKey; row: SessionRow; label: string; note: SessionNote }) {
  const chat = useChat();
  const online = useMachineOpen(machineKey);
  const question = useMemo(() => pinQuestion(note), [note]);
  const [sent, setSent] = useState<'sending' | 'accepted'>();
  const sending = useRef(false);
  const reply = (answer: QuestionReply) => {
    if (sending.current) return;
    const target = { machineKey, sessionId: row.id };
    const response = answer.kind === 'answered' ? pinAnswer(note, answer) : undefined;
    if (!response && answer.kind !== 'skipped') return;
    sending.current = true;
    setSent('sending');
    void (response ? respondPin(target, response) : dismissPin(target, note.id)).then(done => {
      sending.current = done;
      setSent(done ? 'accepted' : undefined);
    });
  };
  return <QuestionCard question={question} operation={operationKey(machineKey, `pin:${note.id}`)} disabled={!online || sent !== undefined} accepted={sent === 'accepted'}
    answering={sent === undefined} answerKey={draftKey(machineKey, { sessionId: chat.sessionId })} onReply={reply} from={<From row={row} label={label} />} machineKey={machineKey} sessionId={row.id} />;
});

/** The keys of the requests the waiting sessions show cards for, read from the store. */
function shownKeys(machineKey: MachineKey, ids: readonly string[]): string {
  return ids.flatMap(id => {
    const value = retained(sessionState(machineKey, id));
    return value ? waitingRequests(value).map(request => requestKey(machineKey, id, value.runId ?? undefined, request.kind === 'approval' ? request.requestId : request.question.requestId)) : [];
  }).join('\n');
}

/**
 * Decisions this view sent for its agents whose delivery is unconfirmed once their card is gone,
 * such as after the chat opened again: each keeps its retry with the original command id.
 */
function AgentRecovery({ machineKey, members, waiting }: { machineKey: MachineKey; members: readonly string[]; waiting: string }) {
  const { snapshot } = useClient();
  const subscribe = useCallback((listener: () => void) => {
    const stops = (waiting ? waiting.split('\n') : []).map(id => subscribeSession(machineKey, id, listener));
    return () => { for (const stop of stops) stop(); };
  }, [machineKey, waiting]);
  const shown = new Set(useSyncExternalStore(subscribe, () => shownKeys(machineKey, waiting ? waiting.split('\n') : [])).split('\n'));
  const ids = new Set(members);
  const keys = [...snapshot.operations].flatMap(([key, operation]) =>
    (operation.kind === 'uncertain' || operation.kind === 'pending') &&
    (operation.command.method === 'sessions.approve' || operation.command.method === 'sessions.answer') &&
    operation.command.machine === machineKey && ids.has(operation.command.params.sessionId) && !shown.has(key) ? [key] : []);
  return <>{keys.map(key => <OperationView key={key} operationKey={key} />)}</>;
}

/**
 * The requests of every agent below `rootId`, and of the `extra` sessions an Operator drives, at
 * the end of its chat (D237, "everything rerouting to me"): one answerable card per approval or
 * question a running turn waits on, under the agent's mascot and chain ("Token fixer › Fixture
 * builder"), or a driven session's project and title ("minicode · Polish the sidebar"). Only the
 * sessions whose list row needs input are followed, for their cards; an answer goes to the asking
 * session and run.
 */
export function AgentRequests({ rootId, extra = NO_EXTRA }: { rootId: string; extra?: readonly string[] }) {
  const styles = useStyles(makeStyles);
  const { machineKey } = useChat();
  const { agents, driven } = useAgentMembers(machineKey, rootId, extra);
  const projects = useIndexValue(useSessionIndex(machineKey), index => index.getProjects());
  const members = [...agents, ...driven];
  // An agent's chain runs through agents below the root only, so its own list names it.
  const labelOf = (row: SessionRow) => {
    if (!driven.includes(row)) return { label: chainLabel(agents, rootId, row.id) };
    const project = projects.find(item => item.id === row.projectId);
    const title = sessionDisplayTitle(row.title, row.harness as HarnessId);
    return { label: project ? `${projectTitle(project)} · ${title}` : title, ...(project ? { project: { cwd: project.cwd, machine: machineKey } } : {}) };
  };
  const waitingRows = members.filter(row => row.needsInput);
  const askingRows = agents.filter(row => row.openAsk != null);
  if (!members.length) return null;
  return <View style={[styles.cards, waitingRows.length + askingRows.length > 0 && styles.end]}>
    {waitingRows.map(row => <AskerCards key={row.id} machineKey={machineKey} row={row} {...labelOf(row)} />)}
    {askingRows.map(row => <AskerPins key={row.id} machineKey={machineKey} row={row} {...labelOf(row)} />)}
    <AgentRecovery machineKey={machineKey} members={members.map(row => row.id)} waiting={waitingRows.map(row => row.id).join('\n')} />
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  cards: { gap: 10 },
  /** A turn's own gap under the last card, so it keeps a turn's distance to the composer. */
  end: { paddingBottom: 10 },
  from: { flexDirection: 'row', alignItems: 'center', gap: 6, marginTop: -2, marginBottom: 10, minWidth: 0 },
  fromText: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
});
