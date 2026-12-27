import type { ReactNode } from 'react';
import { StyleSheet, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


export function MessageBubble({ incoming = false, pending = false, children }: {
  incoming?: boolean; pending?: boolean; children: ReactNode;
}) {
  const styles = useStyles(makeStyles);
  const bubble = pending
    ? [styles.bubble, incoming ? styles.incoming : styles.trailing, styles.pending]
    : [styles.bubble, incoming ? styles.incoming : styles.own];
  return <View testID={incoming ? 'incoming-bubble' : 'user-bubble'} style={bubble}>
    {incoming && <View pointerEvents="none" style={[styles.tint, pending && styles.pendingTint]} />}
    {children}
  </View>;
}

// Approved mobile feed: 4 pt sender corner; incoming fill is the link color at 12%.
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  bubble: { paddingVertical: 9, paddingHorizontal: 15, borderRadius: radius.xl },
  own: { backgroundColor: theme.accentSoft, borderBottomRightRadius: radius.xs },
  incoming: { borderTopLeftRadius: radius.xs },
  tint: { position: 'absolute', top: 0, right: 0, bottom: 0, left: 0, borderRadius: radius.xl, borderTopLeftRadius: radius.xs, backgroundColor: theme.linkTint },
  pendingTint: { opacity: 0.45 },
  trailing: { borderBottomRightRadius: radius.xs },
  pending: { borderStyle: 'dashed', borderWidth: 1, borderColor: theme.strokeStrong, paddingVertical: 8, paddingHorizontal: 14 },
});
