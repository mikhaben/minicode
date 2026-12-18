import { memo } from 'react';
import { Image, StyleSheet, Text, View } from 'react-native';
import type { QueuedFile } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { attachmentCategory, normalizeImageMime, originMark } from '@minicode/core';
import type { Attachment } from '@minicode/protocol';
import { isCachedImageType, useBlobImage, type CachedImageRef } from '../data/blobCache';
import type { MachineKey } from '../data/machines';
import { font, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { FileIcon } from './FileIcon';
import { Icon } from '../ui/Icon';

function FileChip({ file }: { file: Attachment }) {
  const styles = useStyles(makeStyles);
  const fromComputer = !!originMark(file.origin, 'mobile');
  return <View testID="queued-file" accessible accessibilityLabel={fromComputer ? `${file.name}, from a computer` : file.name} style={styles.file}>
    <FileIcon name={file.name} size={12} />
    {fromComputer && <View accessibilityLabel="From a computer"><Icon name="laptop" size={12} /></View>}
    <Text numberOfLines={1} style={styles.name}>{file.name}</Text>
  </View>;
}

/** A queued image as its 20 pt picture from the file cache, its chip while that reads or when it can't. */
function QueuedThumb({ machineKey, file, source }: { machineKey: MachineKey; file: Attachment; source: CachedImageRef }) {
  const styles = useStyles(makeStyles);
  const blob = useBlobImage(machineKey, source);
  if (!blob.uri) return <FileChip file={file} />;
  const fromComputer = !!originMark(file.origin, 'mobile');
  return <View testID="queued-file" accessible accessibilityLabel={fromComputer ? `${file.name}, from a computer` : file.name} style={styles.picture}>
    <Image source={{ uri: blob.uri }} style={styles.thumb} />
    {fromComputer && <View accessibilityLabel="From a computer"><Icon name="laptop" size={12} /></View>}
  </View>;
}

/**
 * A queued message's files on its line, whichever device queued it: each image as its picture
 * (desktop `AttachmentChip` small), every other file as its type's icon and its name.
 */
export const QueuedFiles = memo(function QueuedFiles({ machineKey, files }: { machineKey?: MachineKey; files?: readonly QueuedFile<Attachment>[] }) {
  const styles = useStyles(makeStyles);
  if (!files?.length) return null;
  return <View style={styles.files}>
    {files.map(({ key, file }) => {
      const mimeType = normalizeImageMime(file.mimeType);
      const source = file.blobId ? { blobId: file.blobId } : file.path ? { path: file.path } : undefined;
      if (machineKey && source && attachmentCategory(file.name, file.mimeType) === 'image' && isCachedImageType(mimeType)) {
        return <QueuedThumb key={key} machineKey={machineKey} file={file} source={{ ...source, name: file.name, mimeType, size: file.size }} />;
      }
      return <FileChip key={key} file={file} />;
    })}
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  files: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', gap: 4 },
  file: { flexDirection: 'row', alignItems: 'center', gap: 4, maxWidth: 160, paddingVertical: 2, paddingLeft: 4, paddingRight: 6, borderRadius: radius.xs, backgroundColor: theme.fillHover },
  name: { flexShrink: 1, color: theme.textSecondary, fontSize: font.meta },
  picture: { flexDirection: 'row', alignItems: 'center', gap: 4 },
  thumb: { width: 20, height: 20, borderRadius: radius.xs, borderWidth: StyleSheet.hairlineWidth, borderColor: theme.fillControl, backgroundColor: theme.fillHover },
});
