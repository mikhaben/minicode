import { useMemo, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import type { ReadState, SessionRef } from '@minicode/client';
import { subagentPanel, type SubagentRow } from '@minicode/minibot';
import type { ModalContentProps } from '@minicode/modals';
import type { LiveModalDefs } from '../modals/modals';
import { Sheet } from '../modals/Sheet';
import { FaceGlyph } from '../ui/FaceGlyph';
import { Icon } from '../ui/Icon';
import { AgentStatus } from '../ui/AgentStatus';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { useMini } from './Chrome';
import { useLease, useMachineOpen, useRuntime, useShownOffline } from './runtime';
import { SubagentFace, useSubagentStatus } from './SubagentParts';

function retained<T>(state: ReadState<T>) { return state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined; }
function Row({ target, row, enabled, onOpen }: { target: SessionRef; row: SubagentRow; enabled: boolean; onOpen(): void }) {
  const { view, scope, settled } = useSubagentStatus(target, row), disabled = row.kind === 'agent' && row.deleted;
  const reason = view.tone === 'failed' ? row.reason : undefined;
  return <Pressable accessibilityRole="button" accessibilityLabel={`${row.title}, ${view.work.label}${view.tag ? ` · ${view.tag}` : ''}${reason ? `, ${reason}` : ''}`} accessibilityState={{ disabled }} disabled={disabled} onPress={onOpen} style={styles.row}>
    <SubagentFace row={row} view={view} settled={settled || !enabled} /><View style={styles.rowText}><Text numberOfLines={1} style={styles.rowTitle}>{row.title}</Text>
      <View style={styles.statusLine}><AgentStatus view={view} size="line" scope={scope} settled={settled || !enabled} />{reason && <Text testID={`subagent-reason-${row.id}`} numberOfLines={1} style={styles.reason}>{reason.split('\n')[0]!.trim()}</Text>}</View></View>
  </Pressable>;
}
/** The session's sub-agents; a row opens its sub-agent on its own page. */
export function SubagentsSheet({ target, resolve }: ModalContentProps<LiveModalDefs['subagents']> & LiveModalDefs['subagents']['props']) {
  const { source } = useRuntime(), online = useMachineOpen(target.environmentId);
  const session = useLease(useMemo(() => source.client.sessions.acquire(target, { view: 'chat', retention: 'transient' }), [source, target]));
  const watched = useLease(useMemo(() => source.client.agents.acquire(target), [source, target]));
  const mini = useMini(), home = retained(session);
  const panel = useMemo(() => home ? subagentPanel(home, retained(watched), undefined, [], { sessionId: mini.home?.sessionId, shape: mini.profile?.shape, color: mini.profile?.color }) : undefined, [home, watched, mini.home?.sessionId, mini.profile?.shape, mini.profile?.color]);
  const [earlier, setEarlier] = useState(false);
  const enabled = online && session.kind === 'live';
  const offline = useShownOffline(target.environmentId);
  function open(item: SubagentRow) { if (item.kind === 'builtin' || !item.deleted) resolve({ open: item }); }
  function rows(items: readonly SubagentRow[]) { return items.map(item => <Row key={item.id} target={target} row={item} enabled={enabled} onOpen={() => open(item)} />); }
  const notices = <>
    {!enabled && <Text accessibilityRole="alert" style={styles.notice}>Read only · {offline ? 'Machine offline' : 'Waiting for a live session'}</Text>}
    {session.kind === 'error' && <Text accessibilityRole="alert" style={styles.notice}>{session.message}</Text>}
    {watched.kind === 'error' && <Text accessibilityRole="alert" style={styles.notice}>{watched.message}</Text>}
  </>;
  return <View testID="subagents-sheet" style={styles.sheet}><Sheet title={panel?.count ? `Sub-agents · ${panel.count}` : 'Sub-agents'} toolbar={notices}><View style={styles.list}>
      {!!panel?.agents.length && <><Text style={styles.cap}>Agents</Text>{rows(panel.agents)}</>}
      {!!panel?.builtin.length && <><Text style={styles.cap}>Built-in</Text>{rows(panel.builtin)}</>}
      {!!panel?.earlier.length && <View><Pressable accessibilityRole="button" accessibilityLabel={`Earlier, ${panel.earlier.length}`} accessibilityState={{ expanded: earlier }} style={styles.earlierButton} onPress={() => setEarlier(!earlier)}><Icon name="history" size={15} color={colors.ink3} /><Text style={styles.earlierText}>Earlier · {panel.earlier.length}</Text><Icon name={earlier ? 'chevron-down' : 'chevron-right'} size={15} color={colors.ink3} /></Pressable>{earlier && rows(panel.earlier)}</View>}
      {(!panel || !panel.count) && <View style={styles.empty}><FaceGlyph size={44} color={colors.sunk2} /><Text style={styles.rowTitle}>{session.kind === 'loading' || watched.kind === 'loading' ? 'Loading sub-agents…' : 'No sub-agents yet'}</Text></View>}
  </View></Sheet></View>;
}

// Round-6 sa.css: phone sheet, rows and .face.helper; Android targets use 48dp.
const styles = themed(() => StyleSheet.create({
  sheet: { flex: 1, minHeight: 0 },
  list: { marginHorizontal: -6 }, cap: { ...type.meta, paddingTop: 10, paddingBottom: 4, paddingHorizontal: 12 },
  row: { flexDirection: 'row', gap: 12, alignItems: 'center', minHeight: 62, paddingVertical: 8, paddingHorizontal: 12, borderRadius: 18 },
  rowText: { flex: 1, minWidth: 0, gap: 2 }, rowTitle: { ...type.label, fontSize: 14.5 },
  statusLine: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0 }, reason: { ...type.meta, flex: 1, minWidth: 0, color: colors.ink3 },
  earlierButton: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 48, paddingHorizontal: 12 }, earlierText: { ...type.meta, flex: 1 },
  empty: { paddingVertical: 56, paddingHorizontal: 28, alignItems: 'center', gap: 12 }, notice: { ...type.meta, padding: 12 },
}));
