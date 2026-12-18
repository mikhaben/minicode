import { memo } from 'react';
import { Image, Pressable, StyleSheet, Text, View } from 'react-native';
import { attachmentExtension, originMark, type AttachmentCategory } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { AttachmentOrigin } from '@minicode/protocol';
import { radius } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Icon } from '../../ui/Icon';
import { FileIcon } from '../FileIcon';


/** What a tile draws (mockup `attTile`, app.js:317-327): a file as core `attachmentCategory` sorts it, or a note card. */
export type TileKind = AttachmentCategory | 'note';
/** The audio tile's bar heights (mockup app.css:656-657). */
const WAVE = [6, 12, 18, 10, 15, 8, 5];
/** Tile edge by surface: the composer, a sent bubble, and a sent message's only image (mockup app.css:645, 662-663). */
const EDGE = { composer: 56, message: 64, hero: 160 } as const;

/** The tile's short label: the extension, at most four letters (mockup app.js:318). */
function extLabel(name: string): string { return attachmentExtension(name).toUpperCase().slice(0, 4); }

export type AttachmentTileProps = {
  origin?: AttachmentOrigin | null;
  kind: TileKind; name: string; edge: keyof typeof EDGE;
  /** A local or cached image file to show. */
  imageUri?: string;
  /** Upload progress from 0 to 1 while it runs. */
  progress?: number;
  failed?: boolean;
  /** A sent file whose bytes are gone from the machine. */
  unavailable?: boolean;
  onRemove?: () => void;
  onRetry?: () => void;
};

/**
 * One attachment tile (mockup `.at`): an image fills it; video, audio, note, archive and other
 * files show their glyph and label. In the composer it carries upload progress, Retry after a
 * failure and a remove button.
 */
export const AttachmentTile = memo(function AttachmentTile({ kind, name, edge, origin, imageUri, progress, failed = false, unavailable = false, onRemove, onRetry }: AttachmentTileProps) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const side = EDGE[edge];
  const ext = extLabel(name);
  const image = kind === 'image' && !!imageUri && !unavailable;
  const state = unavailable ? ', unavailable' : failed ? ', upload failed' : progress !== undefined ? ', uploading' : '';
  let body;
  const label = `${name}${state}`;
  if (image) body = <Image accessible accessibilityRole="image" accessibilityLabel={label} source={{ uri: imageUri }} resizeMode="cover" style={[StyleSheet.absoluteFill, { borderRadius: edge === 'hero' ? radius.lg : radius.md }]} />;
  else if (unavailable) body = <><Icon name="alert" size={20} color={theme.textTertiary} /><Text style={styles.label}>{ext || 'FILE'}</Text></>;
  else if (kind === 'video') body = <><View style={styles.play}><View style={styles.triangle} /></View><Text style={styles.duration}>{ext}</Text></>;
  else if (kind === 'audio') body = <><View style={styles.wave}>{WAVE.map((height, index) => <View key={index} style={[styles.bar, { height }]} />)}</View><Text style={styles.label}>{ext}</Text></>;
  else if (kind === 'note') body = <><Icon name="note2" size={22} color={theme.text} /><Text style={styles.label}>NOTE</Text></>;
  else if (kind === 'archive') body = <><Icon name="archive" size={22} color={theme.textSecondary} /><Text style={styles.label}>{ext}</Text></>;
  else if (kind === 'image') body = <><Icon name="image" size={22} color={theme.textTertiary} /><Text style={styles.label}>{ext}</Text></>;
  else body = <><FileIcon name={name} size={22} /><Text style={styles.label}>{ext || 'FILE'}</Text></>;
  return <View style={[styles.tile, { width: side, height: side, borderRadius: edge === 'hero' ? radius.lg : radius.md }, image && styles.image]}>
    <View testID={`attachment-${kind}`} accessible={!image} accessibilityRole={image ? undefined : 'image'} accessibilityLabel={image ? undefined : label} style={styles.body}>{body}</View>
    {originMark(origin, 'mobile') && <View accessible accessibilityRole="image" accessibilityLabel="From a computer" style={styles.origin}><Icon name="laptop" size={12} color={theme.textTertiary} /></View>}
    {progress !== undefined && !failed && <View style={styles.track} accessibilityElementsHidden>
      <View style={[styles.fill, { width: `${Math.round(Math.min(1, Math.max(0, progress)) * 100)}%` }]} />
    </View>}
    {failed && <Pressable accessibilityRole="button" accessibilityLabel={`Retry ${name}`} onPress={onRetry} style={({ pressed }) => [styles.failed, pressed && styles.pressed]}>
      <Text style={styles.retry}>Retry</Text>
    </Pressable>}
    {onRemove && <Pressable accessibilityRole="button" accessibilityLabel={`Remove ${name}`} hitSlop={8} onPress={onRemove} style={styles.remove}>
      <Icon name="cancel" size={11} color={theme.text} strokeWidth={2.25} />
    </Pressable>}
  </View>;
});

const TILE_BORDER = 1;
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  origin: { position: 'absolute', left: 4, top: 4, borderRadius: radius.xs, padding: 2, backgroundColor: theme.surfaceRaise },
  tile: { backgroundColor: theme.fillHover, borderWidth: TILE_BORDER, borderColor: theme.strokeControl },
  image: { borderColor: theme.strokeSeparator },
  body: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 6 },
  label: { color: theme.textTertiary, fontSize: 9, fontWeight: '700', letterSpacing: 0.5, fontVariant: ['tabular-nums'] },
  play: { width: 22, height: 22, borderRadius: radius.pill, backgroundColor: theme.scrim, alignItems: 'center', justifyContent: 'center' },
  triangle: { marginLeft: 3, borderLeftWidth: 8, borderLeftColor: theme.text, borderTopWidth: 5, borderTopColor: 'transparent', borderBottomWidth: 5, borderBottomColor: 'transparent' },
  duration: { position: 'absolute', right: 5, bottom: 4, color: theme.text, fontSize: 9, fontWeight: '700' },
  wave: { flexDirection: 'row', alignItems: 'center', gap: 2, height: 18 },
  bar: { width: 2.5, borderRadius: radius.pill, backgroundColor: theme.accent },
  track: { position: 'absolute', left: 6, right: 6, bottom: 6, height: 3, borderRadius: radius.pill, backgroundColor: theme.scrim, overflow: 'hidden' },
  fill: { height: 3, backgroundColor: theme.accent },
  failed: { position: 'absolute', top: 0, right: 0, bottom: 0, left: 0, borderRadius: radius.md - TILE_BORDER, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.scrim, borderWidth: 1, borderColor: theme.failed },
  pressed: { opacity: OPACITY.pressed },
  retry: { color: theme.text, fontSize: 11, fontWeight: '700' },
  remove: { position: 'absolute', top: -6, right: -6, width: 20, height: 20, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.surfaceRaise, borderWidth: 2, borderColor: theme.bg, zIndex: 2 },
});
