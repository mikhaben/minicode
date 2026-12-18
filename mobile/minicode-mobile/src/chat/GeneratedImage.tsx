import { useState } from 'react';
import { Image, StyleSheet, Text, View } from 'react-native';
import type { ImageRef } from '@minicode/protocol';
import type { ThemeTokens } from '@minicode/theme';
import { useBlobImage, type NoteImageRef } from '../data/blobCache';
import type { MachineKey } from '../data/machines';
import { Lru } from '../data/storeKit';
import { Button } from '../ui/Button';
import { useAnnouncement } from '../ui/useAnnouncement';
import { font, lineHeight, radius, size, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


/** Policy (PC-18): image shapes kept, as many as the segment and highlight caches keep entries. */
const IMAGE_RATIO_ENTRIES = 256;
/**
 * Each image's width over height once it has loaded, by machine and blob. The wire gives no size,
 * so a first load grows the image once; showing it again starts at its own height, and an open
 * chat does not move under it.
 */
const ratios = new Lru<string, number>(IMAGE_RATIO_ENTRIES);

/**
 * An image the agent generated (desktop `GeneratedImage`, D85) or a note's own image, from the
 * blob file cache (D49, D71): a caption while it loads or fails, the named limit with Load for an
 * image over the preview size, then the cached file.
 */
export function GeneratedImage({ machineKey, image }: { machineKey: MachineKey; image: ImageRef | (NoteImageRef & { alt?: string }) }) {
  const styles = useStyles(makeStyles);
  const blob = useBlobImage(machineKey, image);
  const [failed, setFailed] = useState<string>();
  const error = blob.state === 'error' ? blob.error : failed;
  const key = `${machineKey}\n${image.blobId}`;
  const [ratio, setRatio] = useState(() => ratios.get(key) ?? 1);
  useAnnouncement(error ? `${image.name}: ${error}` : undefined);
  if (blob.state === 'too-large') return <View style={styles.box}>
    <Text selectable style={styles.caption}>{image.name}: {blob.error}</Text>
    <Button small label="Load" onPress={blob.load} />
  </View>;
  return <View style={styles.box}>
    {blob.uri && !error ? <Image accessible accessibilityLabel={image.alt || image.name} source={{ uri: blob.uri }} style={[styles.image, { aspectRatio: ratio }]}
      onLoad={event => { const { width, height } = event.nativeEvent.source; if (width > 0 && height > 0) { ratios.set(key, width / height); setRatio(width / height); } }}
      onError={() => setFailed('Image could not be displayed')} />
      : <Text accessibilityRole={error ? 'alert' : undefined} selectable style={styles.caption}>{image.name}: {error || 'Loading image'}</Text>}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  box: { gap: space.sm },
  image: { width: '100%', minHeight: size.hit, borderRadius: radius.lg },
  caption: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta },
});
