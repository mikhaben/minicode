import { Pressable, Text, TextInput, View } from 'react-native';
import { RADIUS } from '@minicode/theme';
import type { PairingProps } from './types';
export function PairingForm({ value, error, busy, onChange, onSubmit, onPaste, onScan, tokens, input, scan, submit, submitLabel = 'Continue', children, errorContent }: PairingProps) {
  const text = { color: tokens?.foreground, fontSize: tokens?.fontSize, fontFamily: tokens?.fontFamily };
  return <View style={{ gap: 12 }}>{children}{onScan && (scan ?? <Pressable accessibilityRole="button" accessibilityLabel="Scan QR code" disabled={busy} onPress={onScan}><Text style={text}>Scan QR code</Text></Pressable>)}
    <View style={{ flexDirection: 'row', alignItems: 'center', minHeight: 44, paddingLeft: 12, paddingRight: 4, borderRadius: RADIUS.native.md, borderWidth: 1, borderColor: tokens?.border, backgroundColor: tokens?.surface }}>{input ?? <TextInput selectionColor={tokens?.caret} accessibilityLabel="Pairing link" value={value} editable={!busy} autoCapitalize="none" autoCorrect={false} keyboardType="url" onChangeText={onChange} onSubmitEditing={() => { if (!busy && value.trim()) onSubmit(); }} style={[text, { flex: 1 }]} />}
      <Pressable accessibilityRole="button" accessibilityLabel="Paste" disabled={busy} onPress={onPaste} style={{ paddingVertical: 8, paddingHorizontal: 10, borderRadius: RADIUS.native.sm }}><Text style={[text, { color: tokens?.accent, fontWeight: '600' }]}>Paste</Text></Pressable>
    </View>
    {errorContent ?? (error && <Text accessibilityRole="alert" style={[text, { color: tokens?.error }]}>{error}</Text>)}
    {submit ?? (submitLabel && <Pressable accessibilityRole="button" accessibilityLabel={submitLabel} accessibilityState={{ disabled: busy || !value.trim(), busy }} disabled={busy || !value.trim()} onPress={onSubmit}><Text style={text}>{submitLabel}</Text></Pressable>)}
  </View>;
}
