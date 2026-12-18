import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Badge } from '../ui/Badge';
import { Icon, type IconName } from '../ui/Icon';


/** A row's leading icon (mockup `.prow .tile`). */
export function SheetTile({ icon, color }: { icon: IconName; color?: string }) {
  const theme = useTheme();
  return <Icon name={icon} size={size.rowIcon} color={color ?? theme.textTertiary} />;
}

/** A row's trailing count with an amber badge for sessions that need you (mockup `.prow .cnt`). */
export function SheetCount({ count, needs = 0, text }: { count?: number; needs?: number; text?: string }) {
  const styles = useStyles(makeStyles);
  return <View style={styles.count}>
    {needs > 0 && <Badge label={needs} tone="needs" />}
    {text !== undefined ? <Text style={styles.countText}>{text}</Text> : count ? <Text style={styles.countText}>{count}</Text> : null}
  </View>;
}

/** A confirm sheet's sentence (mockup `.confirm p`, app.css:475). */
export function ConfirmText({ text }: { text: string }) {
  const styles = useStyles(makeStyles);
  return <Text style={styles.confirm}>{text}</Text>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  count: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  countText: { color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  confirm: { marginHorizontal: 4, marginBottom: 16, color: theme.textSecondary, fontSize: font.cardHeader, lineHeight: 22 },
});
