import { memo, useMemo, useState } from 'react';
import { Dimensions, View } from 'react-native';
import { blockGap, createReplySplitter, type MarkdownSegment } from '@minicode/ui-native';
import { CodeBody, MarkdownBody, MARKDOWN_INSET, TRANSCRIPT_GUTTER } from './markdownNodes';


type SegmentProps = { segment: MarkdownSegment; gap: number; room: number; scale: number; bleed: number; quiet: boolean };
/** One top-level block of a reply; it re-renders only when its key (source, references, settled) or its place changes (D44, D70). */
const Segment = memo(function Segment({ segment, gap, room, scale, bleed, quiet }: SegmentProps) {
  return segment.kind === 'code' ? <CodeBody segment={segment} gap={gap} /> : <MarkdownBody segment={segment} gap={gap} room={room} scale={scale} bleed={bleed} quiet={quiet} />;
});

/**
 * Markdown on every page of the app, as the chat shows a reply (D16): split into top-level segments
 * from one parse, each memoized, so streaming re-renders only the segment that grows and settled
 * code highlights once. Blocks are spaced by the space above each, so the text has none above its
 * first block or below its last. `quiet` is reasoning's dimmer text; `bleed` is the space between
 * the text and the page's edges, where a wide table scrolls.
 */
export const Markdown = memo(function Markdown({ text, streaming = false, quiet = false, bleed = TRANSCRIPT_GUTTER }: { text: string; streaming?: boolean; quiet?: boolean; bleed?: number }) {
  const [split] = useState(createReplySplitter);
  const segments = useMemo(() => split(text, streaming), [split, text, streaming]);
  // Read, not subscribed: re-rendering text when the text size changes races iOS's own relayout
  // of every Text and leaves stale line boxes (iOS 27 simulator, RN 0.86.3); the next mount reads the new size.
  const { width, fontScale } = Dimensions.get('window');
  return <View>{segments.map((segment, index) =>
    <Segment key={segment.id} segment={segment} gap={blockGap(segments[index - 1]?.block, segment.block)} room={width - MARKDOWN_INSET} scale={fontScale} bleed={bleed} quiet={quiet} />)}</View>;
});
