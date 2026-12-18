import { type ReactNode } from 'react';
import { StyleSheet, View } from 'react-native';
import { BlurView } from 'expo-blur';
import MaskedView from '@react-native-masked-view/masked-view';
import { LinearGradient } from 'expo-linear-gradient';
import { size } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';

export const BLUR_INTENSITY = 80;

export function BlurBand({ position, height, solid = height, fade = size.fade, testID, children }: { position: 'top' | 'bottom'; height: number; solid?: number; fade?: number; testID?: string; children?: ReactNode }) {
  const theme = useTheme();
  const top = position === 'top';
  const mask = <View style={StyleSheet.absoluteFill}>
    {!top && <LinearGradient colors={['transparent', 'black']} style={{ height: fade }} />}
    <View style={styles.solid} />
    {top && <LinearGradient colors={['black', 'transparent']} style={{ height: fade }} />}
  </View>;
  return <View pointerEvents="box-none" testID={testID} style={[styles.band, top ? styles.top : styles.bottom, { height }]}>
    <MaskedView pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" maskElement={mask}
      style={[styles.blur, top ? styles.top : styles.bottom, { height: solid + fade }]}>
      <BlurView intensity={BLUR_INTENSITY} tint="dark" style={StyleSheet.absoluteFill} />
      <View style={[StyleSheet.absoluteFill, { backgroundColor: theme.scrim }]} />
    </MaskedView>
    <View pointerEvents="box-none" style={StyleSheet.absoluteFill}>{children}</View>
  </View>;
}
const styles = StyleSheet.create({
  band: { position: 'absolute', left: 0, right: 0, zIndex: 8, overflow: 'visible' },
  top: { top: 0 }, bottom: { bottom: 0 },
  blur: { position: 'absolute', left: 0, right: 0 },
  solid: { flex: 1, backgroundColor: 'black' },
});
