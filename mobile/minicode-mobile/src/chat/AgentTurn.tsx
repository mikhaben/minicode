import { Fragment, memo, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { compactionLine, isAutomaticCompactionFailure, stoppedBeforeSending, turnFoot, wakeLine } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useClock } from '@minicode/ui-native';
import { Caret } from '../motion/Caret';
import { feedOrbState } from '../orb/feedOrb';
import { font, lineHeight, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { TurnAgents } from './AgentRows';
import { AnsweredQuestionRow, StickyAnswersBefore } from './AnsweredQuestion';
import { questionPlace } from './answeredQuestions';
import { EndLine, type TurnOrb } from './EndOrb';
import { FailedCard } from './FailedCard';
import { FeedDivider } from './FeedDivider';
import { FEED_GAP } from './feedSpace';
import { Markdown } from './Markdown';
import { NoticeCard } from './NoticeCard';
import { ImagePart, TasksPart, VisualPart } from './ReplyParts';
import { replyPresentation } from './replyPresentation';
import { RequestCard } from './RequestCard';
import { selectableMessage } from './MessageText';
import { TurnFooter } from './TurnFooter';
import { TurnNotices } from './TurnNotices';
import { turnStatus, type AgentTurnView, type ReplyPart } from './turns';
import { UsageLimitCard } from './UsageLimitCard';


function Part({ part }: { part: ReplyPart }) {
  switch (part.kind) {
    case 'markdown': return <Markdown text={part.text} streaming={part.streaming} />;
    case 'tasks': return <TasksPart block={part.block} />;
    case 'image': return <ImagePart block={part.block} />;
    case 'visual': return <VisualPart block={part.block} />;
  }
}


const UPDATES_REACH = (size.hit - lineHeight.meta) / 2;

export const AgentTurn = memo(function AgentTurn({ turn, noteId, inStepWith }: { turn: AgentTurnView; noteId?: string; inStepWith?: string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [updatesOpen, setUpdatesOpen] = useState(false);
  const running = turn.state === 'running';
  const compaction = turn.compact && turn.user && !turn.continuation ? compactionLine(turn.user, running) : undefined;
  const quietFailure = !!turn.user && isAutomaticCompactionFailure(turn.user);
  const notSent = stoppedBeforeSending(turn.user?.turn);
  const orb: TurnOrb | undefined = inStepWith !== undefined && !running && !turn.continues && !turn.background && !notSent
    ? { state: feedOrbState(turn, turnStatus(turn)), inStepWith } : undefined;
  const ended = orb?.state === 'stopped' || orb?.state === 'interrupted' ? orb : undefined;
  const waiting = turn.request && !(turn.request.kind === 'approval' && turn.request.decided) ? turn.request : undefined;
  const request = turn.requestOpen ? undefined : waiting;
  const { parts, earlier, copyText } = replyPresentation(turn);
  const worked = turnFoot(turn, useClock());
  const toggleUpdates = () => setUpdatesOpen(open => !open);
  const updatesLabel = updatesOpen ? 'Hide earlier updates' : 'Show earlier updates';
  const details = updatesOpen && earlier.length > 0 && selectableMessage(<View style={styles.parts}>
    {earlier.map(part => <Part key={part.id} part={part} />)}
  </View>);
  const hasAnswers = parts.some(part => part.kind === 'answer' || part.kind === 'delivered');
  const reply = <View style={styles.parts}>
    {parts.map(part => {
      if (part.kind === 'delivered') return <StickyAnswersBefore key={part.id} anchor={questionPlace(part.id)} />;
      if (part.kind === 'answer') return <Fragment key={part.id}><StickyAnswersBefore anchor={questionPlace(part.id)} /><AnsweredQuestionRow answer={part.answer} /></Fragment>;
      const content = <Part key={part.id} part={part} />;
      return hasAnswers ? <Fragment key={part.id}>{selectableMessage(content)}</Fragment> : content;
    })}
    {turn.streaming && <Caret />}
  </View>;
  return <View style={styles.turn}>
    {compaction && <FeedDivider testID="compaction" failed={quietFailure}>{compaction}</FeedDivider>}
    {turn.wake && !turn.continuation && <Text testID="wake" numberOfLines={1} style={styles.wake}>{wakeLine(turn.wake)}</Text>}
    {!worked && earlier.length > 0 && <>
      <Pressable accessibilityRole="button" accessibilityLabel={updatesLabel}
        accessibilityState={{ expanded: updatesOpen }} hitSlop={UPDATES_REACH} onPress={toggleUpdates} style={styles.updates}>
        <Icon name={updatesOpen ? 'up' : 'down'} size={16} color={theme.textTertiary} />
        <Text style={styles.wake}>Earlier updates</Text>
      </Pressable>
      {details}
    </>}
    {parts.length > 0 && (hasAnswers ? reply : selectableMessage(reply))}
    <TurnAgents turnId={turn.id} />
    {!turn.continues && <>
      {turn.notices && <TurnNotices notices={turn.notices} />}
      {request && <RequestCard request={request} />}
      {turn.authRequired && <NoticeCard harness={turn.harness} />}
      {turn.limit && <UsageLimitCard limit={turn.limit} harness={turn.harness} />}
      {(turn.error || notSent) && !quietFailure && <FailedCard turn={turn} {...(orb && turn.state === 'failed' ? { orb } : {})} />}
      {worked && <TurnFooter turn={turn} foot={worked} copyText={copyText} noteId={noteId}
        history={earlier.length ? { expanded: updatesOpen, label: updatesLabel, toggle: toggleUpdates } : undefined}
        {...(orb && !ended && turn.state !== 'failed' ? { orb } : {})} />}
      {worked && details}
      {ended && <EndLine orb={ended} word={ended.state === 'interrupted' ? 'Interrupted' : 'Stopped'} />}
    </>}
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  turn: { gap: FEED_GAP.related },
  parts: { gap: FEED_GAP.related },
  updates: { flexDirection: 'row', alignItems: 'center', alignSelf: 'flex-start', gap: 6, marginBottom: FEED_GAP.label - FEED_GAP.related },
  wake: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta },
});
