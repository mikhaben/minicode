import { useEffect, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { MACHINE_ICONS } from '@minicode/core';
import { MACHINE_ICON_GLYPHS } from '@minicode/minibot';
import type { ModalContentProps } from '@minicode/modals';
import { liveModals, type LiveModalDefs } from '../modals/modals';
import { Sheet, SheetActions, SheetField } from '../modals/Sheet';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';

/** Runs a save and closes on success; closing closes the top sheet, so a save that lands after this one was dismissed closes nothing. */
function useSave() {
  const [busy, setBusy] = useState(false), [error, setError] = useState<string>(), shown = useRef(true);
  useEffect(() => { shown.current = true; return () => { shown.current = false; }; }, []);
  async function run(save: () => Promise<string | undefined>) {
    setBusy(true); setError(undefined);
    const failure = await save();
    if (!shown.current) return;
    setBusy(false);
    if (failure) setError(failure); else liveModals.close();
  }
  return { busy, error, run };
}
/** A machine's or this phone's name; it saves only the name. */
export function RenameSheet({ label, value, chars, required, placeholder, onSave }: ModalContentProps<LiveModalDefs['rename']> & LiveModalDefs['rename']['props']) {
  const [name, setName] = useState(value), { busy, error, run } = useSave();
  const ready = !busy && (!required || !!name.trim());
  function save() {
    if (!ready) return;
    if (name.trim() === value.trim()) { liveModals.close(); return; }
    void run(() => onSave(name.trim()));
  }
  return <Sheet title="Rename">
    <SheetField accessibilityLabel={label} value={name} maxLength={chars} placeholder={placeholder} autoCorrect={false} autoFocus selectTextOnFocus editable={!busy} returnKeyType="done" onChangeText={setName} onSubmitEditing={save} />
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    <SheetActions><Button label="Save" variant="ink" disabled={!ready} onPress={save} /></SheetActions>
  </Sheet>;
}
/** Six 44 pt-plus cells fit a 375 pt phone's sheet; every row keeps that width, the last one padded with spacers. */
const ICONS_PER_ROW = 6;
/** A machine's or this phone's icon; a pick saves only the icon and closes. */
export function IconSheet({ value, onSave }: ModalContentProps<LiveModalDefs['machine-icon']> & LiveModalDefs['machine-icon']['props']) {
  const [icon, setIcon] = useState(value), { busy, error, run } = useSave();
  function pick(next: string) {
    setIcon(next);
    if (next === value) liveModals.close(); else void run(() => onSave(next));
  }
  const rows = Array.from({ length: Math.ceil(MACHINE_ICONS.length / ICONS_PER_ROW) }, (_, row) => MACHINE_ICONS.slice(row * ICONS_PER_ROW, (row + 1) * ICONS_PER_ROW));
  return <Sheet title="Icon">
    <View accessibilityRole="radiogroup" accessibilityLabel="Icon" style={styles.grid}>
      {rows.map((keys, row) => <View key={row} style={styles.gridRow}>{keys.map(key => <Pressable key={key} accessibilityRole="radio" accessibilityLabel={MACHINE_ICON_GLYPHS[key].label} accessibilityState={{ checked: key === icon, disabled: busy }} disabled={busy} onPress={() => pick(key)}
        style={({ pressed }) => [styles.cell, key === icon && styles.cellOn, { opacity: pressed ? 0.7 : 1 }]}><Icon name={MACHINE_ICON_GLYPHS[key].glyph} size={20} color={key === icon ? colors.ink : colors.ink2} /></Pressable>)}
        {Array.from({ length: ICONS_PER_ROW - keys.length }, (_, index) => <View key={`spacer-${index}`} style={styles.spacer} />)}</View>)}
    </View>
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
  </Sheet>;
}
const styles = themed(() => StyleSheet.create({
  grid: { gap: 8 },
  gridRow: { flexDirection: 'row', gap: 8 },
  spacer: { flex: 1, borderWidth: 1.5, borderColor: 'transparent' },
  cell: { flex: 1, aspectRatio: 1, borderRadius: 14, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk, borderWidth: 1.5, borderColor: 'transparent' },
  cellOn: { borderColor: colors.accent },
  error: { ...type.meta, color: colors.attn },
}));
