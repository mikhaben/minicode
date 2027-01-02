import { memo } from 'react';
import { Text, View } from 'react-native';
import { refusedSends } from '@minicode/core';
import type { HostSession, SendingMessage } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { firstMessageOf } from '../data/commands';
import { jsonEqual } from '../data/storeKit';
import { useConnection } from '../data/machines';
import { sessionState, useSessionSelector } from '../data/sessionStore';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { sentUploads } from './attachments/useUploads';
import { makeCardStyles } from './cardStyles';
import { useChat } from './chatContext';
import { FEED_GAP } from './feedSpace';

function refusedOf(state: LoadState<HostSession>): SendingMessage[] {
  const value = retained(state);
  return value ? refusedSends(value.session) : [];
}

/**
 * The messages the machine refused when their Undo window ended (backend D276), from the session
 * itself, so every device shows them, after a reload too: "Not sent" with the reason. Edit takes
 * one off the machine and adds it to this phone's composer after what it holds; Remove only takes
 * it off. A create's first message goes with its session, back to the project's new-session page.
 */
export const NotSentCards = memo(function NotSentCards() {
  const chat = useChat();
  const refused = useSessionSelector(chat.machineKey, chat.sessionId, refusedOf, jsonEqual);
  return refused.map(message => <NotSentCard key={message.id} message={message} />);
});

function NotSentCard({ message }: { message: SendingMessage }) {
  const styles = useStyles(makeCardStyles);
  const theme = useTheme();
  const chat = useChat();
  const { client } = useClient();
  const online = useConnection(chat.machineKey)?.status.kind === 'open';
  function settle(edit: boolean) {
    const value = retained(sessionState(chat.machineKey, chat.sessionId));
    void client.undoSending(chat.machineKey, chat.sessionId, message.id, edit ? { text: message.text, attachments: sentUploads(message.attachments ?? []) } : undefined, value && firstMessageOf(value, message));
  }
  return <View accessibilityLabel="Not sent" style={[styles.card, { backgroundColor: `${theme.failed}0f`, borderColor: `${theme.failed}38`, marginBottom: FEED_GAP.related }]}>
    <View style={styles.header}><Icon name="alert" size={17} color={theme.failed} /><Text style={styles.title}>Not sent</Text></View>
    <Text selectable style={styles.text}>{message.refused!.message}</Text>
    <View style={styles.buttons}>
      <View style={styles.flex}><Button variant="primary" label="Edit" disabled={!online} onPress={() => settle(true)} /></View>
      <View style={styles.flex}><Button label="Remove" disabled={!online} onPress={() => settle(false)} /></View>
    </View>
  </View>;
}
