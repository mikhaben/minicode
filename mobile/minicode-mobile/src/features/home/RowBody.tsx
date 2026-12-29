import { memo, useCallback, useSyncExternalStore, type ReactNode } from 'react';
import { StyleSheet, Text, View, type DimensionValue } from 'react-native';
import { formatRelative, sessionDisplayTitle, sessionRowIndicator, type HarnessId, type SessionRowIndicator, type SessionRowStatus, type SessionRow } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { font } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { subscribeSeconds } from '../../motion/clock';
import { Icon } from '../../ui/Icon';
import { STATUS_LABEL, StatusDot } from '../../ui/StatusDot';
import { MachineMark } from '../../ui/MachineMark';


/** A grouped or flat row's top and bottom padding (owner, 2026-10-19: between the 54 pt and 38 pt rows); Archived's list starts this much above the page's content line. */
export const SESSION_ROW_PADDING = 12;


export function rowTitle(session: Pick<SessionRow, 'title' | 'harness'>): string {
  return sessionDisplayTitle(session.title, session.harness as HarnessId) || 'Untitled';
}

/** Compact age on the shared 1 Hz clock; re-renders only when its text changes (PC-9). */
const Ago = memo(function Ago({ at, style }: { at: number; style: object }) {
  const subscribe = useCallback((listener: () => void) => subscribeSeconds(() => listener()), []);
  const text = useSyncExternalStore(subscribe, () => formatRelative(at, Date.now()));
  return <Text style={style}>{text}</Text>;
});

/** What waits in a row that needs you, on its own line under the title: its own wait, else an agent's (`waiting`). */
function Preview({ prompt }: { prompt: string }) {
  const styles = useStyles(makeStyles);
  return <Text numberOfLines={1} style={styles.preview}>{prompt}</Text>;
}

export function rowWaitingPrompt(session: SessionRow, waiting?: string): string {
  const own = session.needsInput ? session.attention?.title : session.openAsk?.title;
  return own || waiting || 'Waiting for you';
}

const TIME: SessionRowIndicator = { kind: 'time' };
type HomeIndicator = SessionRowIndicator | { kind: 'scheduled'; label: string };

/** A row's indicator: `status` covers its agents, and `agentsRunning` adds to the harness's own subagents. */
export function rowIndicator(session: SessionRow, status: SessionRowStatus, agentsRunning = 0): HomeIndicator {
  if (session.scheduledResumeAt != null && !session.archived && !session.parentSessionId && session.status !== 'running') {
    return { kind: 'scheduled', label: STATUS_LABEL.scheduled };
  }
  if (status === 'background' && agentsRunning > 0 && !(session.runningSubagents ?? 0)) {
    return { kind: 'background', label: `${agentsRunning} background` };
  }
  if (status === 'failed' && !(session.runningSubagents ?? 0)) {
    return { kind: 'failed', label: 'Failed' };
  }
  if (status === 'sending' && !(session.runningSubagents ?? 0)) {
    return { kind: 'sending', label: 'Sending' };
  }
  const indicator = sessionRowIndicator(status, agentsRunning + (session.runningSubagents ?? 0), session);
  return indicator.kind === 'time' ? indicator : { ...indicator, label: withoutTrailingDots(indicator.label) };
}

export function withoutTrailingDots(label: string): string {
  return label.replace(/[.\u2026]+$/, '');
}

export function RowLine({ title, below, trail, trailMaxWidth }: { title: string; below?: ReactNode; trail: ReactNode; trailMaxWidth?: DimensionValue }) {
  const styles = useStyles(makeStyles);
  return <View testID="row-body" style={styles.r2}>
    <View style={styles.middle}>
      <Text numberOfLines={1} style={styles.title2}>{title}</Text>
      {below}
    </View>
    <View testID="row-status" style={[styles.end, trailMaxWidth !== undefined && { maxWidth: trailMaxWidth }]}>{trail}</View>
  </View>;
}

/**
 * The row's trailing side: the automation and reminder glyphs, then its indicator, which takes the
 * place of its time since its last change (core `sessionRowIndicator`, as the desktop's list).
 */
function Trail({ session, reminder, indicator }: { session: SessionRow; reminder: boolean; indicator: HomeIndicator }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <>
    {session.automationId && <View accessible accessibilityLabel="Started by an automation"><Icon name="automation" size={font.meta} color={theme.textFaint} /></View>}
    {reminder && <View accessible accessibilityLabel="Reminder set"><Icon name="bell" size={font.meta} color={theme.textFaint} /></View>}
    {indicator.kind === 'time' ? <Ago at={session.updatedAt} style={styles.time} />
      : indicator.kind === 'draft' ? <View style={styles.draft}>
        <View testID="draft-mark"><Icon name="dashed" size={14} strokeWidth={1.75} color={theme.textTertiary} /></View>
        <Text style={styles.draftLabel}>{indicator.label}</Text>
      </View>
      : indicator.kind === 'scheduled' ? <StatusDot status="scheduled" />
      : <StatusDot status={indicator.kind} label={indicator.label} />}
  </>;
}

/**
 * A home row's content (mockup `r2`, app.js:190-197, root D27): title, the waiting line when there
 * is one, and its status or else its time. Cached summaries paint before any connection. A `plain`
 * row (Archived) has no status: no dot or waiting line. A session an automation started shows the
 * Zap glyph (D81, D82). No row shows a branch. A parent's `status` and `waiting` line cover its
 * agents (D237), and `agentsRunning` counts those it started that run, which with the harness's own
 * subagents its working status names.
 */
export function RowBody({ session, status, waiting, agentsRunning = 0, reminder, plain = false, machine }: {
  session: SessionRow; status: SessionRowStatus; waiting?: string; agentsRunning?: number; reminder: boolean; plain?: boolean; machine?: string;
}) {
  const indicator = plain ? TIME : rowIndicator(session, status, agentsRunning);
  return <RowLine title={rowTitle(session)}
    below={!plain && status === 'needs' && <Preview prompt={rowWaitingPrompt(session, waiting)} />}
    trail={<>{machine !== undefined && <MachineMark machine={machine} />}<Trail session={session} reminder={reminder} indicator={indicator} /></>} />;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  r2: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingVertical: SESSION_ROW_PADDING, paddingLeft: 12, paddingRight: 12 },
  middle: { flex: 1, minWidth: 0, gap: 3 },
  end: { marginLeft: 'auto', flexDirection: 'row', alignItems: 'center', gap: 6 },
  title2: { color: theme.text, fontSize: font.rowTitleSmall, fontWeight: '500' },
  preview: { flexShrink: 1, color: theme.textSecondary, fontSize: font.meta },
  time: { color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  /** The desktop's draft mark (CircleDashed, stroke 1.75, content at 55%, token `textTertiary`) at the iOS marks' 14 pt (StatusDot). */
  draft: { flexDirection: 'row', alignItems: 'center', gap: 4 },
  draftLabel: { color: theme.textTertiary, fontSize: font.meta },
});
