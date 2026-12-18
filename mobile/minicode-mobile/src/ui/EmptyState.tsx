import { createContext, useContext, useLayoutEffect, type ReactNode } from 'react';
import { StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, lineHeight } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from './Icon';


/**
 * A scrolling page that an empty state may fill: the empty state holds it still while it shows and
 * returns the release (`SettingsPage`).
 */
export const HoldStillContext = createContext<(() => () => void) | undefined>(undefined);

/**
 * An empty state (D91): a pack icon, a title, a line of text, a smaller selectable detail (an
 * error's own words, `ErrorState`) and actions. On a page it fills and centers in the space its
 * parent leaves, which must not scroll, so nothing moves under the finger; inside a page that
 * provides `HoldStillContext` it makes that page so itself. `inline` keeps it to its own height,
 * for sheets and layouts that place it themselves. With `accessibilityLabel` VoiceOver reads the
 * state as one element by that label instead of its parts.
 */
export function EmptyState({ title, text, detail, icon, art, children, inline = false, style, testID, accessibilityLabel }: {
  title: string; text?: string; detail?: string; icon?: IconName; art?: ReactNode; children?: ReactNode; inline?: boolean; style?: StyleProp<ViewStyle>;
  /** Names which empty state this is, so a test can tell them apart without matching their copy. */
  testID?: string;
  accessibilityLabel?: string;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const holdStill = useContext(HoldStillContext);
  // Before paint, so the page never shows the state at the top of a scrolling list for a frame.
  useLayoutEffect(() => inline ? undefined : holdStill?.(), [holdStill, inline]);
  return <View testID={testID} accessible={accessibilityLabel !== undefined} accessibilityLabel={accessibilityLabel} style={[styles.empty, inline ? styles.inline : styles.page, style]}>
    {icon ? <Icon name={icon} size={EMPTY_ICON} color={theme.textTertiary} /> : art}
    <Text accessibilityRole="header" style={styles.title}>{title}</Text>
    {text ? <Text style={styles.text}>{text}</Text> : null}
    {detail ? <Text selectable style={styles.detail}>{detail}</Text> : null}
    {children ? <View style={styles.actions}>{children}</View> : null}
  </View>;
}
/** The mockup draws 28 pt inside a 64 pt tile; without the tile, 32 pt keeps the block's weight. */
export const EMPTY_ICON = 32;
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  empty: { alignItems: 'center', gap: 12, paddingHorizontal: 30 },
  // Sits a little above the true middle, where the eye reads a block as centered.
  page: { flex: 1, justifyContent: 'center', paddingBottom: 48 },
  inline: { paddingVertical: 32 },
  title: { marginTop: 6, color: theme.text, fontSize: font.emptyTitle, fontWeight: '600', textAlign: 'center' },
  text: { maxWidth: 260, color: theme.textTertiary, fontSize: font.emptyText, lineHeight: 21, textAlign: 'center' },
  detail: { maxWidth: 280, color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, textAlign: 'center' },
  actions: { alignItems: 'center', gap: 8, marginTop: 4 },
});
