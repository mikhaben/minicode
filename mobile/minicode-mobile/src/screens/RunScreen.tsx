import { useEffect, useState } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { KeyboardStickyView } from 'react-native-keyboard-controller';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { nativeControls, nativeInteractionLabel, sessionDisplayTitle, type HarnessId } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { retained, type Routes } from '../app/types';
import { RuntimePill } from '../chat/AgentRuntime';
import { retainedRunsReader, runEffortName, runModelName } from '../chat/builtinRuns';
import { useProjectModels } from '../chat/ComposerMeta';
import { DaySeparator } from '../chat/DaySeparator';
import { Markdown } from '../chat/Markdown';
import { MessageBubble } from '../chat/MessageBubble';
import { AgentSenderLine } from '../chat/AgentSenderLine';
import { NativeRunComposer } from '../chat/NativeRunComposer';
import { RequestCard, RequestRecovery } from '../chat/RequestCard';
import { TRANSCRIPT_GUTTER } from '../chat/markdownNodes';
import { RunLine } from '../chat/TurnLine';
import { acquireSession, useSessionSelector } from '../data/sessionStore';
import { font, lineHeight, radius, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { floatBottom } from '../ui/Fab';
import { Icon } from '../ui/Icon';
import { LoadingState } from '../ui/LoadingState';
import { Mascot } from '../ui/Mascot';
import { HeaderBand, useScreenInsets } from '../ui/PageHeader';
import { StateView } from '../ui/StateView';


/** The chat header's tile (`ChatHeader` TILE). */
const TILE = 40;
/** The room between the brief and the run's turn, as between two turns of a chat (`Transcript`). */
const TURN_SPACE = 24;

/**
 * A harness's own subagent run (mockup `threadPage` for a run): the header with its
 * mascot, its name and the session that started it; the brief in an incoming message bubble;
 * while it runs, the line with the session's harness, the run's model and what it is doing; once it
 * ended, its report, or how it ended when it handed nothing back; where a chat's composer would
 * be, its native profile's controls and the runtime pill with the session's harness, the run's
 * model and the effort the daemon reports for the run, never the session's own, and its Stop. It follows the session, so it goes on live while open; the native
 * swipe goes back.
 */
export function RunScreen({ route, navigation }: NativeStackScreenProps<Routes, 'Run'>) {
  const { machine, sessionId, runId } = route.params;
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { transcript } = useScreenInsets();
  const insets = useSafeAreaInsets();
  useEffect(() => acquireSession(machine, sessionId), [machine, sessionId]);
  const [runsOf] = useState(retainedRunsReader);
  const run = useSessionSelector(machine, sessionId, runsOf).find(item => item.id === runId);
  const loading = useSessionSelector(machine, sessionId, value => value.kind === 'loading');
  const ready = useSessionSelector(machine, sessionId, value => value.kind === 'ready');
  const harness = useSessionSelector(machine, sessionId, value => retained(value)?.session.harness ?? '');
  const projectId = useSessionSelector(machine, sessionId, value => retained(value)?.projectId ?? '');
  const parent = useSessionSelector(machine, sessionId, value => {
    const session = retained(value)?.session;
    return session ? sessionDisplayTitle(session.title, session.harness as HarnessId) : '';
  });
  const catalog = useProjectModels(projectId, machine);
  const model = run && runModelName(run, harness, catalog);
  const level = run && runEffortName(run, harness, catalog);
  const working = run?.state === 'working';
  const native = run?.native;
  const controls = native && nativeControls(native);
  return <View style={styles.screen}>
    <ScrollView keyboardShouldPersistTaps="handled" keyboardDismissMode="interactive" contentContainerStyle={[styles.content, { paddingTop: transcript }]}>
      {run ? <>
        {run.startedAt !== undefined && <DaySeparator at={run.startedAt} />}
        {!!run.brief && <View testID="run-brief" style={styles.brief}>
          <AgentSenderLine machineKey={machine} from={sessionId} onOpen={row => navigation.push('Chat', { machine, sessionId: row.id, projectId: row.projectId })} />
          <MessageBubble incoming><Text selectable style={styles.briefText}>{run.brief}</Text></MessageBubble>
        </View>}
        <View testID="run-turn" style={styles.turn}>
          {working ? <RunLine harness={harness} {...(model ? { model } : {})} status={run.status} tag={run.tag} />
            : run.report ? <><Markdown text={run.report} />{native && (native.lastOperation || native.availability !== 'addressable') && <Text style={styles.ended}>{run.status.label}</Text>}</>
            : <Text style={[styles.ended, run.state === 'failed' && { color: theme.failed }]}>{run.status.label}</Text>}
        </View>
        {native?.interactions?.filter(item => item.executionId === native.execution?.id).map(item => item.kind === 'approval' || item.kind === 'question' ? <RequestCard key={`${native.id}:${item.executionId}:${item.requestId}`} scope={{ machineKey: machine, sessionId }}
          native={{ agentId: native.id, executionId: item.executionId, disabled: !controls?.interactions.some(current => current.requestId === item.requestId) }}
          request={item.kind === 'approval' ? { kind: 'approval', runId: item.executionId, requestId: item.requestId, title: nativeInteractionLabel(item) }
            : { kind: 'question', runId: item.executionId, question: { requestId: item.requestId, title: item.title, questions: item.questions ?? [] } }} /> : null)}
        {native && <RequestRecovery nativeAgent={native.id} scope={{ machineKey: machine, sessionId }} />}
      </> : loading ? <LoadingState label="Loading run" /> : <StateView message="This run is no longer in its session" />}
    </ScrollView>
    {run && harness && <KeyboardStickyView offset={{ closed: 0, opened: floatBottom(insets) - space.bottom }}><View style={[styles.footer, { paddingBottom: floatBottom(insets) }]}>
      {native ? <NativeRunComposer key={native.id} agent={native} machine={machine} sessionId={sessionId} ready={ready} harness={harness} {...(model ? { model } : {})} {...(level ? { level } : {})} />
        : <RuntimePill harness={harness} {...(model ? { model } : {})} />}
    </View></KeyboardStickyView>}
    <HeaderBand>
      <View style={styles.identity}>
        <View style={styles.tile}><Mascot mascot={run?.mascot} size={Math.round(TILE * 0.46)} animated={working} /></View>
        <View style={styles.titles}>
          <Text accessibilityRole="header" numberOfLines={1} style={styles.title}>{run?.name ?? ''}</Text>
          <View style={styles.subtitle}>
            <Icon name="parent" size={font.meta} color={theme.textTertiary} />
            <Text numberOfLines={1} style={styles.subtitleText}>{parent}</Text>
          </View>
        </View>
      </View>
    </HeaderBand>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  screen: { flex: 1, backgroundColor: theme.bg },
  content: { paddingHorizontal: TRANSCRIPT_GUTTER, paddingBottom: space.md, gap: TURN_SPACE },
  // The chat's composer-band inset (`ChatScreen` dock) around the run's runtime footer.
  footer: { paddingHorizontal: 12 },
  brief: { alignSelf: 'flex-start', maxWidth: '86%', gap: 6 },
  briefText: { color: theme.text, fontSize: font.body, lineHeight: lineHeight.bubble },
  turn: { gap: 10 },
  // How a run ended without a report: one quiet line (mockup `.stopped`).
  ended: { color: theme.textTertiary, fontSize: font.meta },
  // `ChatHeader`'s identity and agent tile.
  identity: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 11 },
  tile: { width: TILE, height: TILE, borderRadius: radius.md, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.fillHover },
  titles: { flex: 1, minWidth: 0, gap: 2 },
  title: { color: theme.text, fontSize: font.chatTitle, fontWeight: '600', letterSpacing: -0.1 },
  subtitle: { flexDirection: 'row', alignItems: 'center', gap: 5, minWidth: 0 },
  subtitleText: { color: theme.textTertiary, fontSize: font.meta, flexShrink: 1 },
});
