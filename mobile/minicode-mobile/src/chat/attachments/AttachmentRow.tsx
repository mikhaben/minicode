import { memo, useRef, useState, type ReactNode } from 'react';
import { ScrollView, StyleSheet, View } from 'react-native';
import { attachmentCategory } from '@minicode/core';
import type { Attachment, NoteComposerCard } from '@minicode/protocol';
import type { UploadItem } from '../../data/commands';
import { fileSource } from '../queuedEdits';
import { AttachmentTile } from './AttachmentTile';

const NO_FILES: readonly Attachment[] = [];


/** The dock's side padding the row bleeds through (ChatScreen `dockContent`). */
const BLEED = 12;
const TILE_GAP = 8;
const TILES_TOP = 6;
const TILES_BOTTOM = 10;

export function useRowEndFit(rowShown: boolean) {
  const [room, setRoom] = useState<number>();
  const [width, setWidth] = useState<number>();
  return { fits: rowShown && room !== undefined && width !== undefined && width <= room, onRoom: setRoom, onWidth: setWidth };
}

/**
 * The composer's attachment strip (mockup `.attrow`, D76): every picked file and the note card as
 * removable tiles in a full-bleed horizontal scroller aligned with the field.
 */
export const AttachmentRow = memo(function AttachmentRow({ kept = NO_FILES, items, noteCard, onRemoveKept, onRemove, onRetry, onRemoveNote, end, onRoom }: {
  /** A queued message's own files, ahead of the ones picked for its edit (`queuedEdits`). */
  kept?: readonly Attachment[]; onRemoveKept?: (file: Attachment) => void;
  items: readonly UploadItem[]; noteCard?: NoteComposerCard; onRemove: (id: string) => void; onRetry: (id: string) => void; onRemoveNote: () => void;
  end?: ReactNode; onRoom?: (room: number) => void;
}) {
  const widths = useRef({ row: 0, tiles: 0 });
  if (!kept.length && !items.length && !noteCard) return null;
  const reportRoom = () => onRoom?.(widths.current.row - widths.current.tiles - TILE_GAP);
  return <View><ScrollView testID="attachment-row" horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" style={styles.row} contentContainerStyle={styles.content}
    onLayout={event => { widths.current.row = event.nativeEvent.layout.width; reportRoom(); }}
    onContentSizeChange={width => { widths.current.tiles = width; reportRoom(); }}>
    {kept.map(file => <AttachmentTile key={fileSource(file)} edge="composer" kind={attachmentCategory(file.name, file.mimeType)} name={file.name} origin={file.origin} onRemove={() => onRemoveKept?.(file)} />)}
    {items.map(item => <AttachmentTile key={item.id} edge="composer" kind={item.kind} name={item.name} {...(item.kind === 'image' ? { imageUri: item.uri } : {})}
      {...(item.state === 'uploading' ? { progress: item.progress } : {})} failed={item.state === 'failed'}
      onRemove={() => onRemove(item.id)} onRetry={() => onRetry(item.id)} />)}
    {noteCard && <AttachmentTile edge="composer" kind="note" name={noteCard.title || 'Untitled'} onRemove={onRemoveNote} />}
  </ScrollView>
  {end && <View testID="attachment-row-end" pointerEvents="box-none" style={styles.end}>{end}</View>}
  </View>;
});
const styles = StyleSheet.create({
  row: { marginHorizontal: -BLEED },
  content: { gap: TILE_GAP, paddingHorizontal: BLEED, paddingTop: TILES_TOP, paddingBottom: TILES_BOTTOM },
  end: { position: 'absolute', right: 0, top: TILES_TOP, bottom: TILES_BOTTOM, justifyContent: 'center' },
});
