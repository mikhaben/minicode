import { createContext, memo, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { Dimensions, Pressable, StyleSheet, Text, View } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { UITextView } from '@bsky.app/react-native-uitextview';
import { BLOCK_SPACE, blockGap, codeScroll, markdownBlocks, segmentHighlight, createReplySplitter, useFeedLinkAppearance, useFileOpen, type FontAdvances, type MarkdownAlertKind, type MarkdownAlertProps, type MarkdownAround, type MarkdownCodeBlockProps, type MarkdownCodeLook, type MarkdownHeading, type MarkdownKit, type MarkdownPill, type MarkdownSegment, type MarkdownTextProps } from '@minicode/ui-native';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { Icon } from '../ui/Icon';

/** The transcript's side padding and an agent report's, where a wide table scrolls out to. */
const GUTTER = 16;
/** The widest inset around a reply: an agent report's padding inside the transcript's. */
const MARKDOWN_INSET = 2 * GUTTER + 2 * 16;
/**
 * Inter's advances (expo-google-fonts 400Regular and 600SemiBold), measured with CoreText as the
 * system font's in ui-native's `SYSTEM_FONT`.
 */
const INTER: FontAdvances = {
  regular: [
    281, 288, 466, 633, 642, 982, 644, 300, 365, 365, 501, 662, 288, 460, 288, 360, 631, 407, 610, 618, 646, 593, 620, 566,
    619, 620, 288, 302, 662, 662, 662, 511, 966, 690, 654, 730, 722, 601, 590, 746, 743, 269, 571, 672, 565, 903, 753, 765,
    639, 765, 644, 642, 646, 744, 690, 985, 682, 679, 629, 365, 360, 365, 471, 456, 323, 562, 612, 571, 612, 583, 370, 613,
    591, 242, 242, 549, 242, 876, 591, 600, 612, 612, 376, 528, 327, 591, 562, 818, 546, 562, 552, 426, 333, 426, 662,
  ],
  semibold: [
    252, 321, 523, 644, 650, 1004, 663, 326, 373, 373, 540, 673, 319, 465, 319, 379, 660, 423, 623, 636, 666, 612, 640, 576,
    640, 640, 319, 329, 673, 673, 673, 543, 999, 728, 659, 737, 722, 605, 588, 749, 746, 277, 580, 703, 565, 922, 759, 769,
    645, 773, 652, 650, 660, 736, 728, 1020, 720, 713, 652, 373, 379, 373, 481, 469, 351, 574, 624, 583, 624, 591, 389, 625,
    612, 262, 262, 569, 262, 900, 612, 609, 624, 624, 397, 549, 353, 612, 587, 839, 569, 588, 566, 455, 359, 455, 673,
  ],
};
/** IBM Plex Mono's advance, 600 of 1000 units per em (CoreText, as above). */
const MONO_ADVANCE = 0.6;
const HEADINGS: Readonly<Record<MarkdownHeading, readonly [size: number, lineHeight: number]>> = { h1: [22, 28], h2: [19, 25], h3: [17, 23], h4: [17, 23], h5: [17, 23], h6: [17, 23] };
type Pill = { fontSize: number; lineHeight: number; padV: number; padH: number; shift: number };
/**
 * Inline code as Minicode's pill in Night's mono. Cells are body text here, so theirs is the
 * body's. The baseline shifts are Minicode's simulator measurements, not yet measured for Inter
 * over IBM Plex Mono.
 */
const BODY_PILL: Pill = { fontSize: type.mono.fontSize, lineHeight: type.mono.fontSize + 4, padV: 2, padH: 6, shift: 1.75 };
const PILLS: Readonly<Record<MarkdownAround, Pill>> = {
  body: BODY_PILL, cell: BODY_PILL,
  ...(Object.fromEntries(Object.entries(HEADINGS).map(([level, [size, height]]) =>
    [level, { fontSize: Math.round(size * 1.6) / 2, lineHeight: height - 7, padV: 1.5, padH: 6, shift: 2.75 }])) as Record<MarkdownHeading, Pill>),
};
const FILE_ICON = 14;
const pills = themed(() => Object.fromEntries(Object.entries(PILLS).map(([around, pill]): [string, MarkdownPill] => [around, {
  ...StyleSheet.create({
    box: { flexDirection: 'row', alignItems: 'center', gap: 4, paddingVertical: pill.padV, paddingHorizontal: pill.padH, borderRadius: 6, backgroundColor: colors.sunk, transform: [{ translateY: pill.shift }] },
    text: { ...type.mono, fontSize: pill.fontSize, lineHeight: pill.lineHeight, color: colors.ink },
  }),
  fontSize: pill.fontSize, padH: pill.padH, icon: FILE_ICON,
}])) as Record<MarkdownAround, MarkdownPill>);

const ALERTS: Readonly<Record<MarkdownAlertKind, { title: string; icon: 'info' | 'sparkles' | 'circle-alert' | 'triangle-alert' | 'octagon-alert'; color: string }>> = themed(() => ({
  note: { title: 'Note', icon: 'info', color: colors.tone3 },
  tip: { title: 'Tip', icon: 'sparkles', color: colors.accent },
  important: { title: 'Important', icon: 'circle-alert', color: colors.tone1 },
  warning: { title: 'Warning', icon: 'triangle-alert', color: colors.tone2 },
  caution: { title: 'Caution', icon: 'octagon-alert', color: colors.attn },
}));
function Alert({ kind, style, children }: MarkdownAlertProps) {
  const alert = ALERTS[kind];
  return <View style={[styles.alert, { backgroundColor: `${alert.color}24`, borderColor: `${alert.color}73` }, style]}>
    <View style={styles.alertTitle}><Icon name={alert.icon} size={18} color={alert.color} accessible={false} /><Text accessibilityRole="header" style={[type.label, { color: alert.color }]}>{alert.title}</Text></View>
    <View style={styles.alertBody}>{children}</View>
  </View>;
}

const MenuContext = createContext<(() => void) | undefined>(undefined);
const messageText = (onMenu: (() => void) | undefined): MarkdownTextProps => onMenu ? { selectable: true, accessibilityActions: [{ name: 'menu', label: 'Message actions' }], onAccessibilityAction: onMenu } : { selectable: false };

const CODE: MarkdownCodeLook = themed(() => ({
  ...StyleSheet.create({ scroll: { padding: 12, paddingTop: 0 }, text: { ...type.mono, lineHeight: 19, color: colors.ink } }),
  highlight: StyleSheet.create({ k: { color: colors.accent }, s: { color: colors.tone2 }, n: { color: colors.tone4 }, c: { color: colors.ink3 }, f: { color: colors.tone3 }, t: { color: colors.tone1 } }),
}));
function CodeBlock({ lang, code, highlighted, style }: MarkdownCodeBlockProps) {
  const onMenu = useContext(MenuContext);
  const [status, setStatus] = useState<'idle' | 'copied' | 'failed'>('idle');
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined), request = useRef(0);
  useEffect(() => () => { request.current++; clearTimeout(timer.current); }, []);
  async function copy() {
    const current = ++request.current;
    clearTimeout(timer.current);
    let result: 'copied' | 'failed';
    try { result = await Clipboard.setStringAsync(code) ? 'copied' : 'failed'; }
    catch { result = 'failed'; }
    if (current !== request.current) return;
    setStatus(result);
    // Owner's requested feedback duration.
    timer.current = setTimeout(() => setStatus('idle'), 1500);
  }
  const label = status === 'copied' ? 'Copied' : status === 'failed' ? 'Copy failed' : lang || 'Copy';
  return <View testID="code-block" style={[styles.fence, style]}>
    <Pressable accessibilityRole="button" accessibilityLabel={status === 'copied' ? 'Copied' : status === 'failed' ? 'Copy failed' : 'Copy code'} accessibilityLiveRegion="polite" onPress={() => { void copy(); }} style={({ pressed }) => [styles.copy, pressed && styles.pressed]}>
      <Text style={styles.copyLabel}>{label}</Text>
      <Icon name={status === 'copied' ? 'check' : 'copy'} size={15} color={colors.ink} accessible={false} />
    </Pressable>
    {codeScroll({ code, highlighted, look: CODE, kit: { text: messageText(onMenu) } })}
  </View>;
}

type SegmentProps = { segment: MarkdownSegment; gap: number; room: number; scale: number; onMenu?(): void };
/** One top-level block of a reply; a streaming reply re-renders only the block that grows. */
const Segment = memo(function Segment({ segment, gap, room, scale, onMenu }: SegmentProps) {
  const files = useFileOpen();
  const feedLinks = useFeedLinkAppearance();
  if (segment.kind === 'code') return <CodeBlock lang={segment.lang ?? ''} code={segment.code ?? ''} highlighted={segmentHighlight(segment)} style={BLOCK_SPACE[gap]} />;
  const kit: MarkdownKit = {
    styles, pills, monoAdvance: MONO_ADVANCE,
    list: { indent: 22, line: type.body.lineHeight, dot: 6, dotCenter: 13.5, box: type.body.fontSize },
    quoteInset: 13,
    cell: { size: type.body.fontSize, pad: 10, font: INTER },
    text: messageText(onMenu),
    ...(onMenu ? { Text: UITextView } : {}),
    check: <Icon name="check" size={type.body.fontSize} color={colors.accentInk} accessible={false} />,
    fileIcon: (_name, size) => <Icon name="file-text" size={size} color={colors.accent} accessible={false} />,
    onFile: files?.openReference,
    feedLinkCwd: feedLinks?.cwd,
    feedLinkInk: feedLinks?.colors.ink,
    CodeBlock,
    // An alert's 12 pt padding and 1 pt border on each side.
    alert: { inset: 2 * (12 + 1), Frame: Alert },
  };
  return markdownBlocks(segment, kit, { gap, room, scale, bleed: GUTTER });
});

/** An assistant message, drawn by ui-native's shared markdown walk in Night's look (D-MD). */
export function Markdown({ text, streaming, onMenu }: { text: string; streaming: boolean; onMenu?(): void }) {
  // Each split reuses the previous one's unchanged segments.
  const [split] = useState(createReplySplitter);
  const segments = useMemo(() => split(text, streaming), [split, text, streaming]);
  // Read, not subscribed, as Minicode's: the next mount reads a new text size.
  const { width, fontScale } = Dimensions.get('window');
  return <MenuContext.Provider value={onMenu}><View>{segments.map((segment, index) =>
    <Segment key={segment.id} segment={segment} gap={blockGap(segments[index - 1]?.block, segment.block)} room={width - MARKDOWN_INSET} scale={fontScale} onMenu={onMenu} />)}</View></MenuContext.Provider>;
}

const styles = themed(() => StyleSheet.create({
  body: type.body,
  quoteText: type.body,
  strong: { fontFamily: 'Inter-SemiBold' }, em: { fontStyle: 'italic' }, strike: { textDecorationLine: 'line-through' },
  link: { color: colors.accent, textDecorationLine: 'underline' },
  muted: { color: colors.ink3 },
  heading: { ...type.body, fontFamily: 'Inter-SemiBold' },
  h1: { fontSize: HEADINGS.h1[0], lineHeight: HEADINGS.h1[1] }, h2: { fontSize: HEADINGS.h2[0], lineHeight: HEADINGS.h2[1] }, h3: { fontSize: HEADINGS.h3[0], lineHeight: HEADINGS.h3[1] },
  h4: { fontSize: HEADINGS.h4[0], lineHeight: HEADINGS.h4[1] }, h5: { fontSize: HEADINGS.h5[0], lineHeight: HEADINGS.h5[1] }, h6: { fontSize: HEADINGS.h6[0], lineHeight: HEADINGS.h6[1] },
  quote: { borderLeftWidth: 3, borderLeftColor: colors.line2, paddingLeft: 10 },
  item: { marginLeft: 22, marginVertical: 2 },
  marker: { position: 'absolute', right: '100%' },
  dot: { backgroundColor: colors.ink2 },
  number: { ...type.body, top: 0, marginRight: 6, color: colors.ink2 },
  box: { marginRight: 6, width: type.body.fontSize, height: type.body.fontSize, borderRadius: 4, borderWidth: 1, borderColor: colors.line2, backgroundColor: colors.sunk, alignItems: 'center', justifyContent: 'center' },
  boxDone: { backgroundColor: colors.accent, borderColor: colors.accent },
  rule: { height: StyleSheet.hairlineWidth, backgroundColor: colors.line2 },
  table: { borderWidth: 1, borderColor: colors.line2, borderRadius: 8, overflow: 'hidden' },
  tableRow: { flexDirection: 'row' },
  tableRule: { borderTopWidth: StyleSheet.hairlineWidth, borderColor: colors.line2 },
  cell: { ...type.body, paddingVertical: 6, paddingHorizontal: 10, borderColor: colors.line2, borderRightWidth: StyleSheet.hairlineWidth },
  headCell: { fontFamily: 'Inter-SemiBold', backgroundColor: colors.sunk },
  center: { textAlign: 'center' }, right: { textAlign: 'right' },
  alert: { padding: 12, borderRadius: 14, borderWidth: 1 },
  alertTitle: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  alertBody: { marginTop: 8 },
  fence: { borderRadius: 14, backgroundColor: colors.sunk, overflow: 'hidden' },
  copy: { alignSelf: 'flex-end', flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8, margin: 8, minHeight: 44, paddingHorizontal: 14, borderRadius: 999, backgroundColor: colors.sunk2 },
  copyLabel: { ...type.label, fontSize: 13.5, color: colors.ink },
  pressed: { opacity: 0.7 },
}));
