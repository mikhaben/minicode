import { type ReactNode } from 'react';
import { StyleSheet, View } from 'react-native';
import { PageHeader, useScreenInsets } from './PageHeader';


/** A plain page: its content laid out below the page header, as New session shows a missing project. */
export function LegacyPage({ title, subtitle, trailing, children }: { title: string; subtitle?: string; trailing?: ReactNode; children: ReactNode }) {
  const { top, bottom } = useScreenInsets();
  return <View style={[styles.page, { paddingTop: top, paddingBottom: bottom }]}>
    {children}
    <PageHeader title={title} subtitle={subtitle} trailing={trailing} />
  </View>;
}
const styles = StyleSheet.create({ page: { flex: 1 } });
