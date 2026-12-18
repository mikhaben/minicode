import { PairingForm, useFieldError } from '@minicode/ui-native';
import * as Clipboard from 'expo-clipboard';
import * as Haptics from 'expo-haptics';
import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';
import { Keyboard, Pressable, StyleSheet, Text, View } from 'react-native';
import { KeyboardAwareScrollView, KeyboardStickyView, type KeyboardAwareScrollViewRef } from 'react-native-keyboard-controller';
import { checkPairingLink, clipboardLink, isPairingLink, pairWithHost, type PairedHost } from '@minicode/host/pairing';
import { MINICODE_APP } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { pairingFetch } from '../app/sourceRuntime';
import { deviceIdentity } from '../data/deviceIdentity';
import { deviceKey, savePairing, trackPairing, type MachineWorkStore, type SavedMachine, type SaveResult } from '../data/machineList';
import { useMachineState } from '../data/machines';
import { errorMessage } from '../app/types';
import { closeSheet, openSheet } from '../sheets/sheetContext';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { KeyboardInput } from '../ui/KeyboardInput';
import { machineIconName } from '../ui/MachineIcon';
import { HeaderBand, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { PairingLayout } from '../ui/PairingLayout';
import { useAnnouncement } from '../ui/useAnnouncement';
import { font, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';

function Copy({ title, text }: { title: string; text: string }) {
  const styles = useStyles(makeStyles);
  return <View style={styles.copy}>
    <Text accessibilityRole="header" style={styles.strong}>{title}</Text>
    <Text style={styles.text}>{text}</Text>
  </View>;
}

/** `address`: the machine an exchange in flight pairs with, so a page opened meanwhile shows it. */
export type PairingState = { pending: boolean; credential?: PairedHost; message?: string; address?: string };
export type PairingRecovery = { state: PairingState; setState: Dispatch<SetStateAction<PairingState>> };
/**
 * Add a machine (mockup app.js:569-574): scan its QR code, or paste or type its pairing link, then
 * confirm the address and pair. Connect (`machine`) pairs a saved machine again into its entry and
 * refuses a link for another machine. The form centers its title above Scan and the field: Connect's
 * is the machine's saved icon, name and address, Add a machine's the default machine icon, dimmed.
 * The scanner opens from Scan QR code. Errors show under the field: one clears when the field changes, the clipboard's
 * after `CLIPBOARD_ERROR_MS`, and all of them when the page is left, except a failed save's, which
 * stays with its credential. The credential and any failed save live above the route (mobile-app
 * D37), so leaving the page never loses them. The button that started the exchange or the save
 * shows it running.
 */
export function PairScreen({ machine, client, onDone, focused, recovery }: { machine?: SavedMachine; client: MachineWorkStore; onDone: () => void; focused: boolean; recovery: PairingRecovery }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { top, bottom } = useScreenInsets();
  const [link, setLink] = useState('');
  const [fieldError, setFieldError] = useFieldError();
  const [confirmation, setConfirmation] = useState<{ link: string; baseUrl: string }>();
  // The machine just paired, named as it calls itself once it answers.
  const [paired, setPaired] = useState<{ id: string; name: string }>();
  const pairedName = useMachineState(paired?.id ?? '')?.name ?? paired?.name;
  const scroller = useRef<KeyboardAwareScrollViewRef>(null);
  const [alertHeight, setAlertHeight] = useState(0);
  const confirming = useRef(false);
  const scanning = useRef(false);
  const { pending, message, credential: unsaved, address } = recovery.state;
  const setState = recovery.setState;
  function update(value: Partial<PairingState>) { setState(previous => ({ ...previous, ...value })); }
  const clearErrors = useCallback(() => {
    setFieldError(undefined);
    setState(previous => previous.message && !previous.credential ? { ...previous, message: undefined } : previous);
  }, [setFieldError, setState]);
  const busy = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      clearErrors();
      if (scanning.current) closeSheet();
    };
  }, [clearErrors]);
  useEffect(() => { if (!focused) clearErrors(); }, [focused, clearErrors]);
  const shown = fieldError?.text ?? message;
  useAnnouncement(shown);
  /**
   * Finishes saving a pairing from `saving`, its first attempt. A reset machine whose replaced entry
   * holds work asks once; declined, nothing is saved, and the machine keeps this iPhone listed until
   * its device key pairs again (root D07) or the owner revokes it there.
   */
  async function save(host: PairedHost, saving: Promise<SaveResult> = savePairing(host, client)) {
    try {
      const saved = await saving;
      if (saved.kind === 'confirm') {
        if (!await openSheet('reset-confirm', { name: saved.name, work: saved.work }).catch(() => undefined)) {
          update({ credential: undefined, message: `Not saved. Revoke this iPhone on ${saved.name}: minicode-host devices revoke ${host.deviceId}` });
          return;
        }
        await savePairing(host, client, { confirmed: true });
      }
      update({ credential: undefined, message: undefined });
      if (mounted.current) setPaired({ id: host.environmentId, name: machine?.name ?? host.name });
    } catch (error) {
      update({ credential: host, message: `${errorMessage(error)}. Retry saving, or revoke this device on the host: minicode-host devices revoke ${host.deviceId}` });
    }
  }
  function edit(value: string) {
    setLink(value);
    clearErrors();
  }
  function review(input: string) {
    if (busy.current || pending || unsaved || confirming.current || !focused) return;
    const checked = checkPairingLink(input, machine);
    if ('error' in checked) { setFieldError({ text: checked.error }); return; }
    confirming.current = true; setConfirmation(checked); clearErrors();
  }
  async function paste() {
    try {
      const read = clipboardLink(await Clipboard.getStringAsync());
      if (!mounted.current) return;
      if ('error' in read) { setFieldError(read.error); return; }
      edit(read.link);
      const checked = checkPairingLink(read.link, machine);
      if ('error' in checked) setFieldError({ text: checked.error });
    } catch (error) { if (mounted.current) setFieldError({ text: errorMessage(error) }); }
  }
  async function scan() {
    if (scanning.current) return;
    scanning.current = true;
    setFieldError(undefined);
    const scanned = await openSheet('pair-scan', {}).catch(() => undefined);
    scanning.current = false;
    if (!scanned || !mounted.current) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    edit(scanned);
    review(scanned);
  }
  async function pair() {
    if (busy.current || pending || unsaved || !confirmation || !focused) return;
    const { link: confirmed, baseUrl } = confirmation;
    busy.current = true; update({ pending: true, message: undefined, address: baseUrl });
    setConfirmation(undefined); confirming.current = false;
    try {
      // The exchange and the first save attempt are one tracked pairing; a confirm it asks for waits outside it.
      const { host, saving } = await trackPairing((async () => {
        const { name, icon, updatedAt } = deviceIdentity();
        const host = await pairWithHost(pairingFetch, confirmed, { name, kind: 'mobile', app: MINICODE_APP, key: await deviceKey(), ...(icon ? { icon } : {}), updatedAt });
        const saving = savePairing(host, client);
        await saving.catch(() => {});
        return { host, saving };
      })());
      await save(host, saving);
    } catch (error) { update({ message: errorMessage(error) }); }
    finally { busy.current = false; update({ pending: false, address: undefined }); }
  }
  // The address being confirmed, or the one an exchange in flight pairs with.
  const pairing = pending && !unsaved ? address : undefined;
  const asking = confirmation?.baseUrl ?? pairing;
  const form = !paired && !asking && !unsaved;
  // An error that appears while the keyboard is up raises the field's clearance; scroll to keep both
  // above Continue. Optional because the library's Jest mock is a plain ScrollView.
  useEffect(() => { if (shown) scroller.current?.assureFocusedInputVisible?.(); }, [shown, alertHeight]);
  const alert = (centered: boolean) => shown ? <Text accessibilityRole="alert" selectable style={[styles.message, centered && styles.centered]}>{shown}</Text> : null;
  if (!form) return <View style={styles.page}>
    <PairingLayout actions={paired ? <Button label="Done" variant="primary" onPress={onDone} />
      : asking ? <>
        <Button label="Pair" variant="primary" loading={!!pairing} disabled={!focused} onPress={() => { void pair(); }} />
        <Button label="Cancel" disabled={!!pairing} onPress={() => { setConfirmation(undefined); confirming.current = false; clearErrors(); }} />
      </> : <Button label="Retry saving host" variant="primary" loading={pending} onPress={() => {
        if (busy.current || pending || !unsaved) return;
        busy.current = true; update({ pending: true, message: undefined });
        void save(unsaved).finally(() => { busy.current = false; update({ pending: false }); });
      }} />}>
      {paired ? <>
        <Icon name="check" size={60} color={theme.done} />
        <Copy title={`Paired with ${pairedName}`} text="The token is saved in your Keychain." />
      </> : asking ? <Copy title={asking} text="Pair with this machine?" />
        : <>
          <Text accessibilityRole="header" style={styles.strong}>{unsaved?.baseUrl}</Text>
          {alert(true)}
        </>}
    </PairingLayout>
    <PageHeader title={machine ? `Connect ${machine.name}` : 'Add a machine'} />
  </View>;
  return <View style={styles.page}>
    <KeyboardAwareScrollView ref={scroller} bottomOffset={DOCK_CLEARANCE + (shown ? alertHeight + space.md : 0)} keyboardShouldPersistTaps="handled"
      showsVerticalScrollIndicator={false} contentContainerStyle={styles.scroll}>
      {/* Free space: a tap here puts the keyboard away. It ends above Continue, so the block centers between the header and the dock. */}
      <Pressable testID="pair-form" accessible={false} onPress={() => Keyboard.dismiss()}
        style={[styles.form, { paddingTop: top, paddingBottom: bottom + size.button + space.md }]}>
        <View style={styles.hero}>
          <View testID="pair-machine-icon" style={styles.tile}>
            <Icon name={machineIconName(machine?.icon)} size={HERO_GLYPH} color={machine ? theme.text : theme.textTertiary} />
          </View>
          <Text accessibilityRole="header" numberOfLines={2} style={styles.name}>{machine?.name ?? 'Add a machine'}</Text>
          {machine && <Text numberOfLines={1} ellipsizeMode="middle" style={styles.address}>{machine.baseUrl}</Text>}
        </View>
        <PairingForm value={link} error={shown} busy={pending} onChange={edit} onSubmit={() => review(link)} onPaste={() => { void paste(); }} onScan={() => { void scan(); }}
          tokens={{ foreground: theme.text, background: theme.bg, accent: theme.accent, caret: theme.accent, error: theme.failed, muted: theme.textTertiary, border: theme.strokeControl, surface: theme.fillSubtle, fontSize: font.body }}
          scan={<Button label="Scan QR code" icon="qr" variant="primary" onPress={() => { void scan(); }} />}
          input={<KeyboardInput accessibilityLabel="Pairing link" placeholder="Pairing link" placeholderTextColor={theme.textTertiary} autoCapitalize="none" autoCorrect={false}
            keyboardType="url" value={link} onChangeText={edit} onSubmitEditing={() => { if (link.trim()) review(link); }} style={styles.input} />}
          errorContent={shown ? <View onLayout={event => setAlertHeight(event.nativeEvent.layout.height)}>{alert(false)}</View> : undefined}
          submitLabel={null} />
      </Pressable>
    </KeyboardAwareScrollView>
    <KeyboardStickyView style={styles.dock} offset={{ closed: 0, opened: bottom - space.md }}>
      <View style={[styles.dockContent, { paddingBottom: bottom }]}>
        <Button label="Continue" variant="primary" disabled={!isPairingLink(link)} onPress={() => review(link)} />
      </View>
    </KeyboardStickyView>
    {/* The hero names the page, so the band carries no title. */}
    <HeaderBand>{null}</HeaderBand>
  </View>;
}
/** How far above the keyboard the focused field stays: Continue rides `space.md` above it, with `space.md` between them. */
const DOCK_CLEARANCE = size.button + 2 * space.md;
/** The mockup's empty-state tile draws 28 pt inside 64 pt; the hero keeps that ratio at 72 pt. */
const HERO_TILE = 72;
const HERO_GLYPH = 32;
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1 },
  scroll: { flexGrow: 1 },
  form: { flexGrow: 1, justifyContent: 'center', gap: space.md, paddingHorizontal: 20 },
  hero: { alignItems: 'center', marginBottom: space.xl },
  tile: { width: HERO_TILE, height: HERO_TILE, borderRadius: radius.xl, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.fillSubtle, borderWidth: 1, borderColor: theme.strokeControl },
  name: { marginTop: space.lg, textAlign: 'center', color: theme.text, fontSize: font.emptyTitle, fontWeight: '600' },
  address: { marginTop: space.xs, textAlign: 'center', color: theme.textTertiary, fontSize: font.bodySmall },
  input: { flex: 1, alignSelf: 'stretch', color: theme.text, fontSize: font.body },
  dock: { position: 'absolute', left: 0, right: 0, bottom: 0 },
  dockContent: { paddingHorizontal: 20 },
  copy: { marginTop: 22, marginHorizontal: 10, gap: 4 },
  text: { textAlign: 'center', color: theme.textTertiary, fontSize: 15, lineHeight: 22 },
  strong: { textAlign: 'center', color: theme.text, fontSize: 19, fontWeight: '600' },
  message: { alignSelf: 'stretch', marginHorizontal: 4, color: theme.failed, fontSize: 15, lineHeight: 22 },
  centered: { marginTop: space.md, textAlign: 'center' },
});
