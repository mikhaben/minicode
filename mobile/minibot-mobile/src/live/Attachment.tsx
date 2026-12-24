import { useEffect, useState } from 'react';
import { Image, Pressable, StyleSheet, Text, View } from 'react-native';
import type { Attachment } from '@minicode/protocol';
import { FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES, filePreviewKind, isSvgFile, originMark, readBlob } from '@minicode/core';
import { useFileOpen } from '@minicode/ui-native';
import { Icon } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { useLiveNavigation, useRuntime } from './runtime';
import { FileChip } from './FileChip';

/** A message's file: a photo, read from its machine, that opens full screen (`sent` is the small thumbnail above your own bubble); any other file as its kind's chip. */
export function TranscriptAttachment({ file, environmentId, sent = false }: { file: Attachment; environmentId: string; sent?: boolean }) {
  const { host } = useRuntime(), navigation = useLiveNavigation(), files = useFileOpen();
  const [result, setResult] = useState<{ key: string; uri?: string; error?: string }>();
  const key = JSON.stringify([environmentId, file.blobId]);
  const uri = result?.key === key ? result.uri : undefined, error = result?.key === key ? result.error : undefined;
  const image = file.mimeType.startsWith('image/') && !isSvgFile(file.name, file.mimeType);
  useEffect(() => {
    if (!image || !file.blobId || file.size > FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES) return;
    const controller = new AbortController();
    void readBlob(host, { id: file.blobId, env: environmentId, signal: controller.signal, size: file.size, accept: mime => mime.startsWith('image/') }).then(blob => {
      if (!controller.signal.aborted) setResult({ key, uri: `data:${blob.mimeType};base64,${blob.chunks.join('')}` });
    }, failure => { if (!controller.signal.aborted) setResult({ key, error: String(failure instanceof Error ? failure.message : failure) }); });
    return () => controller.abort();
  }, [host, file.blobId, file.size, image, environmentId, key]);
  const mark = originMark(file.origin, 'mobile') && <View accessible accessibilityRole="image" accessibilityLabel="From a computer"><Icon name="laptop" size={14} color={colors.ink3} /></View>;
  const chip = <FileChip name={file.name} mimeType={file.mimeType} size={file.size} detail={file.blobId ? undefined : `Path on ${environmentId}: ${file.path}`} />;
  if (!image) return <View style={styles.row}>{files && filePreviewKind(file.name, file.mimeType) ? <Pressable accessibilityRole="button" accessibilityLabel={`View ${file.name}`} onPress={() => files.openFile(file)}>{chip}</Pressable> : chip}{mark}</View>;
  return <View style={styles.row}><Pressable accessibilityRole="button" accessibilityLabel={`View ${file.name}`} onPress={() => file.blobId ? navigation.navigate('Photo', { environmentId, attachment: file }) : files?.openFile(file)} style={[styles.photo, sent && styles.sent]}>
    {uri ? <Image source={{ uri }} accessibilityLabel={file.name} style={styles.image} /> : <View style={styles.loading}><Icon name="image" /><Text numberOfLines={2} style={type.meta}>{error ?? file.name}</Text></View>}
  </Pressable>{mark}</View>;
}
const styles = themed(() => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 4 },
  photo: { width: 252, maxWidth: '100%', height: 200, borderRadius: 12, overflow: 'hidden', backgroundColor: colors.sunk },
  sent: { width: 120, height: 90 },
  image: { width: '100%', height: '100%' }, loading: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 12, gap: 8 },
}));
