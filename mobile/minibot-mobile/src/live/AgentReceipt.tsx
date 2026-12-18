import { useState } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import type { AgentReceipt as Receipt } from '@minicode/minibot';
import { AgentStatus } from '../ui/AgentStatus';
import { FaceGlyph } from '../ui/FaceGlyph';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { useMessageMenu } from '../home/MessageMenu';
import { liveModals } from '../modals/modals';
import { useRuntime } from './runtime';
import { Markdown } from './Markdown';

export function AgentReceipt({ receipt, queued = false, onOpen }: { receipt: Receipt; queued?: boolean; onOpen?(): void }) {
  const [expanded, setExpanded] = useState(false), { synthetic } = useRuntime();
  const menu = useMessageMenu(receipt.copyText, () => liveModals.openUntilClosed('message-menu', {}), synthetic);
  const view = receipt.view;
  return <View style={styles.receipt}>
    <Pressable accessibilityRole={receipt.body || onOpen ? 'button' : undefined} accessibilityLabel={`Report from ${receipt.title}, ${view.work.label}${queued ? ', Queued' : ''}`} accessibilityState={receipt.body ? { expanded } : undefined} accessibilityActions={[{ name: 'menu', label: 'Message actions' }]} onAccessibilityAction={menu.open} onLongPress={menu.longPress} onPress={receipt.body ? () => setExpanded(!expanded) : onOpen} style={[styles.line, expanded && styles.open]}>
      <FaceGlyph size={20} shapeId={receipt.mascot.shape} color={receipt.mascot.color} stateTone={view.tone} /><Text numberOfLines={1} style={styles.name}>{receipt.title}</Text>
      <AgentStatus view={view} size="line" settled />
      {queued && <Text style={styles.queued}>Queued</Text>}{(receipt.body || onOpen) && <View style={expanded ? styles.flipped : undefined}><Icon name={receipt.body ? 'chevron-down' : 'chevron-right'} size={13} color={colors.ink3} /></View>}
    </Pressable>
    {expanded && receipt.body && <View style={styles.more}><View style={styles.body}><Markdown text={receipt.body} streaming={false} onMenu={menu.open} /></View>{onOpen && <Pressable accessibilityRole="button" accessibilityLabel="Open conversation" style={styles.link} onPress={onOpen}><Text style={styles.linkText}>Open conversation</Text><Icon name="chevron-right" size={15} color={colors.ink} /></Pressable>}</View>}
  </View>;
}

// Round-7 .rp-line, .rp-body and .rp-act; native touch targets follow the other feed controls.
const styles = themed(() => StyleSheet.create({
  receipt: { alignSelf: 'stretch', minWidth: 0 },
  flipped: { transform: [{ rotate: '180deg' }] },
  line: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: Platform.OS === 'android' ? 48 : 44, marginLeft: -8, paddingHorizontal: 8, borderRadius: 12 },
  open: { backgroundColor: colors.surface },
  name: { ...type.label, fontSize: 13.5, flexShrink: 1 },
  queued: { ...type.label, fontSize: 12, color: colors.ink2, backgroundColor: colors.sunk, borderRadius: 999, paddingVertical: 2, paddingHorizontal: 8 },
  more: { gap: 8, marginTop: 8 }, body: { padding: 16, borderRadius: 20, backgroundColor: colors.surface },
  link: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: 4, minHeight: Platform.OS === 'android' ? 48 : 44, paddingHorizontal: 12, borderRadius: 999, backgroundColor: colors.sunk },
  linkText: { ...type.label, fontSize: 13 },
}));
