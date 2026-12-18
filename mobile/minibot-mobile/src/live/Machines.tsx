import { useEffect, useState, useSyncExternalStore } from 'react';
import { Keyboard, Linking, Platform, Pressable, StyleSheet, Text, TextInput, View } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { CameraView, useCameraPermissions } from 'expo-camera';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { KeyboardAwareScrollView, KeyboardStickyView } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { checkPairingLink, clipboardLink, isPairingLink, scanError } from '@minicode/host/pairing';
import { appRelease, debugInfoText } from '@minicode/core';
import { machineGlyph } from '@minicode/minibot';
import { createPairingScanner } from '@minicode/platform-native';
import { PairingForm, useFieldError } from '@minicode/ui-native';
import type { ModalContentProps } from '@minicode/modals';
import { liveModals as modals, type LiveModalDefs } from '../modals/modals';
import { Sheet } from '../modals/Sheet';
import { Button } from '../ui/Button';
import { Group, Row } from '../settings/controls';
import { MachineRow } from './MachinesView';
import { ThisPhoneRow } from './ThisPhone';
import { LiveDots } from '../ui/LiveDots';
import { PreviewTag } from '../ui/PreviewTag';
import { Icon } from '../ui/Icon';
import { StatePanel } from '../ui/StatePanel';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Page, useLiveNavigation, useRuntime, type LiveRoutes } from './runtime';
import { useMachineBanner } from './connectionNotices';
import { useToast } from '../ui/Toast';

const message = (error: unknown) => error instanceof Error ? error.message : String(error);

export function Scanner(props: ModalContentProps<LiveModalDefs['pair-scan']>) {
  const { synthetic, preview } = useRuntime();
  if (synthetic) return <Sheet title="Scan QR code"><View style={styles.sheetBody}>
    {preview?.scenario === 'permission-denied' ? <CameraDenied onSettings={undefined} /> : <><View style={styles.viewfinder}><Icon name="qr-code" size={44} color={colors.ink3} /></View><Text style={styles.caption}>Point at the code that <Text style={styles.code}>minicode-host pair</Text> shows.</Text><Button label="Use sample pairing link" variant="quiet" onPress={() => props.resolve('https://synthetic.invalid/pair#code=preview')} /></>}
    <PreviewTag message={preview?.message} />
  </View></Sheet>;
  return <NativeScanner {...props} />;
}
/** The camera was refused: the only way forward is the system setting, or the link field behind this sheet. */
function CameraDenied({ onSettings }: { onSettings?: () => void }) {
  return <StatePanel compact mood="sad" badge="camera-off" title="Mini can’t use the camera" detail="Allow it in Settings, or paste the pairing link instead." action={{ label: 'Open Settings', disabled: !onSettings, onPress: () => onSettings?.() }} />;
}
function NativeScanner({ resolve }: ModalContentProps<LiveModalDefs['pair-scan']>) {
  const [permission, requestPermission] = useCameraPermissions(), ready = modals.useReady();
  const [scanner] = useState(() => createPairingScanner({ resolve, requestPermission, errorText: scanError }));
  const state = useSyncExternalStore(scanner.subscribe, scanner.getSnapshot);
  useEffect(() => { scanner.update(permission, ready); }, [scanner, permission, ready]);
  useEffect(() => () => scanner.cancel(), [scanner]);
  return <Sheet title="Scan QR code"><View style={styles.sheetBody}>
    {state.refused ? <CameraDenied onSettings={() => { void Linking.openSettings(); }} /> : <>
      {state.camera ? <CameraView accessibilityLabel="Host QR scanner" style={styles.viewfinder} facing="back" barcodeScannerSettings={{ barcodeTypes: ['qr'] }} onBarcodeScanned={event => scanner.scan(event.data)} /> : <View accessible accessibilityRole="progressbar" accessibilityLabel="Starting the camera" style={styles.viewfinder}><LiveDots /></View>}
      <Text style={styles.caption}>Point at the code that <Text style={styles.code}>minicode-host pair</Text> shows.</Text>
    </>}
    {state.error && <Text accessibilityRole="alert" style={[styles.caption, { color: colors.attn }]}>{state.error}</Text>}
    {!state.refused && <Button label="Cancel" variant="ghost" onPress={() => { scanner.cancel(); resolve(undefined); }} />}
  </View></Sheet>;
}
/** Add a machine, or Connect to pair a saved machine again (`environmentId`), as Minicode's page: Scan QR code or paste the link, Continue, confirm the address, then pair. */
export function PairMachineScreen({ route }: NativeStackScreenProps<LiveRoutes, 'PairMachine'>) {
  const runtime = useRuntime(), navigation = useLiveNavigation(), state = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot);
  const insets = useSafeAreaInsets();
  const machine = state.machines.find(row => row.environmentId === route.params?.environmentId);
  const [link, setLink] = useState(''), [fieldError, setFieldError] = useFieldError(), [failure, setFailure] = useState<string>();
  const [asking, setAsking] = useState<{ link: string; baseUrl: string }>(), [busy, setBusy] = useState(false), [paired, setPaired] = useState<string>();
  const shown = fieldError?.text ?? failure;
  function edit(next: string) { setLink(next); setFieldError(undefined); setFailure(undefined); }
  function review(input: string) {
    const checked = checkPairingLink(input, machine);
    if ('error' in checked) setFieldError({ text: checked.error });
    else { setAsking(checked); setFieldError(undefined); setFailure(undefined); }
  }
  async function scan() {
    setFieldError(undefined);
    const scanned = await modals.openUntilClosed('pair-scan', {});
    if (scanned) { edit(scanned); review(scanned); }
  }
  async function paste() {
    try {
      const read = clipboardLink(runtime.synthetic ? 'https://synthetic.invalid/pair#code=preview' : await Clipboard.getStringAsync());
      if ('error' in read) { setFieldError(read.error); return; }
      edit(read.link);
      const checked = checkPairingLink(read.link, machine);
      if ('error' in checked) setFieldError({ text: checked.error });
    } catch (error) { setFieldError({ text: message(error) }); }
  }
  async function pair() {
    if (!asking || busy) return;
    setBusy(true);
    try { await runtime.pair(asking.link); setPaired(asking.baseUrl); } catch (error) { setFailure(message(error)); } finally { setBusy(false); setAsking(undefined); }
  }
  async function retrySave() {
    setFailure(undefined); setBusy(true);
    try { await runtime.retryPairing(); setPaired(''); } catch (error) { setFailure(message(error)); } finally { setBusy(false); }
  }
  const title = machine ? `Connect ${machine.name}` : 'Add a machine';
  const alert = shown ? <Text accessibilityRole="alert" selectable style={styles.alert}>{shown}</Text> : null;
  if (paired !== undefined) {
    const name = state.machines.find(row => row.baseUrl === paired)?.name ?? (machine?.name || paired || 'this machine');
    return <Page title={title}><View style={styles.center}><Icon name="check" size={52} color={colors.accent} /><Text accessibilityRole="header" style={styles.heading}>Paired with {name}</Text><View style={styles.actions}><Button label="Done" variant="ink" onPress={() => navigation.goBack()} /></View></View></Page>;
  }
  if (asking) return <Page title={title}><View style={styles.center}><Text accessibilityRole="header" style={styles.heading}>{asking.baseUrl}</Text><Text style={styles.caption}>Pair with this machine?</Text>
    <View style={styles.actions}><Button label="Pair" variant="ink" disabled={busy} onPress={pair} /><Button label="Cancel" variant="quiet" disabled={busy} onPress={() => setAsking(undefined)} /></View></View></Page>;
  if (state.unsaved) return <Page title={title}><View style={styles.center}>{alert}<View style={styles.actions}><Button label="Retry saving machine" variant="ink" disabled={busy} onPress={retrySave} /></View></View></Page>;
  return <Page title={title} floating={<KeyboardStickyView style={styles.dock} offset={{ closed: 0, opened: insets.bottom - 8 }}><View style={[styles.dockContent, { paddingBottom: insets.bottom + 8 }]}><Button label="Continue" variant="ink" disabled={!isPairingLink(link)} onPress={() => review(link)} /></View></KeyboardStickyView>}>
    <KeyboardAwareScrollView bottomOffset={92} keyboardShouldPersistTaps="handled" showsVerticalScrollIndicator={false} contentContainerStyle={styles.scroll}>
      <Pressable accessible={false} onPress={() => Keyboard.dismiss()} style={styles.form}>
        <View style={styles.hero}><View style={styles.tile}><Icon name={machine ? machineGlyph(machine.icon) : 'monitor'} size={30} color={machine ? colors.ink : colors.ink3} /></View>{machine && <Text numberOfLines={1} ellipsizeMode="middle" style={styles.caption}>{machine.baseUrl}</Text>}</View>
        <PairingForm value={link} error={shown} busy={false} onChange={edit} onSubmit={() => review(link)} onPaste={() => { void paste(); }} onScan={() => { void scan(); }} submitLabel={null}
          tokens={{ foreground: colors.ink, background: colors.bg, accent: colors.accent, error: colors.attn, muted: colors.ink3, border: colors.line, surface: colors.sunk, fontSize: 15.5, fontFamily: type.body.fontFamily }}
          scan={<Button label="Scan QR code" icon="qr-code" variant="primary" onPress={scan} />}
          input={<TextInput accessibilityLabel="Pairing link" placeholder="Pairing link" placeholderTextColor={colors.ink3} autoCapitalize="none" autoCorrect={false} keyboardType="url" value={link} onChangeText={edit} onSubmitEditing={() => { if (link.trim()) review(link); }} style={styles.link} />}
          errorContent={alert ?? undefined} />
      </Pressable>
    </KeyboardAwareScrollView>
  </Page>;
}
export function Machines() {
  const runtime = useRuntime(), navigation = useLiveNavigation(), state = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot);
  const [error, setError] = useState<string>();
  useMachineBanner(state.machines.filter(machine => machine.state === 'paired').map(machine => machine.environmentId));
  const shown = error ?? state.error, toast = useToast();
  async function copyDebugInfo() {
    const text = debugInfoText({
      app: 'Mini', release: appRelease(), platform: `${Platform.OS} ${Platform.Version}`, device: runtime.identity?.read().name, at: Date.now(),
      machines: state.machines.map(machine => ({ name: machine.name, environmentId: machine.environmentId, baseUrl: machine.baseUrl, state: machine.state, status: runtime.machines.status(machine.environmentId), lastEvent: machine.history[0] })),
    });
    try { toast(await Clipboard.setStringAsync(text) ? 'Copied' : 'Couldn’t copy'); }
    catch (failure) { toast(`Couldn’t copy: ${message(failure)}`); }
  }
  return <Page title="Machines" scroll>
    <ThisPhoneRow />
    {!!state.machines.length && <Group>{state.machines.map(machine => <MachineRow key={machine.environmentId} machine={machine} />)}</Group>}
    <Group>
      <Row title="Add a machine" icon="qr-code" end={<Icon name="chevron-right" size={16} color={colors.ink3} />} onPress={() => navigation.push('PairMachine', {})} />
      <Row title="Copy debug info" icon="copy" onPress={() => { void copyDebugInfo(); }} />
    </Group>
    {shown && <Text accessibilityRole="alert" style={styles.alert}>{shown}</Text>}
    {(state.unsaved || (state.error && runtime.reload)) && <View style={styles.retry}>{state.unsaved ? <Button small label="Retry saving machine" variant="quiet" onPress={async () => { setError(undefined); await runtime.retryPairing().catch(failure => setError(String(failure))); }} /> : <Button small label="Retry loading machines" variant="quiet" onPress={async () => { setError(undefined); await runtime.reload?.().catch(failure => setError(String(failure))); }} />}</View>}
    {!state.machines.length && <View style={styles.empty}><Icon name="monitor" color={colors.ink3} /><Text style={type.body}>No machines yet</Text></View>}
  </Page>;
}
const styles = themed(() => StyleSheet.create({
  scroll: { flexGrow: 1 },
  form: { flexGrow: 1, justifyContent: 'center', gap: 12, paddingHorizontal: 20, paddingBottom: 92 },
  hero: { alignItems: 'center', gap: 10, marginBottom: 20 },
  tile: { width: 72, height: 72, borderRadius: 24, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk },
  link: { ...type.body, lineHeight: undefined, flex: 1, alignSelf: 'stretch', minWidth: 0 },
  alert: { ...type.meta, lineHeight: 18, color: colors.attn, paddingHorizontal: 8 },
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 8, paddingHorizontal: 20 },
  heading: { ...type.label, fontSize: 19, textAlign: 'center', marginTop: 10 },
  actions: { alignSelf: 'stretch', gap: 8, marginTop: 24 },
  dock: { position: 'absolute', left: 0, right: 0, bottom: 0 },
  dockContent: { paddingHorizontal: 20 },
  code: { fontFamily: 'IBMPlexMono-Regular', color: colors.ink2 },
  retry: { alignItems: 'flex-start', paddingHorizontal: 6 },
  empty: { alignItems: 'center', gap: 12, padding: 28 },
  sheetBody: { gap: 14 },
  caption: { ...type.body, fontSize: 14, color: colors.ink2, textAlign: 'center' },
  viewfinder: { alignSelf: 'center', width: '82%', aspectRatio: 1, borderRadius: 28, overflow: 'hidden', backgroundColor: colors.sunk, alignItems: 'center', justifyContent: 'center' },
}));
