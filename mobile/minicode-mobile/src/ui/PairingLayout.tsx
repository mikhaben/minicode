import type { ReactNode } from 'react';
import { ScrollView, StyleSheet, View } from 'react-native';
import { space } from '../theme/type';
import { useScreenInsets } from './PageHeader';


/** Centers the pairing introduction above bottom actions; short screens can scroll both. */
export function PairingLayout({ children, actions }: { children: ReactNode; actions: ReactNode }) {
  const { top, bottom } = useScreenInsets();
  return <ScrollView testID="pairing-layout" style={styles.scroll} keyboardShouldPersistTaps="handled"
    contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
    <View testID="pairing-introduction" style={styles.introduction}>{children}</View>
    <View testID="pairing-actions" style={styles.actions}>{actions}</View>
  </ScrollView>;
}
const styles = StyleSheet.create({
  scroll: { flex: 1 },
  content: { flexGrow: 1, paddingHorizontal: 20 },
  introduction: { flex: 1, alignItems: 'center', justifyContent: 'center', paddingVertical: space.xl },
  actions: { alignSelf: 'stretch', gap: space.sm },
});
