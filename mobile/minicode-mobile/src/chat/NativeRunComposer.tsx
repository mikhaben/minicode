import { useEffect, useRef } from 'react';
import { StyleSheet, View } from 'react-native';
import { nativeControls, nativeRunActions } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { NativeAgent } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { operationKey, type Operation } from '../data/commands';
import { useConnection, type MachineKey } from '../data/machines';
import { font, lineHeight, radius, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { KeyboardInput } from '../ui/KeyboardInput';
import { OperationView } from './OperationView';
import { RuntimePill } from './AgentRuntime';


/**
 * A native run's controls where a chat's composer would be: its text-only input, which keeps its
 * draft until the harness confirms acceptance, over the runtime pill that holds its Stop.
 */
export function NativeRunComposer({ agent, machine, sessionId, ready, harness, model, level }: {
  agent: NativeAgent; machine: MachineKey; sessionId: string; ready: boolean; harness: string; model?: string; level?: string;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { client, snapshot } = useClient();
  const online = useConnection(machine)?.status.kind === 'open';
  const controls = nativeControls(agent);
  const draftKey = operationKey(machine, `nativeDraft:${sessionId}:${agent.id}`);
  const key = operationKey(machine, `native:${sessionId}:${agent.id}:${agent.execution?.id}`);
  const draft = snapshot.drafts.get(draftKey);
  const text = draft?.text ?? '';
  const operation = snapshot.operations.get(key);
  const sent = useRef<{ commandId: string; revision: number } | undefined>(undefined);
  useEffect(() => {
    const observed = agent.lastOperation;
    if (!observed) return;
    if (sent.current && observed.operationId === sent.current.commandId && observed.admission === 'accepted') {
      if (client.getSnapshot().drafts.get(draftKey)?.revision === sent.current.revision) client.edit(draftKey, '');
      sent.current = undefined;
    }
    if (operation && 'command' in operation && operation.command.commandId === observed.operationId && (observed.admission === 'accepted' || observed.admission === 'refused')) client.abandon(key);
  }, [agent.lastOperation, client, draftKey, key, operation]);
  const { live, stop: showStop, message: showMessage } = nativeRunActions(agent);
  const busy = (current?: Operation) => current?.kind === 'pending' || (current?.kind === 'accepted' && agent.lastOperation?.operationId !== current.command.commandId);
  const unavailable = !ready || !online || controls.blocked !== undefined;
  const disabled = unavailable || busy(operation);
  const target = controls.steer ?? controls.start;
  const send = () => {
    const current = client.getSnapshot();
    const submitted = current.drafts.get(draftKey);
    const active = current.operations.get(key);
    if (unavailable || busy(active) || !target || !submitted?.text.trim()) return;
    if (active?.kind === 'uncertain') client.abandon(key);
    const commandId = crypto.randomUUID();
    sent.current = { commandId, revision: submitted.revision };
    void client.execute(key, 'sessions.nativeAgents.message', { sessionId, agentId: agent.id, executionId: target.executionId, intent: controls.steer ? 'steer' : 'start', text: submitted.text }, { machine, commandId });
  };
  return <>
    <OperationView operationKey={key} />
    {showMessage && <KeyboardInput accessibilityLabel="Message" multiline value={text} editable={ready && !!online && agent.availability === 'addressable'} onChangeText={value => client.edit(draftKey, value)}
      placeholder="Message" placeholderTextColor={theme.textTertiary} style={styles.input} />}
    {showMessage && <View style={styles.actions}>
      <View style={styles.send}><Button label={live ? 'Steer' : 'Send'} variant="primary" disabled={disabled || !target || !text.trim()} onPress={send} /></View>
    </View>}
    <RuntimePill harness={harness} {...(model ? { model } : {})} {...(level ? { level } : {})} {...(showStop ? { stop: { disabled: disabled || !controls.stop, onPress: () => {
      if (!disabled && controls.stop) {
        if (operation?.kind === 'uncertain') client.abandon(key);
        void client.execute(key, 'sessions.nativeAgents.stop', { sessionId, agentId: agent.id, executionId: controls.stop.executionId }, { machine });
      }
    } } } : {})} />
  </>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  // ComposerField scrolls its text after six lines.
  input: { color: theme.text, fontSize: font.body, lineHeight: lineHeight.bubble, maxHeight: lineHeight.bubble * 6 + space.md * 2, padding: space.md, borderRadius: radius.md, borderWidth: 1, borderColor: theme.strokeControl, backgroundColor: theme.fillSubtle },
  actions: { flexDirection: 'row', gap: space.sm, paddingVertical: space.sm },
  send: { flex: 1 },
});
