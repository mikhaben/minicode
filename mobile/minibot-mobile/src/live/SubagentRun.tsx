import { useMemo, useState } from 'react';
import { Platform, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useStoreSelector } from '@minicode/client/react';
import type { ReadState, SessionRef } from '@minicode/client';
import { nativeInteractionLabel, chooseQuestionOption, continueQuestionPage, FIRST_QUESTION_PAGE, questionPage, skipQuestionPage, writeQuestionAnswer, type QuestionPages, type QuestionPageMove } from '@minicode/core';
import { subagentPanel, subagentRunView, type SubagentBuiltinRow } from '@minicode/minibot';
import type { HostSession, NativeInteraction } from '@minicode/protocol';
import { refKey } from '../app/source';
import { FaceGlyph } from '../ui/FaceGlyph';
import { Icon } from '../ui/Icon';
import { AgentStatus } from '../ui/AgentStatus';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { CommandStatus } from './Requests';
import { Page, useLease, useMachineOpen, useRuntime, useShownOffline, type LiveRoutes } from './runtime';
import { useMachineBanner } from './connectionNotices';
import { Asked, SubagentFace, SubagentRuntime, useSubagentStatus } from './SubagentParts';

function retained<T>(state: ReadState<T>) { return state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined; }
/** A built-in sub-agent's run on its own page, read from the session that started it. */
export function SubagentRunScreen({ route }: NativeStackScreenProps<LiveRoutes, 'SubagentRun'>) {
  const { environmentId, sessionId, runId } = route.params;
  const target = useMemo(() => ({ environmentId, sessionId }), [environmentId, sessionId]);
  const { source } = useRuntime(), online = useMachineOpen(environmentId), inset = useSafeAreaInsets();
  useMachineBanner([environmentId]);
  const session = useLease(useMemo(() => source.client.sessions.acquire(target, { view: 'chat', retention: 'transient' }), [source, target]));
  const home = retained(session), panel = useMemo(() => home ? subagentPanel(home, undefined) : undefined, [home]);
  const row = panel && [...panel.builtin, ...panel.earlier].find((item): item is SubagentBuiltinRow => item.kind === 'builtin' && item.id === runId);
  const enabled = online && session.kind === 'live';
  const offline = useShownOffline(environmentId);
  return <Page title={row?.title ?? 'Sub-agent'}>
    {row && <RunStatus target={target} row={row} enabled={enabled} />}
    {!enabled && <Text accessibilityRole="alert" style={styles.notice}>Read only · {offline ? 'Machine offline' : 'Waiting for a live session'}</Text>}
    {session.kind === 'error' && <Text accessibilityRole="alert" style={styles.notice}>{session.message}</Text>}
    {row && home ? <NativeRun home={home} row={row} target={target} enabled={enabled} /> : home && <Text style={styles.notice}>This run is no longer in its session.</Text>}
    <View style={{ height: inset.bottom }} />
  </Page>;
}
function RunStatus({ target, row, enabled }: { target: SessionRef; row: SubagentBuiltinRow; enabled: boolean }) {
  const { view, scope } = useSubagentStatus(target, row);
  return <View style={styles.status}><SubagentFace row={row} size={24} view={view} settled={!enabled} /><AgentStatus view={view} size="line" scope={scope} settled={!enabled} /></View>;
}
function NativeRun({ home, row, target, enabled }: { home: HostSession; row: SubagentBuiltinRow; target: SessionRef; enabled: boolean }) {
  const { source, machines } = useRuntime(), view = subagentRunView(home, row), native = row.run.native;
  const key = `${refKey(target)}:native:${native?.id}:${native?.execution?.id}:stop`;
  const operation = useStoreSelector(source.client.commands, state => state.get(key));
  const awaiting = operation?.kind === 'accepted' && native?.lastOperation?.operationId !== operation.commandId;
  const stopDisabled = !enabled || !view.controls?.stop || !!view.controls.blocked || operation?.kind === 'pending' || operation?.kind === 'uncertain' || awaiting;
  return <>
    <ScrollView testID="subagent-run" style={styles.scroll} contentContainerStyle={styles.trail} keyboardShouldPersistTaps="handled">
      {!!view.brief && <Asked face={<FaceGlyph size={16} />} name="Mini" text={view.brief} />}
      {view.steps.map(step => <View key={step.id} style={styles.step}>{step.kind === 'tool' && <Icon name="terminal" size={15} color={colors.ink3} />}<Text selectable style={styles.stepText}>{step.text}</Text></View>)}
      {view.result && <Text selectable style={styles.briefText}>{view.result}</Text>}
      {view.ending && <Text style={[styles.ending, row.view.tone === 'failed' && styles.alert]}>{view.ending}</Text>}
      {native && view.interactions.map(interaction => <NativeRequest key={`${native.id}:${interaction.executionId}:${interaction.requestId}`} target={target} agentId={native.id} interaction={interaction} enabled={enabled} />)}
      {view.refusal && <Text accessibilityRole="alert" style={[type.body, styles.alert]}>{view.refusal}</Text>}
      <CommandStatus operation={key} />
    </ScrollView>
    <SubagentRuntime {...view.runtime} stop={view.actions.stop ? { disabled: stopDisabled, onPress: () => {
        if (!stopDisabled && native && view.controls?.stop && machines.status(target.environmentId).kind === 'open') void source.client.commands.execute(key, target.environmentId, 'sessions.nativeAgents.stop', { sessionId: target.sessionId, agentId: native.id, executionId: view.controls.stop.executionId });
      } } : undefined} />
  </>;
}
function NativeRequest({ target, agentId, interaction, enabled }: { target: SessionRef; agentId: string; interaction: NativeInteraction; enabled: boolean }) {
  const { source, machines } = useRuntime(), { executionId, requestId } = interaction;
  const key = `${refKey(target)}:native:${agentId}:${executionId}:request:${requestId}`;
  const operation = useStoreSelector(source.client.commands, state => state.get(key));
  const [pages, setPages] = useState<QuestionPages<never>>(FIRST_QUESTION_PAGE);
  const disabled = !enabled || operation?.kind === 'pending' || operation?.kind === 'uncertain' || operation?.kind === 'accepted';
  if (interaction.kind !== 'approval' && interaction.kind !== 'question') return null;
  const questions = interaction.questions ?? [], { question, ready } = questionPage(questions, pages);
  function move(next: QuestionPageMove<never>) {
    if (!('reply' in next)) setPages(next.pages);
    else if (!disabled && machines.status(target.environmentId).kind === 'open') void source.client.commands.execute(key, target.environmentId, 'sessions.nativeAgents.answer', { sessionId: target.sessionId, agentId, executionId, requestId, reply: next.reply });
  }
  function action(label: string, onPress: () => void, primary = false, selected?: boolean, unavailable = disabled) {
    return <Pressable key={label} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled: unavailable, ...(selected !== undefined ? { selected } : {}) }} disabled={unavailable} onPress={onPress} style={[styles.requestButton, selected !== undefined && styles.requestOption, primary && styles.requestPrimary, selected && styles.requestSelected, unavailable && styles.disabled]}><Text style={[styles.requestLabel, primary && styles.requestPrimaryLabel]}>{label}</Text></Pressable>;
  }
  return <View style={styles.request}><Text selectable style={styles.requestTitle}>{nativeInteractionLabel(interaction)}</Text>
    {interaction.kind === 'approval' ? <>{action('Allow', () => { if (machines.status(target.environmentId).kind === 'open') void source.client.commands.execute(key, target.environmentId, 'sessions.nativeAgents.approve', { sessionId: target.sessionId, agentId, executionId, requestId, decision: 'allow' }); }, true)}{action('Deny', () => { if (machines.status(target.environmentId).kind === 'open') void source.client.commands.execute(key, target.environmentId, 'sessions.nativeAgents.approve', { sessionId: target.sessionId, agentId, executionId, requestId, decision: 'deny' }); })}</>
      : question ? <><Text style={styles.question}>{question.prompt}</Text>{question.options.map(option => <View key={option.id}>{action(option.label, () => setPages(chooseQuestionOption(pages, question, option.id)), false, !!pages.answers[question.id]?.includes(option.id))}</View>)}
        {question.allowCustom && <TextInput accessibilityLabel="Other answer" editable={!disabled} value={pages.custom[question.id] ?? ''} onChangeText={text => setPages(writeQuestionAnswer(pages, question, text))} style={styles.questionInput} placeholder="Other answer" placeholderTextColor={colors.askInk} />}
        {action('Continue', () => move(continueQuestionPage(questions, pages)), true, undefined, disabled || !ready)}{action('Skip', () => move(skipQuestionPage(questions, pages)))}</> : <Text style={styles.question}>Question unavailable</Text>}
    <CommandStatus operation={key} />
  </View>;
}

// Round-6 sa.css: the opened run's trail, requests and runtime; Android targets use 48dp.
const styles = themed(() => StyleSheet.create({
  scroll: { flex: 1 },
  status: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 20, paddingBottom: 6 },
  notice: { ...type.meta, paddingVertical: 12, paddingHorizontal: 20 },
  alert: { color: colors.attn },
  trail: { paddingHorizontal: 18, paddingTop: 4, paddingBottom: 8, gap: 12 }, briefText: { ...type.body, fontSize: 14.5 },
  step: { flexDirection: 'row', alignItems: 'flex-start', paddingVertical: 6, gap: 8 }, stepText: { ...type.body, fontSize: 14, color: colors.ink2 }, ending: { ...type.meta, fontSize: 13, paddingHorizontal: 8 },
  request: { backgroundColor: colors.ask, padding: 16, borderRadius: 26, gap: 14 }, requestTitle: { ...type.label, fontSize: 18, color: colors.askInk },
  requestButton: { minHeight: Platform.OS === 'android' ? 48 : 44, paddingHorizontal: 16, justifyContent: 'center', alignItems: 'center', borderRadius: 999 }, requestOption: { backgroundColor: colors.ask2 }, requestPrimary: { backgroundColor: colors.askInk }, requestSelected: { borderWidth: 2, borderColor: colors.askInk }, requestLabel: { ...type.label, color: colors.askInk }, requestPrimaryLabel: { color: colors.ink }, question: { ...type.body, color: colors.askInk }, questionInput: { ...type.body, color: colors.askInk, backgroundColor: colors.ask2, borderRadius: 14, padding: 12, minHeight: 48 },
  disabled: { opacity: 0.35 },
}));
