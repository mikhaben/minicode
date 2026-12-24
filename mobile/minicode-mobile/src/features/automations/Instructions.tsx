import { useState } from 'react';
import { Pressable, StyleSheet, Text, useWindowDimensions, View } from 'react-native';
import { LinearGradient } from 'expo-linear-gradient';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { Markdown } from '../../chat/Markdown';
import { font, lineHeight, radius, size, space } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Icon } from '../../ui/Icon';
import { hexColor } from '../../widgets/snapshot';


const PREVIEW_LINES = 4;
const PREVIEW_CHARS = 1000;
const INSET = 14;
const UNFINISHED_LINK_OR_WORD = /(?:!?\[[^\]\n]*(?:\]\([^)\n]*)?|\S+)$/;

function previewOf(text: string): string {
  if (text.length <= PREVIEW_CHARS) return text;
  const head = text.slice(0, PREVIEW_CHARS);
  return head.replace(UNFINISHED_LINK_OR_WORD, '') || head;
}

export function Instructions({ text, expanded, onToggle }: { text: string; expanded: boolean; onToggle: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { fontScale } = useWindowDimensions();
  const [height, setHeight] = useState(0);
  const preview = PREVIEW_LINES * lineHeight.markdown * fontScale;
  const long = text.length > PREVIEW_CHARS || height > preview + size.hit;
  const cut = long && !expanded;
  const clip = cut || (!expanded && height === 0);
  return <View style={styles.card}>
    <Text accessibilityRole="header" style={styles.label}>Instructions</Text>
    <View accessible={cut} pointerEvents={cut ? 'none' : 'auto'} style={clip && { maxHeight: preview, overflow: 'hidden' }}>
      <View testID="automation-instructions-text" onLayout={event => setHeight(event.nativeEvent.layout.height)}>
        <Markdown text={expanded ? text : previewOf(text)} bleed={INSET} />
      </View>
      {cut && <View style={styles.fade}>
        <LinearGradient colors={[`${hexColor(theme.bg)}00`, theme.bg]} style={StyleSheet.absoluteFill} />
        <LinearGradient colors={[`${hexColor(theme.fillSubtle)}00`, theme.fillSubtle]} style={StyleSheet.absoluteFill} />
      </View>}
    </View>
    {long && <Pressable accessibilityRole="button" accessibilityState={{ expanded }} onPress={onToggle} style={({ pressed }) => [styles.toggle, pressed && styles.pressed]}>
      <Text style={styles.toggleLabel}>{expanded ? 'Show less' : 'Show more'}</Text>
      <Icon name={expanded ? 'up' : 'down'} size={14} color={theme.textTertiary} />
    </Pressable>}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, paddingVertical: space.md, paddingHorizontal: INSET },
  label: { marginBottom: space.xs, color: theme.textTertiary, fontSize: font.meta },
  fade: { position: 'absolute', left: 0, right: 0, bottom: 0, height: lineHeight.markdown * 1.5 },
  toggle: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: 5, minHeight: size.hit, marginBottom: -space.sm },
  toggleLabel: { color: theme.text, fontSize: font.buttonSmall, fontWeight: '600' },
  pressed: { opacity: OPACITY.pressed },
});
