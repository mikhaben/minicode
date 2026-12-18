import { type ReactNode } from 'react';
import { StyleSheet, View, type StyleProp, type ViewStyle } from 'react-native';
import { BlurView } from 'expo-blur';
import { useTheme } from '../theme/ThemeProvider';
import { BLUR_INTENSITY } from './BlurBand';


/**
 * A frosted floating surface (D05, D72): the sheet background, the FAB, the toast and the floating
 * pills. The FAB, the toast and the pills share one glass and edge; the FAB adds the accent tint,
 * the sheets, the toast and the pills the theme's tinted fill. Fills from mockup app.css:535-538. Animate its scale, never its opacity.
 */
export function Frosted({ tone, radius, edge, style, children }: {
  tone: 'sheet' | 'fab' | 'toast'; radius: number | { top: number };
  /** A colored edge in place of the glass's faint one, such as the agents bubble's working color. */
  edge?: string; style?: StyleProp<ViewStyle>; children?: ReactNode;
}) {
  const theme = useTheme();
  const corners = typeof radius === 'number' ? { borderRadius: radius } : { borderTopLeftRadius: radius.top, borderTopRightRadius: radius.top };
  return <View style={[styles.surface, corners, style]}>
    <BlurView intensity={BLUR_INTENSITY} tint="dark" style={StyleSheet.absoluteFill} />
    {/* The theme's tinted glass: the sheets', and under the toast's lift, so the toast and the pills follow Appearance's hue too. */}
    {(tone === 'sheet' || tone === 'toast') && <View style={[StyleSheet.absoluteFill, { backgroundColor: theme.surfaceModal }]} />}
    {tone === 'fab' && <View style={[StyleSheet.absoluteFill, { backgroundColor: theme.accent, opacity: 0.38 }]} />}
    {tone === 'toast' && <View style={[StyleSheet.absoluteFill, { backgroundColor: theme.fillControl }]} />}
    {tone !== 'sheet' && <View style={[StyleSheet.absoluteFill, styles.edge, corners, edge ? { borderColor: edge } : { borderColor: theme.text, opacity: 0.14 }]} />}
    {children}
  </View>;
}
const styles = StyleSheet.create({
  surface: { overflow: 'hidden' },
  edge: { borderWidth: 1 },
});
