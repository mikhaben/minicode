import { useCallback, useState, type ComponentProps, type ReactNode } from 'react';
import { ScrollView, StyleSheet, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { size, space } from '../../theme/type';
import { floatBottom } from '../../ui/Fab';
import { HoldStillContext } from '../../ui/EmptyState';
import { PageHeader, useScreenInsets } from '../../ui/PageHeader';


/**
 * A settings page: its content scrolls under the blurred header (mockup `.set`: 14 pt sides). An
 * empty state anywhere in it, however deep, holds it still and fills the space under the header
 * (`HoldStillContext`). `header` adds the machine picker (`useMachinePicker`) and `trailing` the
 * header's buttons; `floating` stays over the content at the bottom (a `Fab`), which scrolls clear of it.
 */
export function SettingsPage({ title, children, header, trailing, icon, floating }: {
  title: string; children: ReactNode; header?: Pick<ComponentProps<typeof PageHeader>, 'onTitle' | 'titleLabel' | 'subtitle'>; trailing?: ReactNode; icon?: ReactNode; floating?: ReactNode;
}) {
  const { top, bottom } = useScreenInsets();
  const insets = useSafeAreaInsets();
  const [holds, setHolds] = useState(0);
  const holdStill = useCallback(() => {
    setHolds(count => count + 1);
    return () => setHolds(count => count - 1);
  }, []);
  const still = holds > 0;
  return <View style={styles.page}>
    <ScrollView scrollEnabled={!still} contentContainerStyle={[styles.content, still && styles.still, { paddingTop: top, paddingBottom: floating ? floatBottom(insets) + size.fab + space.lg : bottom }]}>
      <HoldStillContext.Provider value={holdStill}>{children}</HoldStillContext.Provider>
    </ScrollView>
    <PageHeader title={title} titleIcon={icon} {...header} trailing={trailing} />
    {floating}
  </View>;
}
const styles = StyleSheet.create({ page: { flex: 1 }, content: { paddingHorizontal: 14 }, still: { flexGrow: 1 } });
