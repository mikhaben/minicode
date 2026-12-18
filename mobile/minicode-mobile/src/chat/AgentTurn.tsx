import { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { compactionLine, stoppedBeforeSending, wakeLine } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { Caret } from '../motion/Caret';
import { feedOrbState } from '../orb/feedOrb';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { TurnAgents } from './AgentRows';
import { EndLine, type TurnOrb } from './EndOrb';
import { FailedCard } from './FailedCard';
import { FeedDivider } from './FeedDivider';
import { Markdown } from './Markdown';
import { NoticeCard } from './NoticeCard';
import { ImagePart, TasksPart, VisualPart } from './ReplyParts';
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


export const AgentTurn = memo(function AgentTurn({ turn, noteId, inStepWith }: { turn: AgentTurnView; noteId?: string; inStepWith?: string }) {
  const styles = useStyles(makeStyles);
  const running = turn.state === 'running';
  const compaction = turn.compact && turn.user && !turn.continuation ? compactionLine(turn.user, running) : undefined;
  const notSent = stoppedBeforeSending(turn.user?.turn);
  const orb: TurnOrb | undefined = inStepWith !== undefined && !running && !turn.continues && !turn.background && !notSent
    ? { state: feedOrbState(turn, turnStatus(turn)), inStepWith } : undefined;
  const ended = orb?.state === 'stopped' || orb?.state === 'interrupted' ? orb : undefined;
  const waiting = turn.request && !(turn.request.kind === 'approval' && turn.request.decided) ? turn.request : undefined;
  const request = turn.requestOpen ? undefined : waiting;
  const parts = <View style={styles.parts}>
    {turn.parts.map(part => <Part key={part.id} part={part} />)}
    {turn.streaming && <Caret />}
  </View>;
  return <View style={styles.turn}>
    {compaction && <FeedDivider testID="compaction">{compaction}</FeedDivider>}
    {turn.wake && !turn.continuation && <Text testID="wake" numberOfLines={1} style={styles.wake}>{wakeLine(turn.wake)}</Text>}
    {turn.parts.length > 0 && selectableMessage(parts)}
    <TurnAgents turnId={turn.id} />
    {!turn.continues && <>
      {turn.notices && <TurnNotices notices={turn.notices} />}
      {request && <RequestCard request={request} />}
      {turn.authRequired && <NoticeCard harness={turn.harness} />}
      {turn.limit && <UsageLimitCard limit={turn.limit} harness={turn.harness} />}
      {(turn.error || notSent) && <FailedCard turn={turn} {...(orb && turn.state === 'failed' ? { orb } : {})} />}
      {turn.state !== 'running' && <TurnFooter turn={turn} noteId={noteId} {...(orb && !ended && turn.state !== 'failed' ? { orb } : {})} />}
      {ended && <EndLine orb={ended} word={ended.state === 'interrupted' ? 'Interrupted' : 'Stopped'} />}
    </>}
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  turn: { gap: 10 },
  parts: { gap: 10 },
  wake: { color: theme.textTertiary, fontSize: font.meta },
});
