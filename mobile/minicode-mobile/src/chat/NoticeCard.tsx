import { memo } from 'react';
import { Text, View } from 'react-native';
import { harnessTitle } from '@minicode/core';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { makeCardStyles } from './cardStyles';
import { useChat } from './chatContext';


/**
 * A system line that asks the user to sign in again (`SystemBlock.authRequired`; wiring gap 5):
 * "Sign in to {harness} on {machine}", and Sign in, which signs in on that machine as the desktop's
 * notice does (`ChatActions.signIn`).
 */
export const NoticeCard = memo(function NoticeCard({ harness }: { harness: string }) {
  const styles = useStyles(makeCardStyles);
  const theme = useTheme();
  const chat = useChat();
  const text = `Sign in to ${harnessTitle(harness)} on ${chat.machineName}`;
  return <View style={styles.card}>
    <View style={styles.header}><Icon name="alert" size={17} color={theme.needs} /><Text style={styles.title}>{text}</Text></View>
    <View style={styles.buttons}><View style={styles.flex}><Button variant="primary" label="Sign in" onPress={() => chat.signIn(harness)} /></View></View>
  </View>;
});
