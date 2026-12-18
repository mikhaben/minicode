import { StyleSheet, Text, View } from 'react-native';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';

/** A line the feed says about a turn (compaction, a wake, an interruption), as the desktop's centred `.t-note` pill. */
export function Note({ text }: { text: string }) {
  return <View style={styles.note}><Text style={styles.text}>{text}</Text></View>;
}

const styles = themed(() => StyleSheet.create({
  note: { alignSelf: 'center', maxWidth: '100%', paddingVertical: 8, paddingHorizontal: 12, borderRadius: 999, backgroundColor: colors.sunk },
  text: { ...type.meta, textAlign: 'center' },
}));
