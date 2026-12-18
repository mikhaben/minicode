import { StyleSheet, Text, View } from 'react-native';
import { Button } from '../ui/Button';
import { FloatSurface } from '../ui/FloatSurface';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';

export function ArchivedBar({ disabled, onUnarchive, onDelete }: { disabled: boolean; onUnarchive(): Promise<void>; onDelete(): Promise<void> }) {
  return <View testID="archived-bar"><FloatSurface radius={32} style={styles.bar}>
    <View style={styles.label}><Icon name="archive" size={16} color={colors.ink2} /><Text style={styles.text}>Archived</Text></View>
    <View style={styles.actions}>
      <Button small label="Unarchive" disabled={disabled} onPress={onUnarchive} />
      <Button small label="Delete" variant="danger" disabled={disabled} onPress={onDelete} />
    </View>
  </FloatSurface></View>;
}
const styles = themed(() => StyleSheet.create({
  bar: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12, padding: 7, paddingLeft: 18 },
  label: { flexDirection: 'row', alignItems: 'center', gap: 8, flexShrink: 1 },
  text: { ...type.label, fontSize: 14, color: colors.ink2 },
  actions: { flexDirection: 'row', alignItems: 'center', gap: 6 },
}));
