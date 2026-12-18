import { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { failureCopy } from '@minicode/minibot';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';

export const UnavailableCard = memo(function UnavailableCard({ reason, machine, onRetry }: { reason: string; machine: string; onRetry(): void }) {
  const failure = failureCopy(reason, machine);
  return <View testID="session-unavailable" accessibilityLabel="Conversation unavailable" style={styles.card}>
    <View accessible accessibilityRole="alert">
      <View style={styles.header}><Icon name="circle-alert" size={17} color={colors.attn} /><Text style={styles.title}>Conversation unavailable</Text></View>
      <Text selectable style={styles.text}>{failure.title}. {failure.detail}</Text>
    </View>
    {failure.retry && <View style={styles.buttons}><Button label="Retry" onPress={onRetry} /></View>}
  </View>;
});

const styles = themed(() => StyleSheet.create({
  card: { alignSelf: 'stretch', borderRadius: 14, padding: 16, borderWidth: 1, backgroundColor: `${colors.attn}0f`, borderColor: `${colors.attn}38` },
  header: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  title: { ...type.label, flex: 1 },
  text: { ...type.body, color: colors.ink2, marginTop: 8, fontSize: 14.5, lineHeight: 21 },
  buttons: { marginTop: 12 },
}));
