import { memo, type ReactNode } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';
import { attachmentCategory, filePreviewKind, normalizeImageMime } from '@minicode/core';
import { useFileOpen, type FileOpen } from '@minicode/ui-native';
import type { Attachment, NoteCard } from '@minicode/protocol';
import { isCachedImageType, useBlobImage, type CachedImageRef } from '../../data/blobCache';
import type { MachineKey } from '../../data/machines';
import { AttachmentTile } from './AttachmentTile';


type Edge = 'message' | 'hero';

function Opens({ file, files, children }: { file: Attachment; files: FileOpen; children: ReactNode }) {
  return <Pressable accessibilityRole="button" accessibilityLabel={`View ${file.name}`} onPress={() => files.openFile(file)}>{children}</Pressable>;
}

/**
 * A sent image from the file cache (D49): its picture once read, the image tile while it
 * reads, the gone state when its blob is, and Load with the named limit for one over the preview size.
 */
function BlobTile({ machineKey, file, source, edge }: { machineKey: MachineKey; file: Attachment; source: CachedImageRef; edge: Edge }) {
  const blob = useBlobImage(machineKey, source);
  const files = useFileOpen();
  const tile = <AttachmentTile edge={edge} kind="image" name={file.name} origin={file.origin} {...(blob.uri ? { imageUri: blob.uri } : {})} unavailable={blob.state === 'error'} />;
  if (blob.state !== 'too-large') return files && blob.state === 'ready' ? <Opens file={file} files={files}>{tile}</Opens> : tile;
  return <Pressable accessibilityRole="button" accessibilityLabel={`Load ${file.name}. ${blob.error ?? ''}`} onPress={blob.load}>{tile}</Pressable>;
}

/**
 * What a sent message carries besides its text (mockup `.u-att`, app.css:562-663): images as
 * thumbnails from the blob cache (one image alone shows large), every other file as its kind's
 * tile, and the note card. A tap opens what the phone can preview.
 */
export const MessageAttachments = memo(function MessageAttachments({ machineKey, attachments, noteCard }: {
  machineKey: MachineKey; attachments?: readonly Attachment[] | null; noteCard?: NoteCard | null;
}) {
  const opener = useFileOpen();
  const files = attachments ?? [];
  if (!files.length && !noteCard) return null;
  const hero = files.length === 1 && !noteCard;
  return <View style={styles.row}>
    {files.map((file, index) => {
      const kind = attachmentCategory(file.name, file.mimeType);
      const edge: Edge = hero && kind === 'image' ? 'hero' : 'message';
      const key = file.blobId ?? file.path ?? `${index}:${file.name}`;
      const source = file.blobId ? { blobId: file.blobId } : file.path ? { path: file.path } : undefined;
      if (kind === 'image' && source && isCachedImageType(normalizeImageMime(file.mimeType))) return <BlobTile key={key} machineKey={machineKey} file={file} source={{ ...source, name: file.name, mimeType: normalizeImageMime(file.mimeType), size: file.size }} edge={edge} />;
      const tile = <AttachmentTile key={key} edge="message" kind={kind} name={file.name} origin={file.origin} />;
      return opener && source && filePreviewKind(file.name, file.mimeType) ? <Opens key={key} file={file} files={opener}>{tile}</Opens> : tile;
    })}
    {noteCard && <AttachmentTile edge="message" kind="note" name={noteCard.title || 'Untitled'} />}
  </View>;
});
const styles = StyleSheet.create({
  row: { flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'flex-end', gap: 6 },
});
