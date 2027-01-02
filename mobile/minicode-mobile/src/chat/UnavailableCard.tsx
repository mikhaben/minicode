import { memo } from 'react';
import { Text, View } from 'react-native';
import { retrySession } from '../data/sessionStore';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { useAnnouncement } from '../ui/useAnnouncement';
import { makeCardStyles } from './cardStyles';
import { useChat } from './chatContext';
import { FEED_GAP } from './feedSpace';

const sentence = (words: string) => `${words.charAt(0).toUpperCase()}${words.slice(1)}.`;

export const UnavailableCard = memo(function UnavailableCard({ reason, gone }: { reason: string; gone: boolean }) {
  const styles = useStyles(makeCardStyles);
  const theme = useTheme();
  const chat = useChat();
  const text = sentence(reason);
  useAnnouncement(`Conversation unavailable. ${text}`);
  return <View testID="session-unavailable" accessibilityLabel="Conversation unavailable" style={[styles.card, { backgroundColor: `${theme.failed}0f`, borderColor: `${theme.failed}38`, marginBottom: FEED_GAP.related }]}>
    <View style={styles.header}><Icon name="alert" size={17} color={theme.failed} /><Text style={styles.title}>Conversation unavailable</Text></View>
    <Text selectable style={styles.text}>{text}</Text>
    {!gone && <View style={styles.buttons}>
      <View style={styles.flex}><Button variant="primary" label="Retry" onPress={() => retrySession(chat.machineKey, chat.sessionId)} /></View>
    </View>}
  </View>;
});
