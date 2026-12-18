import { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';


/** An archived chat's bottom bar instead of the composer (mockup `.archbar`, app.js:405, app.css:728-730). */
export const ArchivedBar = memo(function ArchivedBar({ disabled, onUnarchive }: { disabled: boolean; onUnarchive: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <View style={styles.bar}>
    <View style={styles.label}><Icon name="archive" size={font.meta} color={theme.textSecondary} /><Text style={styles.text}>Archived</Text></View>
    <Button small label="Unarchive" disabled={disabled} onPress={onUnarchive} />
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  bar: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12, paddingVertical: 10, paddingRight: 10, paddingLeft: 14, borderRadius: radius.md, backgroundColor: theme.fillSubtle, borderWidth: 1, borderColor: theme.strokeControl },
  label: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  text: { color: theme.textSecondary, fontSize: font.meta },
});
