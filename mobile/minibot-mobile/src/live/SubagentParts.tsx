import { useMemo, type ReactNode } from 'react';
import { Platform, Pressable, StyleSheet, Text, View, type TextProps } from 'react-native';
import { UITextView } from '@bsky.app/react-native-uitextview';
import { sentLinkContent, textViewAccessibility, useFeedLinkAppearance, useSentLinkRuns } from '@minicode/ui-native';
import type { SessionRef } from '@minicode/client';
import { harnessTitle, subagentModelName } from '@minicode/core';
import { subagentSummary, type AgentStatusView, type SubagentRow } from '@minicode/minibot';
import { useAgentStatus, useMinibotSource, useReadAgentStatus } from '@minicode/minibot/react';
import { StackActions, type StackActionType } from '@react-navigation/native';
import { liveModals } from '../modals/modals';
import { useLiveNavigation, type LiveRoutes } from './runtime';
import { FaceGlyph } from '../ui/FaceGlyph';
import { ProviderMark } from '../ui/ProviderMark';
import { Icon } from '../ui/Icon';
import { AgentStatus } from '../ui/AgentStatus';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';

export function SubagentFace({ row, size = 32, view = row.view, settled = false }: { row: SubagentRow; size?: number; view?: AgentStatusView; settled?: boolean }) {
  const tone = settled ? 'quiet' : view.tone;
  return row.face.kind === 'session' ? <FaceGlyph size={size} shapeId={row.face.mascot.shape} color={row.face.mascot.color} stateTone={tone} /> : <FaceGlyph size={size} shapeId="squircle" color={colors.sunk2} eyeColor={colors.ink} stateTone={tone} />;
}
export function useSubagentStatus(target: SessionRef, row: SubagentRow) {
  const source = useMinibotSource(), environmentId = target.environmentId, id = row.id;
  const scope = useMemo(() => ({ source, environmentId, id }), [source, environmentId, id]);
  const followed = useAgentStatus({ target: row.kind === 'agent' ? { environmentId: target.environmentId, sessionId: row.sessionId } : null, row: row.kind === 'agent' ? row.fields : {} });
  return { ...(row.kind === 'agent' ? followed : { view: row.view, model: row.model }), scope, settled: row.kind === 'agent' && (followed.read.kind === 'stale' || followed.read.kind === 'error') };
}
/** Opens a sub-agent on its own page: an agent's session as a conversation, a built-in run as its run page. */
export function openSubagent(navigation: { dispatch(action: StackActionType): void }, target: SessionRef, row: SubagentRow) {
  if (row.kind === 'builtin') navigation.dispatch(StackActions.push('SubagentRun', { ...target, runId: row.id } satisfies LiveRoutes['SubagentRun']));
  else if (!row.deleted) navigation.dispatch(StackActions.push('Conversation', { environmentId: target.environmentId, sessionId: row.sessionId } satisfies LiveRoutes['Conversation']));
}
export function SubagentsPill({ target, rows, enabled = true }: { target: SessionRef; rows: readonly SubagentRow[]; enabled?: boolean }) {
  const summary = subagentSummary(rows);
  return summary.lead ? <LeadPill target={target} rows={rows} lead={summary.lead} enabled={enabled} /> : null;
}
function LeadPill({ target, rows, lead, enabled }: { target: SessionRef; rows: readonly SubagentRow[]; lead: SubagentRow; enabled: boolean }) {
  const summary = subagentSummary(rows), { view, scope, settled } = useSubagentStatus(target, lead), navigation = useLiveNavigation();
  return <Pressable accessibilityRole="button" accessibilityLabel={`Sub-agents, ${summary.count}, ${view.work.label}${view.tag ? ` · ${view.tag}` : ''}`} style={[styles.pill, summary.attention && styles.attention]} onPress={() => {
    void liveModals.openUntilClosed('subagents', { target }).then(chosen => { if (chosen) openSubagent(navigation, target, chosen.open); });
  }}>
    <View style={styles.stack}>{summary.faces.map((row, index) => <View key={row.id} style={[styles.stacked, index > 0 && styles.overlap]}>{row.id === lead.id ? <SubagentFace row={row} size={20} view={view} settled={settled || !enabled} /> : <StackedFace environmentId={target.environmentId} row={row} settled={settled || !enabled} />}</View>)}</View>
    <Text style={styles.count}>{summary.count} sub-agent{summary.count === 1 ? '' : 's'}</Text>
    <Text style={styles.pillPart}>·</Text><AgentStatus view={view} size="line" scope={scope} settled={settled || !enabled} />
    <Icon name="chevron-right" size={14} color={colors.ink3} />
  </Pressable>;
}
function StackedFace({ environmentId, row, settled }: { environmentId: string; row: SubagentRow; settled: boolean }) {
  const view = useReadAgentStatus(row.view, row.kind === 'agent' ? row.fields : {}, row.kind === 'agent' ? { environmentId, sessionId: row.sessionId } : null);
  return <SubagentFace row={row} size={20} view={row.kind === 'agent' ? view : row.view} settled={settled} />;
}
/** What an agent was asked, under the face and name of the session that asked (round-6 opened run). */
export function Asked({ face, name, text, actions }: { face: ReactNode; name: string; text: string; actions?: Pick<TextProps, 'accessibilityActions' | 'onAccessibilityAction'> }) {
  return <View style={styles.brief}><View style={styles.from}>{face}<Text style={styles.fromText}>{name} asked</Text></View><SentText text={text} actions={actions} style={styles.briefText} /></View>;
}
export function SentText({ text, actions, style, ink = colors.ink }: { text: string; actions?: Pick<TextProps, 'accessibilityActions' | 'onAccessibilityAction'>; style: TextProps['style']; ink?: string }) {
  const [runs] = useSentLinkRuns(useMemo(() => [text], [text]));
  const feed = useFeedLinkAppearance() !== undefined;
  const content = feed ? sentLinkContent(runs, UITextView, styles.link, ink) : text;
  return <UITextView selectable uiTextView {...textViewAccessibility(content, 'text', actions)} style={style}>{content}</UITextView>;
}
export function SubagentRuntime({ harness, model, effort, stop }: { harness: string; model?: string; effort?: string; stop?: { disabled: boolean; onPress(): void } }) {
  return <View style={styles.foot}><View style={styles.runtime}><ProviderMark id={harness} size={16} /><Text numberOfLines={1} style={styles.runtimeText}>{[harnessTitle(harness), subagentModelName(model, []), effort && effort[0].toUpperCase() + effort.slice(1)].filter(Boolean).join(' · ')}</Text>
    {stop && <Pressable accessibilityRole="button" accessibilityLabel="Stop" disabled={stop.disabled} accessibilityState={{ disabled: stop.disabled }} style={[styles.stop, stop.disabled && styles.disabled]} onPress={stop.onPress}><Icon name="square" size={15} color={colors.canvas} fill={colors.canvas} /></Pressable>}
  </View></View>;
}

// Round-6 sa.css and the desktop's Subagents.css: the phone pill, brief and runtime foot; Android targets use 48dp.
const styles = themed(() => StyleSheet.create({
  link: { textDecorationLine: 'underline' },
  pill: { alignSelf: 'flex-start', maxWidth: '100%', minHeight: Platform.OS === 'android' ? 48 : 44, marginTop: 2, borderRadius: 999, paddingLeft: 8, paddingRight: 12, gap: 8, flexDirection: 'row', alignItems: 'center', backgroundColor: colors.surface, borderWidth: 1, borderColor: colors.line },
  attention: { borderColor: `${colors.attn}73` },
  stack: { flexDirection: 'row' },
  stacked: { borderRadius: 999, backgroundColor: colors.surface },
  overlap: { marginLeft: -9 },
  count: { ...type.label, fontSize: 13.5 },
  pillPart: { ...type.meta, fontSize: 13.5, flexShrink: 1 },
  foot: { paddingHorizontal: 14, paddingTop: 8, paddingBottom: 12 },
  runtime: { alignSelf: 'flex-start', maxWidth: '100%', flexDirection: 'row', alignItems: 'center', minHeight: 48, paddingLeft: 14, paddingRight: 5, gap: 10, borderRadius: 999, backgroundColor: colors.surface, borderWidth: 1, borderColor: colors.line },
  runtimeText: { ...type.meta, color: colors.ink2, fontSize: 13.5, flexShrink: 1, paddingRight: 9 },
  stop: { width: 38, height: 38, borderRadius: 999, backgroundColor: colors.ink, alignItems: 'center', justifyContent: 'center' },
  disabled: { opacity: 0.35 },
  brief: { paddingVertical: 12, paddingHorizontal: 16, backgroundColor: colors.surface, borderRadius: 20, borderBottomLeftRadius: 8, gap: 8 },
  briefText: { ...type.body, fontSize: 14.5 },
  from: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  fromText: { ...type.meta, fontFamily: 'Inter-SemiBold' },
}));
