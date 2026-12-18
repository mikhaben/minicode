import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { isKnownBlock, type HostSession } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { operationKey, unresolved } from '../data/commands';
import { useConnection } from '../data/machines';
import { useSessionSelector } from '../data/sessionStore';
import { font, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { useChat } from './chatContext';
import { OperationView } from './OperationView';
import type { UserMessageBlock } from './turns';
import { stageSessionMessage } from './stageSessionMessage';


function stateOf(state: LoadState<HostSession>): 'unavailable' | 'busy' | 'idle' {
  if (state.kind !== 'ready' || state.data.archived) return 'unavailable';
  return state.data.status === 'running' || state.data.session.busy ? 'busy' : 'idle';
}

/** An inherited host draft is sent or removed by its host block ID (D85). */
export function HostDraftActions({ block }: { block: UserMessageBlock }) {
  const styles = useStyles(makeStyles);
  const chat = useChat();
  const { client, snapshot } = useClient();
  const online = useConnection(chat.machineKey)?.status.kind === 'open';
  const state = useSessionSelector(chat.machineKey, chat.sessionId, stateOf);
  const sendKey = operationKey(chat.machineKey, `send:${chat.sessionId}`);
  const removeKey = operationKey(chat.machineKey, `draft.remove:${chat.sessionId}:${block.id}`);
  const pending = snapshot.dispatching.has(sendKey) || unresolved(snapshot.operations.get(sendKey)) || unresolved(snapshot.operations.get(removeKey));
  const options = { machine: chat.machineKey, preserveDraft: true };
  return <View style={styles.draft}>
    <Text style={styles.label}>Draft</Text>
    <View style={styles.actions}>
      <Button small icon="trash" label="Remove draft" disabled={!online || state === 'unavailable' || pending}
        onPress={() => { void client.execute(removeKey, 'sessions.removeDraft', { sessionId: chat.sessionId, draftBlockId: block.id }, options); }} />
      <Button small icon="send" variant="primary" label="Send draft" disabled={!online || state !== 'idle' || pending}
        onPress={() => { stageSessionMessage(client, chat.machineKey, {
          sessionId: chat.sessionId, draftBlockId: block.id, text: block.text, ...(block.attachments?.length ? { attachments: block.attachments } : {}),
        }); }} />
    </View>
  </View>;
}

/** The ids of the session's host draft blocks, one per line, so the selection compares by value. */
function draftsOf(state: LoadState<HostSession>): string {
  return (retained(state)?.session.blocks ?? []).flatMap(block => isKnownBlock(block) && block.role === 'user' && block.draft ? [block.id] : []).join('\n');
}

/**
 * A removal may take effect before its receipt arrives, so recovery outlives the draft row. A
 * refused removal shows only while its draft is still there.
 */
export function HostDraftRecovery() {
  const chat = useChat();
  const { snapshot } = useClient();
  const drafts = new Set(useSessionSelector(chat.machineKey, chat.sessionId, draftsOf).split('\n'));
  const prefix = operationKey(chat.machineKey, `draft.remove:${chat.sessionId}:`);
  return <>{[...snapshot.operations].flatMap(([key, operation]) =>
    key.startsWith(prefix) && operation.kind !== 'accepted' && (operation.kind !== 'refused' || drafts.has(key.slice(prefix.length)))
      ? [<OperationView key={key} operationKey={key} />] : [])}</>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  draft: { alignSelf: 'stretch', gap: space.sm, borderTopWidth: 1, borderStyle: 'dashed', borderColor: theme.strokeControl, paddingTop: space.sm },
  label: { color: theme.textTertiary, fontSize: font.meta },
  actions: { flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'flex-end', gap: space.sm },
});
