import { StyleSheet, Text, View } from 'react-native';
import { attachmentCategory, attachmentMeta, type AttachmentCategory } from '@minicode/core';
import { Icon, type IconName } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';

const GLYPH: Record<AttachmentCategory, IconName> = { image: 'file-image', video: 'file-video', audio: 'file-audio', archive: 'file-archive', file: 'file-text' };

/** A file that isn't shown as a photo: its kind's glyph (core `attachmentCategory`), its name, and its extension and size or `detail`. */
export function FileChip({ name, mimeType, size, detail, compact = false }: { name: string; mimeType: string; size: number; detail?: string; compact?: boolean }) {
  return <View accessible accessibilityLabel={`${name}, ${detail ?? attachmentMeta(name, size)}`} style={[styles.chip, compact && styles.compact]}>
    <View style={styles.glyph}><Icon name={GLYPH[attachmentCategory(name, mimeType)]} size={compact ? 18 : 20} color={colors.ink} /></View>
    <View style={styles.text}><Text numberOfLines={1} style={[type.label, compact && styles.small]}>{name}</Text><Text numberOfLines={1} style={type.meta}>{detail ?? attachmentMeta(name, size)}</Text></View>
  </View>;
}
const styles = themed(() => StyleSheet.create({
  chip: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: 56, maxWidth: 252, paddingLeft: 8, paddingRight: 14, borderRadius: 14, backgroundColor: colors.sunk },
  compact: { width: 180, height: 70, minHeight: 0, borderRadius: 12 },
  glyph: { width: 36, height: 36, borderRadius: 10, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk2 },
  text: { flexShrink: 1, minWidth: 0 },
  small: { fontSize: 14 },
}));
