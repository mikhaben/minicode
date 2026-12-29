import { Pressable, StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import { NATIVE_SHADOW } from '@minicode/theme';
import { renderComposerAction } from './ComposerAction';
import { font, size, space } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';
import { Frosted } from './Frosted';
import { Icon, type IconName } from './Icon';


/** The floating pills' 34 pt target height (Clear, Jump to latest). */
const PILL = 34;

/** A frosted pill floating over content: an icon, a label, or both, on the toast's glass. */
export function FrostedPill({ icon, label, accessibilityLabel, onPress, disabled = false, tone = 'plain', ordered = false, style }: {
  icon?: IconName; label?: string; accessibilityLabel: string; onPress: () => void; disabled?: boolean;
  /** `edit`: a queued message's edit in the field, on its accent tint (mock 04 · iPhone). */
  tone?: 'plain' | 'edit'; ordered?: boolean; style?: StyleProp<ViewStyle>;
}) {
  const theme = useTheme();
  const edit = tone === 'edit';
  const content = <Frosted tone="toast" radius={PILL / 2} {...(edit ? { edge: theme.accentLine } : {})} style={[styles.face, !label && styles.roundFace]}>
    {edit && <View style={[StyleSheet.absoluteFill, { backgroundColor: theme.accentSoft }]} />}
    {icon && <Icon name={icon} size={edit ? 16 : 20} color={edit ? theme.accent : theme.textSecondary} />}
    {label && <Text style={[styles.label, { color: edit ? theme.accent : theme.text }]}>{label}</Text>}
  </Frosted>;
  const pillStyle = ({ pressed }: { pressed: boolean }) => [styles.pill, !label && styles.round, style, pressed && styles.pressed];
  if (ordered) {
    return renderComposerAction({
      accessibilityRole: 'button',
      accessibilityLabel,
      accessibilityState: { disabled },
      disabled,
      hitSlop: (size.hit - PILL) / 2,
      pressedScale: 0.95,
      onPress,
      style: pillStyle,
      children: content,
    });
  }
  return <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel} accessibilityState={{ disabled }} disabled={disabled} hitSlop={(size.hit - PILL) / 2} onPress={onPress} style={pillStyle}>
    {content}
  </Pressable>;
}
const styles = StyleSheet.create({
  pill: { height: PILL, borderRadius: PILL / 2, ...NATIVE_SHADOW.float },
  // An icon alone sits in a circle.
  round: { width: PILL },
  roundFace: { paddingHorizontal: 0 },
  face: { flex: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: space.xs, paddingHorizontal: space.md },
  label: { fontSize: font.buttonSmall, fontWeight: '600' },
  pressed: { transform: [{ scale: 0.95 }] },
});
