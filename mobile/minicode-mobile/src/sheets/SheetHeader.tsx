import { type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


/** A sheet's title block (mockup `.sh-h`, app.js:579): 22/600 title and an optional trailing action, no subtitle (root D27). */
export function SheetHeader({ title, trailing }: { title: string; trailing?: ReactNode }) {
  const styles = useStyles(makeStyles);
  return <View style={styles.head}>
    <View style={styles.titles}>
      <Text accessibilityRole="header" style={styles.title}>{title}</Text>
    </View>
    {trailing}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  head: { flexDirection: 'row', alignItems: 'flex-start', justifyContent: 'space-between', gap: 12, paddingTop: 4, paddingHorizontal: 4, paddingBottom: 10 },
  titles: { flex: 1, minWidth: 0 },
  title: { color: theme.text, fontSize: font.sheetTitle, fontWeight: '600', letterSpacing: -0.2 },
});
