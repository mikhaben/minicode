import { useState, type ReactNode } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import type { ActivityStep } from '@minicode/core';
import type { ActivityBatch, AgentStatusView, LiveActivity } from '@minicode/minibot';
import { AgentStatus } from '../ui/AgentStatus';
import { Icon, type IconName } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';

const icons: Record<ActivityStep['kind'], IconName> = { read: 'file-text', search: 'search', edit: 'pencil', run: 'terminal', web: 'globe', agent: 'git-branch', thinking: 'brain', other: 'circle-help' };

export function RecordedDetail({ text }: { text: string }) {
  return <Text selectable style={styles.detailText}>{text}</Text>;
}

/** A step's row: one truncated line; a command's row or one with detail opens to the full title and the detail. */
function Step({ step }: { step: ActivityStep }) {
  const [open, setOpen] = useState(false);
  const expandable = !!step.detail || step.kind === 'run';
  const row = <><Icon name={icons[step.kind]} size={15} color={step.failed ? colors.attn : colors.ink3} /><Text numberOfLines={open ? undefined : 1} style={[styles.stepTitle, step.kind === 'run' && styles.mono, step.active && styles.now]}>{step.title}</Text>{step.failed && <Text style={styles.failed}>Failed</Text>}{expandable && <View style={open && styles.turned}><Icon name="chevron-right" size={15} color={colors.ink3} /></View>}</>;
  return <View>
    {expandable ? <Pressable accessibilityRole="button" accessibilityLabel={step.failed ? `${step.title}, failed` : step.title} accessibilityState={{ expanded: open }} onPress={() => setOpen(!open)} style={[styles.step, open && styles.stepOpen]}>{row}</Pressable> : <View style={styles.step}>{row}</View>}
    {open && step.detail && <ScrollView style={styles.detail} nestedScrollEnabled accessibilityLabel={`${step.title} details`}><RecordedDetail text={step.detail} /></ScrollView>}
  </View>;
}
const Steps = ({ steps }: { steps: readonly ActivityStep[] }) => <View style={styles.steps}>{steps.map(step => <Step key={step.id} step={step} />)}</View>;

/** A settled batch of work, folded to its summary until opened (owner pick 5C). */
export function Batch({ batch }: { batch: ActivityBatch }) {
  const [open, setOpen] = useState(false);
  return <View style={[styles.batch, open && styles.opened]}>
    <Pressable accessibilityRole="button" accessibilityLabel={batch.summary} accessibilityState={{ expanded: open }} onPress={() => setOpen(!open)} style={styles.summary}>
      {batch.failed && <Icon name="circle-alert" size={15} color={colors.attn} />}<Text numberOfLines={1} style={[styles.summaryText, batch.failed && { color: colors.attn }]}>{batch.summary}</Text>
      <View style={open && styles.turned}><Icon name="chevron-right" size={15} color={batch.failed ? colors.attn : colors.ink3} /></View>
    </Pressable>
    {open && <Steps steps={batch.steps} />}
  </View>;
}

/** The work in flight: the agent's face and what it is doing in a bubble, its steps behind the chevron (owner pick 5C). */
export function LiveBatch({ live, face, view, scope }: { live?: LiveActivity; face: ReactNode; view: AgentStatusView; scope?: object }) {
  const [open, setOpen] = useState(false);
  return <View style={[styles.batch, open && styles.opened]}>
    <View style={styles.bubble}>{face}<AgentStatus view={view} size="line" scope={scope} action={!!live?.steps.length && <Pressable accessibilityRole="button" accessibilityLabel="Show steps" accessibilityState={{ expanded: open }} hitSlop={8} onPress={() => setOpen(!open)} style={[styles.peek, open && styles.turned]}><Icon name="chevron-right" size={14} color={colors.ink3} /></Pressable>} /></View>
    {open && !!live?.steps.length && <Steps steps={live.steps} />}
  </View>;
}

// The desktop's Activity.css values; rows keep the phone's 44 pt touch height.
const styles = themed(() => StyleSheet.create({
  batch: { alignSelf: 'flex-start', maxWidth: '100%', gap: 2 },
  opened: { alignSelf: 'stretch' },
  summary: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 44, marginLeft: -8, paddingHorizontal: 8, borderRadius: 12 },
  summaryText: { ...type.meta, flexShrink: 1, color: colors.ink3 },
  turned: { transform: [{ rotate: '90deg' }] },
  bubble: { flexDirection: 'row', alignItems: 'center', gap: 8, padding: 8, borderRadius: 24, borderBottomLeftRadius: 8, backgroundColor: colors.bot },
  peek: { width: 28, height: 28, borderRadius: 14, alignItems: 'center', justifyContent: 'center' },
  steps: { marginTop: 2, marginBottom: 8 },
  step: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 44, paddingHorizontal: 8, borderRadius: 12 },
  stepOpen: { alignItems: 'flex-start', paddingVertical: 8 },
  stepTitle: { ...type.body, fontSize: 13.5, flex: 1, color: colors.ink2 },
  mono: { fontFamily: 'IBMPlexMono-Regular', fontSize: 12.5 },
  now: { color: colors.ink },
  failed: { ...type.meta, fontFamily: 'Inter-SemiBold', fontSize: 12, color: colors.attn },
  // Under the step's title: past the row's 8 pt padding, its 15 pt icon and their 8 pt gap.
  detail: { maxHeight: 200, marginTop: 2, marginRight: 8, marginBottom: 8, marginLeft: 31, paddingVertical: 8, paddingHorizontal: 12, borderRadius: 12, backgroundColor: colors.sunk },
  detailText: { ...type.mono, fontSize: 12, lineHeight: 18.6 },
}));
