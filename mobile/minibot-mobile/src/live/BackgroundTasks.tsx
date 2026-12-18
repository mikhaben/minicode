import { useEffect, useMemo } from 'react';
import { Platform, Pressable, StyleSheet, Text } from 'react-native';
import type { ModalContentProps } from '@minicode/modals';
import { backgroundCommandRows, backgroundOutput, failureCopy, type BackgroundCommandRow } from '@minicode/minibot';
import type { LiveModalDefs } from '../modals/modals';
import { Sheet, SheetActions } from '../modals/Sheet';
import { AgentStatus } from '../ui/AgentStatus';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { RecordedDetail } from './Activity';
import { useLease, useRuntime } from './runtime';

export function BackgroundTask({ row, onOpen, settled = false }: { row: BackgroundCommandRow; onOpen(): void; settled?: boolean }) {
  return <Pressable testID={`background:${row.id}`} accessibilityRole="button" accessibilityLabel={`${row.title}, ${row.view.work.label}`} onPress={onOpen} style={styles.row}>
    <Icon name="terminal" size={15} color={colors.ink3} /><Text numberOfLines={1} style={styles.command}>{row.title}</Text><AgentStatus view={row.view} size="mark" settled={settled} /><Icon name="chevron-right" size={14} color={colors.ink3} />
  </Pressable>;
}

export function BackgroundOutputSheet({ source, target, blockId, title }: LiveModalDefs['background-output']['props'] & ModalContentProps<LiveModalDefs['background-output']>) {
  const runtime = useRuntime();
  const lease = useMemo(() => source.client.sessions.acquire(target, { view: 'full', retention: 'transient' }), [source, target]);
  const read = useLease(lease);
  const value = read.kind === 'live' || read.kind === 'stale' ? read.value : read.kind === 'error' ? read.previous : undefined;
  const detail = value ? backgroundOutput(value, blockId) : undefined;
  const row = value ? backgroundCommandRows(value.session.blocks ?? [], value.session.nativeAgents).find(item => item.id === blockId) : undefined;
  return <Sheet title="Recorded detail" toolbar={__DEV__ && runtime.synthetic && runtime.source === source && runtime.backgroundPreview && <Button small label="Advance recorded preview" variant="quiet" onPress={runtime.backgroundPreview.advance} />}>
      <Text selectable style={styles.detailTitle}>{title}</Text>
      {read.kind === 'loading' && <Text accessibilityRole="progressbar" style={type.meta}>Loading recorded detail…</Text>}
      {read.kind === 'error' && <Text accessibilityRole="alert" style={styles.error}>{failureCopy(read.message).title} · {failureCopy(read.message).detail}</Text>}
      {read.kind === 'stale' && <Text accessibilityRole="alert" style={type.meta}>{read.cause === 'saved' ? 'Saved detail · Read only' : read.cause === 'offline' ? 'Offline · Recorded detail' : 'Refreshing recorded detail…'}</Text>}
      {(read.kind === 'missing' || (value && !detail)) && <Text style={type.meta}>Recorded step is unavailable.</Text>}
      {detail && <>{row && <AgentStatus view={row.view} settled={read.kind !== 'live'} size="line" />}
        {!!detail.detail && <RecordedDetail text={detail.detail} />}
        {!detail.hasOutput && <Text style={type.meta}>No recorded output.</Text>}
      </>}
  </Sheet>;
}

export function BackgroundStopDialog({ source, target, onConfirm, resolve }: LiveModalDefs['background-stop']['props'] & ModalContentProps<LiveModalDefs['background-stop']>) {
  const state = useLease(useMemo(() => source.backgroundStops.acquire(target), [source, target]));
  useEffect(() => { if (state.scope.kind !== 'idle-all') resolve(undefined); }, [state.scope.kind, resolve]);
  const stoppable = state.scope.kind === 'idle-all' && state.scope.work.agents.length + state.scope.work.commands.length > 0;
  return <Sheet title={state.title}>
    <Text selectable style={type.body}>{state.body}</Text>
    {state.error && <Text accessibilityRole="alert" style={styles.error}>{state.error}</Text>}
    <SheetActions>{stoppable && <Button label={state.action} variant="danger-solid" disabled={!state.confirmable} onPress={onConfirm} />}<Button label="Cancel" variant="quiet" onPress={() => resolve(undefined)} /></SheetActions>
  </Sheet>;
}

export function BackendErrorDialog({ message, resolve }: LiveModalDefs['backend-error']['props'] & ModalContentProps<LiveModalDefs['backend-error']>) {
  return <Sheet title="Backend session"><Text selectable accessibilityRole="alert" style={type.body}>{message}</Text><SheetActions><Button label="OK" variant="ink" onPress={() => resolve(undefined)} /></SheetActions></Sheet>;
}

const styles = themed(() => StyleSheet.create({
  // The desktop's .background-command (apps/minibot-pc/src/live/BackgroundTasks.css).
  row: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: Platform.OS === 'android' ? 48 : 44, marginVertical: 8, paddingHorizontal: 12, paddingVertical: 10, borderRadius: 12, borderWidth: 1, borderColor: colors.line },
  command: { ...type.mono, fontSize: 12.5, flex: 1, color: colors.ink2 },
  detailTitle: { ...type.mono, fontSize: 13, color: colors.ink },
  error: { ...type.body, color: colors.attn },
}));
