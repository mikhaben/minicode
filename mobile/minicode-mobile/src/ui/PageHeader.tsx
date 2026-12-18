import { type ReactNode, type Ref } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { ThemeTokens } from '@minicode/theme';
import { font, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { BlurBand } from './BlurBand';
import { Icon, type IconName } from './Icon';
import { PickerChevron } from './PickerChevron';


/** A chat transcript starts this far below the header row (mockup `.tx` padding: header + 30). */
const TRANSCRIPT_GAP = 30;

/**
 * The vertical lines every screen shares: `header`, where the header band ends; `top`, where page
 * content starts, `space.header` below it; `transcript`, where a chat transcript starts;
 * `bottom`, where content ends above the home indicator.
 */
export function useScreenInsets(): { header: number; top: number; transcript: number; bottom: number } {
  const insets = useSafeAreaInsets();
  const header = insets.top + size.headerRow;
  return { header, top: header + space.header, transcript: header + TRANSCRIPT_GAP, bottom: insets.bottom + space.bottom };
}

/**
 * The top band under every screen header: the safe area plus the 56 pt row on the blur, whose
 * fade ends where content starts (`useScreenInsets().top`) and adds no layout height. `children`
 * form the row.
 */
export function HeaderBand({ children }: { children: ReactNode }) {
  const styles = useStyles(makeStyles);
  const safeTop = useSafeAreaInsets().top;
  const { header, top } = useScreenInsets();
  return <BlurBand position="top" height={header} solid={top - size.fade}>
    <View style={[styles.row, { paddingTop: safeTop, height: header }]}>{children}</View>
  </BlurBand>;
}

/**
 * A screen header on the top band: `leading`, the title with its `subtitle` (text, or a node such as
 * a picker's `ScopeLabel`), then `trailing` buttons at the right. With `onTitle` the title and
 * subtitle are one button, for a project or machine picker; `titleIcon` and `titleChevron` sit on the
 * title's line. There is no back button; screens go back with the native swipe (D03).
 */
export function PageHeader({ title, titleIcon, titleChevron = false, subtitle, leading, trailing, onTitle, titleLabel, titleHint }: {
  title: string; titleIcon?: ReactNode; titleChevron?: boolean; subtitle?: ReactNode; leading?: ReactNode; trailing?: ReactNode;
  onTitle?: () => void; titleLabel?: string; titleHint?: string;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const content = <>
    <View style={styles.titleLine}>
      {titleIcon}
      <Text accessibilityRole="header" numberOfLines={1} style={styles.title}>{title}</Text>
      {titleChevron && <PickerChevron kind="projects" size={15} color={theme.textTertiary} />}
    </View>
    {typeof subtitle === 'string' ? (subtitle ? <Text numberOfLines={1} style={styles.subtitle}>{subtitle}</Text> : null) : subtitle}
  </>;
  return <HeaderBand>
    {leading}
    {onTitle
      ? <Pressable accessibilityRole="button" accessibilityLabel={titleLabel} accessibilityHint={titleHint} onPress={onTitle}
        style={({ pressed }) => [styles.titles, pressed && styles.titlePressed]}>{content}</Pressable>
      : <View style={styles.titles}>{content}</View>}
    {trailing ? <View style={styles.trailing}>{trailing}</View> : null}
  </HeaderBand>;
}

/** A 40 pt icon button for a page header's trailing slot (mockup `.rbtn`). */
export function HeaderButton({ icon, label, onPress, disabled = false, ref }: { icon: IconName; label: string; onPress: () => void; disabled?: boolean; ref?: Ref<View> }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable ref={ref} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled }} disabled={disabled} hitSlop={4} onPress={onPress}
    style={({ pressed }) => [styles.button, pressed && styles.pressed, disabled && styles.disabled]}>
    <Icon name={icon} size={size.headerIcon} color={theme.textSecondary} />
  </Pressable>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 8, paddingLeft: 16, paddingRight: 8 },
  // Shrinks for the trailing buttons; its auto margin keeps them at the right.
  titles: { flexShrink: 1, minWidth: 0, marginRight: 'auto', gap: 2 },
  titlePressed: { opacity: 0.7 },
  titleLine: { flexDirection: 'row', alignItems: 'center', gap: 7, minWidth: 0 },
  title: { flexShrink: 1, color: theme.text, fontSize: font.pageTitle, fontWeight: '600', letterSpacing: -0.2 },
  subtitle: { color: theme.textTertiary, fontSize: font.meta },
  trailing: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  button: { width: size.headerButton, height: size.headerButton, borderRadius: radius.sm, alignItems: 'center', justifyContent: 'center' },
  pressed: { backgroundColor: theme.fillHover },
  disabled: { opacity: 0.45 },
});
