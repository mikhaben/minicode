import { CameraView, useCameraPermissions } from 'expo-camera';
import { useEffect, useState, useSyncExternalStore } from 'react';
import { Linking, StyleSheet, Text, View } from 'react-native';
import Animated, { useAnimatedStyle } from 'react-native-reanimated';
import { scanError } from '@minicode/host/pairing';
import { createPairingScanner } from '@minicode/platform-native';
import type { ThemeTokens } from '@minicode/theme';
import { useMotion } from '../motion/MotionProvider';
import { motion, radius, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { useAnnouncement } from '../ui/useAnnouncement';
import { SheetHeader } from './SheetHeader';
import { useSheetReady, type SheetContentProps } from './sheetContext';


/** The viewfinder (mockup `.vf`, app.css:486-495): 240 pt, corner brackets inset 24 pt, the scan line inset 32 pt. */
const FINDER = 240, CORNER = 36, INSET = 24, LINE_INSET = 32;

function ScanLine() {
  const styles = useStyles(makeStyles);
  const { time, active } = useMotion();
  const sweep = useAnimatedStyle(() => {
    const phase = (time.value % (2 * motion.scan)) / motion.scan;
    const along = phase <= 1 ? phase : 2 - phase;
    const eased = along < 0.5 ? 2 * along * along : 1 - 2 * (1 - along) * (1 - along);
    return { transform: [{ translateY: active ? eased * (FINDER - 2 * LINE_INSET) : 0 }] };
  }, [active]);
  return <Animated.View style={[styles.line, sweep]} />;
}

export type PairScanProps = Record<string, never>;
/**
 * "Scan QR code": the live camera, resolving with the first pairing link it reads; any other code
 * says so and scanning goes on. It asks for the camera itself, once; a refused camera offers
 * Settings. The camera starts once the sheet has opened (D52).
 */
export function PairScanSheet({ resolve }: SheetContentProps<'pair-scan'>) {
  const styles = useStyles(makeStyles);
  const [permission, requestPermission] = useCameraPermissions();
  const ready = useSheetReady();
  const [current] = useState(() => createPairingScanner({ requestPermission, resolve, errorText: scanError }));
  useEffect(() => {
    current.update(permission, ready);
  }, [current, permission, ready]);
  useEffect(() => () => current.cancel(), [current]);
  const { error, camera, refused } = useSyncExternalStore(current.subscribe, current.getSnapshot);
  useAnnouncement(error);
  return <View>
    <SheetHeader title="Scan QR code" />
    {refused ? <View style={styles.refused}>
      <Text style={styles.text}>Allow the camera in Settings to scan the code.</Text>
      <Button label="Open Settings" variant="primary" onPress={() => { void Linking.openSettings(); }} />
    </View> : <View style={styles.finder}>
      {camera && <CameraView accessibilityLabel="Host QR scanner" style={StyleSheet.absoluteFill} facing="back" barcodeScannerSettings={{ barcodeTypes: ['qr'] }} onBarcodeScanned={event => current.scan(event.data)} />}
      <View style={[styles.corner, styles.c1]} /><View style={[styles.corner, styles.c2]} /><View style={[styles.corner, styles.c3]} /><View style={[styles.corner, styles.c4]} />
      {camera && <ScanLine />}
    </View>}
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  finder: { alignSelf: 'center', width: FINDER, height: FINDER, marginVertical: space.sm, borderRadius: radius.xl, backgroundColor: theme.scrim, overflow: 'hidden' },
  corner: { position: 'absolute', width: CORNER, height: CORNER, borderColor: theme.text },
  c1: { top: INSET, left: INSET, borderTopWidth: 3, borderLeftWidth: 3, borderTopLeftRadius: radius.md },
  c2: { top: INSET, right: INSET, borderTopWidth: 3, borderRightWidth: 3, borderTopRightRadius: radius.md },
  c3: { bottom: INSET, left: INSET, borderBottomWidth: 3, borderLeftWidth: 3, borderBottomLeftRadius: radius.md },
  c4: { bottom: INSET, right: INSET, borderBottomWidth: 3, borderRightWidth: 3, borderBottomRightRadius: radius.md },
  line: { position: 'absolute', top: LINE_INSET, left: LINE_INSET, right: LINE_INSET, height: 2, backgroundColor: theme.accent },
  refused: { gap: space.lg, paddingHorizontal: 4, paddingBottom: space.sm },
  text: { color: theme.textSecondary, fontSize: 15, lineHeight: 22 },
  error: { marginTop: space.md, marginHorizontal: 4, color: theme.failed, fontSize: 15, lineHeight: 22, textAlign: 'center' },
});
