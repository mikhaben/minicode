import { memo, useCallback, useContext, useEffect, useState, type Dispatch, type ReactNode, type SetStateAction } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import * as Haptics from 'expo-haptics';
import { FIRST_QUESTION_PAGE, chooseQuestionOption, continueQuestionPage, isCustomSelection, previousQuestionPage, questionPage, skipQuestionPage, writeQuestionAnswer, writtenAnswerChosen, type QuestionPageMove, type QuestionPages } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { Attachment, HostSession, PendingQuestion, QuestionReply } from '@minicode/protocol';
import { RequestActions, answeredInComposer, questionOptions, takesOnlyWrittenAnswer, useAnswerClaim, useBindsUnasked } from '@minicode/ui-native';
import { useClient } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { draftKey, operationKey, unresolved } from '../data/commands';
import { useConnection, type MachineKey } from '../data/machines';
import { useSessionSelector } from '../data/sessionStore';
import { Countdown } from '../motion/Elapsed';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { TextButton } from '../ui/TextButton';
import { fontFamily, font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { ChatContext } from './chatContext';
import { OperationView } from './OperationView';
import { AnswerTiles, OtherAnswer, questionAnswerDraftKey, useQuestionUploads } from './QuestionOther';
import { activeRun, approvals } from './requestState';
import type { TurnRequest } from './turns';


type Live = { available: boolean; runId?: string; currentRunId?: string };
type RequestScope = { machineKey: MachineKey; sessionId: string };
function useRequestScope(scope?: RequestScope): RequestScope {
  const chat = useContext(ChatContext);
  const target = scope ?? chat;
  if (!target) throw new Error('Request scope is missing');
  return target;
}
function liveOf(state: LoadState<HostSession>): Live {
  const value = retained(state);
  const runId = value ? activeRun(value) : undefined;
  return { available: state.kind === 'ready', ...(runId ? { runId } : {}), ...(value?.runId ? { currentRunId: value.runId } : {}) };
}
const sameLive = (a: Live, b: Live) => a.available === b.available && a.runId === b.runId && a.currentRunId === b.currentRunId;

/** The run a request of `sessionId` can be decided in, and whether the chat can send now (mobile-app D10). */
function useLive(machineKey: MachineKey, sessionId: string) {
  const live = useSessionSelector(machineKey, sessionId, liveOf, sameLive);
  const open = useConnection(machineKey)?.status.kind === 'open';
  return { ...live, available: live.available && open };
}
/** A decision's command key, by the session and run it answers, so whichever view shows the request finds it. */
export function requestKey(machineKey: string, sessionId: string, runId: string | undefined, requestId: string) {
  return operationKey(machineKey, `request:${sessionId}:${runId}:${requestId}`);
}
function nativeRequestKey(machineKey: string, sessionId: string, agentId: string, executionId: string, requestId: string) {
  return operationKey(machineKey, `nativeRequest:${sessionId}:${agentId}:${executionId}:${requestId}`);
}
/** Refusals that mean the request is gone, answered elsewhere or its run ended: a card another session asks in leaves without a word. */
const GONE = new Set(['already_resolved', 'stale_run']);

/**
 * A question with a deadline (`autoResolveAt`; wiring gap 6): "Skips in m:ss" and Keep open, which
 * asks the daemon to drop the deadline (`sessions.keepQuestionOpen`).
 */
function Deadline({ until, operation, disabled, onKeep }: { until: number; operation: string; disabled: boolean; onKeep: () => void }) {
  const styles = useStyles(makeStyles);
  const { snapshot } = useClient();
  const busy = unresolved(snapshot.operations.get(operation));
  return <View style={styles.deadline}>
    <Text style={styles.meta}>Skips in <Countdown until={until} style={styles.meta} /></Text>
    <TextButton label="Keep open" tone="accent" disabled={disabled || busy} onPress={onKeep} />
  </View>;
}

/**
 * A question card pages its questions as the desktop does (`questionPage` in core): one question
 * with its position, Back, a Skip that leaves this question unanswered, and Continue, which sends
 * every answer in one reply after the last page. A question that accepts typed text has Other,
 * its own or one the card adds, which opens its written answer inside its option; chosen
 * elsewhere, Other keeps what was written as plain text. The answers' files upload under drafts
 * of their own, emptied once the machine took the reply.
 */
export function QuestionCard({ question, operation, disabled, accepted, answering, answerKey, onReply, deadline, from, machineKey, sessionId }: {
  question: PendingQuestion; operation: string; disabled: boolean; accepted: boolean; answering: boolean; answerKey: string | undefined; onReply: (reply: QuestionReply) => void;
  deadline?: ReactNode; from?: ReactNode; machineKey: MachineKey; sessionId: string;
}) {
  const styles = useStyles(makeStyles);
  const { client } = useClient();
  const [pages, setPages] = useState<Pages>(FIRST_QUESTION_PAGE);
  const [pending, setPending] = useState(false);
  const { index, total, question: item, ready } = questionPage(question.questions, pages);
  const move = (next: QuestionPageMove<Attachment>) => { if ('pages' in next) setPages(next.pages); else onReply(next.reply); };
  const draftOf = (questionId: string) => questionAnswerDraftKey(machineKey, sessionId, question.requestId, questionId);
  const clearFiles = (questionId: string) => clearDraftFiles(client, draftOf(questionId));
  // Only the machine's acceptance empties the drafts; a refused reply keeps them to try again.
  useEffect(() => {
    if (!accepted) return;
    for (const asked of question.questions) clearDraftFiles(client, questionAnswerDraftKey(machineKey, sessionId, question.requestId, asked.id));
  }, [accepted, client, question, machineKey, sessionId]);
  if (!item) return null;
  const title = item.header?.trim() || question.title?.trim() || item.prompt || 'Question';
  const waiting = pending && writtenAnswerChosen(item, pages.answers);
  const proceed = () => move(continueQuestionPage(question.questions, pages));
  return <QuestionFrame title={title} from={from} disabled={disabled || !ready || waiting} onContinue={proceed}
    trailing={total > 1 && <Text accessibilityLabel={`Question ${index + 1} of ${total}`} style={styles.meta}>{`${index + 1} of ${total}`}</Text>}
    actions={<>
      <TextButton label="Skip" tone="quiet" disabled={disabled} onPress={() => { clearFiles(item.id); move(skipQuestionPage(question.questions, pages)); }} />
      {index > 0 && <View style={styles.flex}><Button label="Back" disabled={disabled} onPress={() => setPages(current => previousQuestionPage(question.questions, current))} /></View>}
    </>}>
    {deadline}
    <QuestionOptions key={item.id} item={item} showPrompt={title !== item.prompt} pages={pages} setPages={setPages} disabled={disabled}
      machineKey={machineKey} sessionId={sessionId} requestId={question.requestId} draft={draftOf(item.id)} onPending={setPending}
      answerKey={answerKey} answering={answering} submitDisabled={disabled || !ready || waiting} onSubmit={proceed} />
    <OperationView operationKey={operation} />
  </QuestionFrame>;
}

export function QuestionFrame({ title, from, trailing, children, actions, disabled, onContinue, inSheet, busy }: {
  title: string; from?: ReactNode; trailing?: ReactNode; children: ReactNode; actions?: ReactNode; disabled: boolean; onContinue?: () => void;
  inSheet?: boolean; busy?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <View accessibilityLabel="Question" style={!inSheet && styles.card}>
    {from}
    <View style={[styles.header, inSheet && styles.sheetHeader]}>
      <Icon name="help" size={17} color={theme.needs} />
      <Text style={[styles.title, inSheet && styles.sheetTitle]}>{title}</Text>
      {trailing}
    </View>
    {children}
    {onContinue && <View style={styles.buttons}>
      {actions}
      <View style={styles.flex}><Button variant={inSheet && disabled && !busy ? 'secondary' : 'primary'} label="Continue" loading={busy} disabled={disabled && !busy} onPress={onContinue} /></View>
    </View>}
  </View>;
}

export function QuestionChoice({ label, description, keptText, multi, custom, selected, disabled, onPress }: {
  label: string; description?: string | null; keptText?: string; multi?: boolean; custom?: boolean; selected: boolean; disabled: boolean; onPress: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable accessibilityRole={multi ? 'checkbox' : 'radio'} accessibilityLabel={label} accessibilityState={{ checked: selected, disabled }} disabled={disabled}
    style={({ pressed }) => [styles.option, selected && !custom ? styles.optionOn : pressed && styles.optionPressed]} onPress={onPress}>
    <View style={[styles.radio, selected && { borderColor: theme.accent, borderWidth: 5 }]} />
    <View style={styles.optionText}>
      <Text style={styles.optionLabel}>{label}</Text>
      {description ? <Text style={styles.optionDescription}>{description}</Text> : null}
      {keptText ? <Text testID="question-other-text" numberOfLines={4} style={styles.optionDescription}>{keptText}</Text> : null}
    </View>
  </Pressable>;
}

type Pages = QuestionPages<Attachment>;

function clearDraftFiles(client: ReturnType<typeof useClient>['client'], key: string) {
  for (const file of client.getSnapshot().drafts.get(key)?.attachments ?? []) client.removeUpload(key, file.id);
}
const sameFiles = (a: readonly Attachment[] = [], b: readonly Attachment[]) =>
  a.length === b.length && a.every((file, at) => file.blobId === b[at].blobId);

/** One page's options, with Other's written answer and its uploads. */
function QuestionOptions({ item, showPrompt, pages, setPages, disabled, machineKey, sessionId, requestId, draft, onPending, answerKey, answering, submitDisabled, onSubmit }: {
  item: PendingQuestion['questions'][number]; showPrompt: boolean; pages: Pages; setPages: Dispatch<SetStateAction<Pages>>; disabled: boolean;
  machineKey: MachineKey; sessionId: string; requestId: string; draft: string; onPending: (pending: boolean) => void;
  answerKey: string | undefined; answering: boolean; submitDisabled: boolean; onSubmit: () => void;
}) {
  const styles = useStyles(makeStyles);
  const onFiles = useCallback((files: Attachment[]) => setPages(current =>
    sameFiles(current.files[item.id], files) ? current : { ...current, files: { ...current.files, [item.id]: files } }), [item.id, setPages]);
  const uploads = useQuestionUploads({ machineKey, sessionId, requestId, questionId: item.id, onFiles, onPending });
  /** Other was opened by a tap just now, so its field takes the keyboard; a page shown with it open doesn't. */
  const [opened, setOpened] = useState(false);
  const selected = pages.answers[item.id] ?? [];
  const text = pages.custom[item.id] ?? '';
  const write = (next: string) => setPages(current => writeQuestionAnswer(current, item, next));
  const inComposer = answerKey !== undefined;
  const onlyWritten = takesOnlyWrittenAnswer(item);
  const writtenPicked = useBindsUnasked(answerKey, item.id) || opened;
  useAnswerClaim(answerKey, inComposer && answering && answeredInComposer(item, pages.answers, writtenPicked) ? {
    id: draft, prompt: item.prompt, text, editable: !disabled, submitDisabled, focus: opened, filesDraft: draft, write, submit: onSubmit,
  } : undefined);
  const answer = (autoFocus: boolean) => inComposer ? null : <OtherAnswer prompt={item.prompt} text={text} onText={write} uploads={uploads} draft={draft}
    machineKey={machineKey} sessionId={sessionId} autoFocus={autoFocus} disabled={disabled} />;
  const options = questionOptions(item);
  return <View style={styles.options}>
    {showPrompt && <Text selectable style={styles.prompt}>{item.prompt}</Text>}
    {onlyWritten && !inComposer ? answer(false) : options.map(option => {
      const custom = isCustomSelection(item, option.id);
      const on = onlyWritten ? writtenPicked : selected.includes(option.id);
      const kept = custom && !on && (!!text.trim() || uploads.items.length > 0);
      const row = <QuestionChoice key={option.id} label={option.label} description={option.description} keptText={kept ? text.trim() : undefined}
        multi={item.multiSelect} custom={custom} selected={on} disabled={disabled}
        onPress={() => { if (custom && !on) setOpened(true); if (!onlyWritten) setPages(current => chooseQuestionOption(current, item, option.id)); }} />;
      if (!custom) return row;
      return <View key={option.id} style={[styles.otherCard, on && styles.optionOn]}>
        {row}
        {on ? answer(opened) : kept && <View style={styles.keptFiles}><AnswerTiles items={uploads.items} onRetry={uploads.retry} /></View>}
      </View>;
    })}
  </View>;
}

/**
 * A turn's request (mockup `reqCard`, app.js:268-278): an approval, titled by its tool and with a
 * shell command's full text under the title (`approvalRequest`), with Deny and Allow or a
 * question with its options, Other's written answer, a quiet Skip (D84) and Continue while it waits; a
 * one-line Allowed or Denied record once decided. Decisions go only to the current run (mobile-app
 * D10); offline and stale requests keep their controls disabled. A request another session waits
 * on (D237) names that `sessionId` and opens with `from`, who asks; it answers with that session's
 * ids and leaves quietly once the request is gone.
 */
export const RequestCard = memo(function RequestCard({ request, sessionId: asker, from, native, scope }: { request: TurnRequest; sessionId?: string; from?: ReactNode; native?: { agentId: string; executionId: string; disabled: boolean }; scope?: RequestScope }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const chat = useRequestScope(scope);
  const sessionId = asker ?? chat.sessionId;
  const { client, snapshot } = useClient();
  const live = useLive(chat.machineKey, sessionId);
  if (request.kind === 'approval' && request.decided) {
    const allowed = request.decided === 'allow';
    return <View style={styles.decided}>
      <Icon name={allowed ? 'tick' : 'cancel'} size={font.meta} color={allowed ? theme.done : theme.failed} />
      <Text style={styles.decidedLabel}>{allowed ? 'Allowed' : request.decided === 'deny' ? 'Denied' : 'Cancelled'}</Text>
      <Text numberOfLines={1} style={styles.decidedCommand}>{request.title}</Text>
    </View>;
  }
  const requestId = request.kind === 'approval' ? request.requestId : request.question.requestId;
  const key = native ? nativeRequestKey(chat.machineKey, sessionId, native.agentId, native.executionId, requestId) : requestKey(chat.machineKey, sessionId, live.currentRunId, requestId);
  const operation = snapshot.operations.get(key);
  if (asker !== undefined && operation?.kind === 'refused' && GONE.has(operation.reason ?? '')) return null;
  const current = native ? !native.disabled : !!live.runId && request.runId === live.runId;
  const disabled = !live.available || !current || unresolved(operation) || operation?.kind === 'accepted';
  const options = { machine: chat.machineKey };
  if (request.kind === 'question') {
    const keepKey = operationKey(chat.machineKey, `keepOpen:${sessionId}:${requestId}`);
    const until = request.question.autoResolveAt ?? undefined;
    const keep = () => { if (live.runId) void client.execute(keepKey, 'sessions.keepQuestionOpen', { sessionId, runId: live.runId, requestId }, options); };
    return <QuestionCard key={`${request.runId}:${requestId}`} question={request.question} operation={key} disabled={disabled} accepted={operation?.kind === 'accepted'} from={from}
      answering={current && !unresolved(operation) && operation?.kind !== 'accepted'} answerKey={scope ? undefined : draftKey(chat.machineKey, { sessionId: chat.sessionId })}
      machineKey={chat.machineKey} sessionId={sessionId}
      deadline={until !== undefined && <><Deadline until={until} operation={keepKey} disabled={disabled} onKeep={keep} /><OperationView operationKey={keepKey} /></>}
      onReply={reply => {
        if (disabled) return;
        if (native) void client.execute(key, 'sessions.nativeAgents.answer', { sessionId, agentId: native.agentId, executionId: native.executionId, requestId, reply }, options);
        else if (live.runId) void client.execute(key, 'sessions.answer', { sessionId, runId: live.runId, requestId, reply }, options);
      }} />;
  }
  const decide = (decision: 'allow' | 'deny') => {
    if (disabled) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    if (native) void client.execute(key, 'sessions.nativeAgents.approve', { sessionId, agentId: native.agentId, executionId: native.executionId, requestId, decision }, options);
    else if (live.runId) void client.execute(key, 'sessions.approve', { sessionId, runId: live.runId, requestId, decision }, options);
  };
  return <View accessibilityLabel="Approval" style={styles.card}>
    {from}
    <View style={styles.header}>
      <Icon name="shieldAlert" size={17} color={theme.needs} />
      <Text style={styles.title}>{request.title}</Text>
      <Text style={styles.meta}>{current ? 'Waiting for you' : 'Request unavailable'}</Text>
    </View>
    {request.command !== undefined && <Text selectable style={styles.command}>{request.command}</Text>}
    <OperationView operationKey={key} />
    <RequestActions request={request} pending={disabled} answerKey={draftKey(chat.machineKey, { sessionId: chat.sessionId })} tokens={{ foreground: theme.text, background: theme.bg, surface: theme.fillControl, accent: theme.accent, caret: theme.accent, onAccent: theme.onAccent, error: theme.failed }} radius={radius.md} disabledOpacity={OPACITY.disabled} pressedOpacity={OPACITY.pressed}
      onApprove={decision => { if (decision === 'allow' || decision === 'deny') decide(decision); }} onAnswer={() => {}} />
  </View>;
});

/**
 * Decisions whose delivery is unconfirmed after their request left the transcript (a stale run, a
 * reopened chat): each keeps its retry with the original command id (mobile-app D09).
 */
export function RequestRecovery({ nativeAgent, scope }: { nativeAgent?: string; scope?: RequestScope } = {}) {
  const chat = useRequestScope(scope);
  const { snapshot } = useClient();
  const waiting = useSessionSelector(chat.machineKey, chat.sessionId, state => {
    const value = retained(state);
    if (!value) return '';
    if (nativeAgent) {
      const agent = value.session.nativeAgents?.find(item => item.id === nativeAgent);
      return (agent?.interactions ?? []).filter(item => item.executionId === agent?.execution?.id && (item.kind === 'approval' || item.kind === 'question'))
        .map(item => nativeRequestKey(chat.machineKey, chat.sessionId, nativeAgent, item.executionId, item.requestId)).join('\n');
    }
    const ids = approvals(value).map(item => item.requestId);
    if (value.session.pendingQuestion) ids.push(value.session.pendingQuestion.requestId);
    return ids.map(id => requestKey(chat.machineKey, chat.sessionId, value.runId ?? undefined, id)).join('\n');
  });
  const visible = new Set(waiting.split('\n'));
  const keys = [...snapshot.operations].flatMap(([key, operation]) => {
    if (operation.kind !== 'uncertain' && operation.kind !== 'pending') return [];
    const command = operation.command;
    if (command.method === 'sessions.nativeAgents.approve' || command.method === 'sessions.nativeAgents.answer') {
      if (!nativeAgent || command.params.agentId !== nativeAgent) return [];
    } else if (nativeAgent || command.method !== 'sessions.approve' && command.method !== 'sessions.answer') return [];
    return command.machine === chat.machineKey && command.params.sessionId === chat.sessionId && !visible.has(key) ? [key] : [];
  });
  return <>{keys.map(key => <OperationView key={key} operationKey={key} />)}</>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, borderWidth: 1, borderColor: theme.needsLine, padding: 14 },
  header: { flexDirection: 'row', alignItems: 'center', gap: 9 },
  title: { flex: 1, color: theme.text, fontSize: font.cardHeader, fontWeight: '600' },
  sheetHeader: { alignItems: 'flex-start', gap: 10 },
  sheetTitle: { fontSize: font.rowTitle, lineHeight: 22 },
  meta: { color: theme.textTertiary, fontSize: font.meta, fontWeight: '500' },
  command: { marginTop: 10, color: theme.text, fontFamily: fontFamily.mono, fontSize: 13.5, lineHeight: 20 },
  buttons: { flexDirection: 'row', alignItems: 'center', gap: 8, marginTop: 12 },
  flex: { flex: 1 },
  options: { gap: 4, marginTop: 10 },
  prompt: { color: theme.textSecondary, fontSize: 14.5, lineHeight: 21 },
  option: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: 46, paddingVertical: 9, paddingHorizontal: 10, borderRadius: radius.sm },
  optionOn: { backgroundColor: theme.fillSelected },
  optionPressed: { backgroundColor: theme.fillSubtle },
  radio: { width: 18, height: 18, borderRadius: radius.pill, borderWidth: 1.5, borderColor: theme.textTertiary },
  optionText: { flex: 1, minWidth: 0 },
  optionLabel: { color: theme.text, fontSize: font.cardHeader, fontWeight: '500' },
  optionDescription: { color: theme.textTertiary, fontSize: font.meta, marginTop: 1 },
  otherCard: { borderRadius: radius.sm },
  keptFiles: { paddingLeft: 30 },
  deadline: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 8, marginTop: 6 },
  decided: { flexDirection: 'row', alignItems: 'center', gap: 8, minWidth: 0 },
  decidedLabel: { color: theme.textTertiary, fontSize: font.meta },
  decidedCommand: { flexShrink: 1, color: theme.textTertiary, fontFamily: fontFamily.mono, fontSize: font.meta },
});
