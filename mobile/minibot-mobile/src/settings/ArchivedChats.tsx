import { Platform, Pressable, StyleSheet, Text, View, type AccessibilityActionEvent } from 'react-native';
import * as Haptics from 'expo-haptics';
import type { ModalContentProps } from '@minicode/modals';
import { Sheet } from '../modals/Sheet';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Row } from './controls';

export type ArchivedChatAction = 'restore' | 'delete';
export type ArchivedChatSheetDef = { props: { title: string; enabled: boolean }; result: ArchivedChatAction; data: undefined };

const ROW_ACTIONS = [{ name: 'menu', label: 'Archived chat actions' }];

export function ArchivedChatRow({ title, when, onActions, onOpen }: { title: string; when: string; onActions(): void; onOpen?(): void }) {
  const open = () => { void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium); onActions(); };
  const onAction = (event: AccessibilityActionEvent) => { if (event.nativeEvent.actionName === 'menu') onActions(); };
  return <Pressable testID="archived-chat" accessibilityRole={onOpen ? 'button' : undefined} accessibilityLabel={when ? `${title}, ${when}` : title} accessibilityActions={ROW_ACTIONS} onAccessibilityAction={onAction} onPress={onOpen} onLongPress={open} style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
    <Text numberOfLines={1} style={styles.title}>{title}</Text>
    <Text numberOfLines={1} style={styles.when}>{when}</Text>
  </Pressable>;
}

export function ArchivedChatSheet({ title, enabled, resolve }: ArchivedChatSheetDef['props'] & ModalContentProps<ArchivedChatSheetDef>) {
  return <Sheet title={title}><View testID="archived-chat-actions" style={styles.actions}>
    <Row title="Restore" icon="history" disabled={!enabled} onPress={() => resolve('restore')} />
    <Row title="Delete" icon="trash-2" color={colors.attn} disabled={!enabled} onPress={() => resolve('delete')} />
  </View></Sheet>;
}

export function DeleteAllAction({ label, disabled, onPress }: { label: string; disabled: boolean; onPress(): void }) {
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled }} disabled={disabled} onPress={() => { onPress(); }} style={styles.allTarget}>
    {({ pressed }) => <View style={[styles.all, (pressed || disabled) && styles.allDim]}><Text style={styles.allText}>Delete all</Text></View>}
  </Pressable>;
}

const styles = themed(() => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12, minHeight: 52, paddingHorizontal: 16, paddingVertical: 8 },
  pressed: { backgroundColor: colors.sunk },
  title: { ...type.label, fontFamily: 'Inter-Medium', fontSize: 15, flexShrink: 1 },
  when: { ...type.body, fontSize: 13, lineHeight: 18.85, color: colors.ink3, flexShrink: 0 },
  actions: { marginHorizontal: -14 },
  allTarget: { minHeight: Platform.OS === 'android' ? 48 : 44, justifyContent: 'center' },
  all: { minHeight: 32, paddingHorizontal: 12, borderRadius: 16, justifyContent: 'center', backgroundColor: colors.sunk },
  allDim: { opacity: 0.5 },
  allText: { ...type.label, fontSize: 13, color: colors.attn },
}));
