import { createContext, useContext } from 'react';
import { Image, Pressable, StyleSheet, Text, View, type ImageRequireSource } from 'react-native';
import { noteImageBlobId } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { feedLinkMarkSize, fileIcon, useFileOpen } from '@minicode/ui-native';
import type { MachineKey } from '../data/machines';
import { fontFamily, font, lineHeight, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { useCopy } from './copy';
import { FileIcon } from './FileIcon';
import { FILE_ICONS } from './fileIcons';
import { GeneratedImage } from './GeneratedImage';
import { BLOCK_SPACE, codeScroll, markdownBlocks, segmentHighlight, SYSTEM_FONT, useFeedLinkAppearance, type HighlightKind, type MarkdownAround, type MarkdownCodeBlockProps, type MarkdownCodeLook, type MarkdownKit, type MarkdownPill, type MarkdownSegment } from '@minicode/ui-native';
import { UITextView } from '@bsky.app/react-native-uitextview';
import { SelectableMessage } from './MessageText';


// The leaf renderers below one reply segment (D16, D44): Minicode's look and pieces for the
// shared markdown walk. Each segment's memo boundary sits in Markdown.tsx; this module only turns
// one segment into views, so render counts can be read here. Sizes and spacing follow the
// desktop's AgentMarkdown and its styles/index.css rules, on the phone's 16 pt body.

/**
 * The machine whose notes' `blob:` images markdown here shows (desktop `NoteAssetImage`); with
 * none, and for any other image source (a workspace file has no view on the phone), an image is
 * its "[Image: alt]" placeholder.
 */
export const NoteImagesContext = createContext<MachineKey | undefined>(undefined);

/** Message text runs edge to edge in the transcript; a table scrolls out to the screen edges (D76). */
export const TRANSCRIPT_GUTTER = 18;
/**
 * The widest inset any page puts around markdown: a plan card's padding and border inside the
 * transcript gutters (ReplyParts). Notes, sheets and automations inset it less.
 */
export const MARKDOWN_INSET = 2 * TRANSCRIPT_GUTTER + 2 * (12 + 1);
/** A list item's indent (desktop `padding-inline-start: 1.5rem`) and a quote's border and padding. */
const LIST_INDENT = 24;
const QUOTE_INSET = 4 + 16;
/**
 * A bullet's diameter (the desktop's disc is 5 px on 14 px text), its centre's distance from the
 * text (desktop 13.5 px) and a task's box side, at the default text size.
 */
const DOT = 6;
const DOT_CENTER = 13.5;
const BOX = 18;
/** Heading sizes and line heights, h1 to h6: the desktop's 22, 18 and 20 to 14 px headings over 14 px text, on the phone's scale. */
const HEADINGS = { h1: [22, 28], h2: [20, 26], h3: [19, 25], h4: [18, 24], h5: [17, 23], h6: [16, 22] } as const;

type Pill = { fontSize: number; lineHeight: number; padV: number; padH: number; radius: number; icon: number; shift: number };
/**
 * Inline code as the desktop's pill (AgentMarkdown `MarkdownCode`: 0.8em monospace, `px-1.5`,
 * `rounded-md`, content at 8%, its baseline on the text's). A View inside a Text rests where iOS
 * puts the attachment glyph, above the text's baseline, so `shift` moves the code's baseline onto
 * the text's. Shifts were measured on the iPhone 13 mini simulator (iOS 27.0, RN 0.86.3), one
 * screen pixel (0.35 pt) apart: body 1.74, a cell 2.08, headings 2.43 to 3.13 (2.75 for all).
 */
const PILLS: Readonly<Record<MarkdownAround, Pill>> = {
  body: { fontSize: 13, lineHeight: 17, padV: 2, padH: 6, radius: radius.xs, icon: 14, shift: 1.75 },
  cell: { fontSize: 11, lineHeight: 13, padV: 1.5, padH: 5, radius: radius.xs, icon: 12, shift: 2 },
  ...(Object.fromEntries(Object.entries(HEADINGS).map(([level, [size, height]]) =>
    [level, { fontSize: Math.round(size * 1.6) / 2, lineHeight: height - 7, padV: 1.5, padH: 6, radius: radius.xs, icon: 14, shift: 2.75 }])) as Record<keyof typeof HEADINGS, Pill>),
};
const COPY_SIZE = 28;
const COPY_TOP = 6;
const COPY_RIGHT = 8;
const COPY_ROOM = COPY_RIGHT + COPY_SIZE + COPY_RIGHT;
/** Menlo's advance, 1233 of 2048 units per em, the same for every glyph of a monospaced font. */
const MONO_ADVANCE = 1233 / 2048;
/** A cell's text size and side padding (desktop cells: 8 × 10 px, on the phone's scale). */
const CELL_FONT = 13.5;
const CELL_PAD = 10;

type BodyProps = { segment: MarkdownSegment; gap: number; room: number; scale: number; bleed: number; quiet: boolean };
declare const require: (path: './file-marks.png') => ImageRequireSource;
const fileMarks = require('./file-marks.png');
const { width: markWidth, height: markHeight } = feedLinkMarkSize;
const fileTypes = Object.keys(FILE_ICONS);
const fileMark = StyleSheet.create({
  box: { ...feedLinkMarkSize, overflow: 'hidden' },
  strip: { width: markWidth * fileTypes.length, height: markHeight, position: 'absolute' },
});

function fileLinkIcon(path: string) {
  const type = fileIcon(path);
  if (type === 'document') return null;
  return <View testID={`file-mark-${type}`} accessible={false} importantForAccessibility="no-hide-descendants" pointerEvents="none" style={fileMark.box}>
    <Image source={fileMarks} fadeDuration={0} style={[fileMark.strip, { left: -markWidth * fileTypes.indexOf(type) }]} />
  </View>;
}

/** One markdown segment of a reply: its own parse, with the reply's link reference definitions it uses. */
export function MarkdownBody({ segment, gap, room, scale, bleed, quiet }: BodyProps) {
  const styles = useStyles(quiet ? makeQuietStyles : makeStyles);
  const pills = useStyles(makePills);
  const theme = useTheme();
  const selectable = useContext(SelectableMessage);
  const noteImages = useContext(NoteImagesContext);
  const files = useFileOpen();
  const feedLinks = useFeedLinkAppearance();
  const kit: MarkdownKit = {
    styles, pills, monoAdvance: MONO_ADVANCE,
    list: { indent: LIST_INDENT, line: lineHeight.markdown, dot: DOT, dotCenter: DOT_CENTER, box: BOX },
    quoteInset: QUOTE_INSET,
    cell: { size: CELL_FONT, pad: CELL_PAD, font: SYSTEM_FONT, showLinkMarks: !selectable },
    text: { selectable },
    ...(selectable ? { Text: UITextView } : {}),
    check: <Icon name="tick" size={12} color={theme.text} strokeWidth={2.25} />,
    fileIcon: (name, size) => <FileIcon name={name} size={size} />,
    fileLinkIcon,
    onFile: files?.openReference,
    feedLinkCwd: feedLinks?.cwd,
    feedLinkInk: feedLinks?.colors.ink,
    compactReplyLinks: !!feedLinks,
    CodeBlock,
    image: noteImages === undefined ? undefined : ({ src, alt }) => {
      const blobId = noteImageBlobId(src);
      return blobId === undefined ? undefined : <GeneratedImage machineKey={noteImages} image={{ blobId, name: alt || 'Image', alt }} />;
    },
  };
  return markdownBlocks(segment, kit, { gap, room, scale, bleed });
}

/** One top-level fenced block: plain monospace while it streams, highlighted once closed (D45). */
export function CodeBody({ segment, gap }: { segment: MarkdownSegment; gap: number }) {
  return <CodeBlock lang={segment.lang ?? ''} code={segment.code ?? ''} highlighted={segmentHighlight(segment)} style={BLOCK_SPACE[gap]} />;
}

const CODE_COLOR_TOKEN = { k: 'codeKeyword', s: 'codeString', n: 'codeNumber', c: 'codeComment', f: 'codeFunction', t: 'codeType' } as const satisfies Record<HighlightKind, keyof ThemeTokens>;

/** The mockup's code block (app.js:56-59): language header with its file icon, copy button, numbered lines. */
function CodeBlock({ lang, code, highlighted, style }: MarkdownCodeBlockProps) {
  const styles = useStyles(makeStyles);
  const look = useStyles(makeCodeLook);
  const theme = useTheme();
  const { copied, copy } = useCopy();
  const selectable = useContext(SelectableMessage);
  return <View testID="code-block" style={[styles.codeBox, style]}>
    {lang ? <View style={styles.codeHeader}><FileIcon name={`x.${lang}`} size={16} /><Text numberOfLines={1} style={styles.codeLang}>{lang}</Text></View> : null}
    <Pressable accessibilityRole="button" accessibilityLabel="Copy code" hitSlop={8} onPress={() => copy(code)} style={({ pressed }) => [styles.codeCopy, pressed && styles.pressed]}>
      <Icon name={copied ? 'tick' : 'copy'} size={15} color={theme.textTertiary} />
    </Pressable>
    {codeScroll({ code, highlighted, look, kit: { text: { selectable } } })}
  </View>;
}

/** Code's padding, text, line numbers and highlight colors. */
const makeCodeLook = (theme: ThemeTokens): MarkdownCodeLook => ({
  ...StyleSheet.create({
    scroll: { paddingVertical: 10, paddingLeft: 12, paddingRight: COPY_ROOM },
    // Desktop code is 12 px on 17 px lines with 10 px line numbers.
    text: { color: theme.codeText, fontFamily: fontFamily.mono, fontSize: font.code, lineHeight: 18 },
    lineNumber: { color: theme.textFaint, fontSize: 10.5 },
  }),
  highlight: Object.fromEntries(Object.entries(CODE_COLOR_TOKEN).map(([kind, token]) =>
    [kind, { color: theme[token], fontStyle: kind === 'c' ? 'italic' : 'normal' }])) as MarkdownCodeLook['highlight'],
});

/** Each pill's View and Text, with the sizes its line breaks are planned with. */
function makePills(theme: ThemeTokens): Record<MarkdownAround, MarkdownPill> {
  const pills = {} as Record<MarkdownAround, MarkdownPill>;
  for (const around of Object.keys(PILLS) as MarkdownAround[]) {
    const pill = PILLS[around];
    pills[around] = {
      ...StyleSheet.create({
        box: { flexDirection: 'row', alignItems: 'center', gap: 4, paddingVertical: pill.padV, paddingHorizontal: pill.padH, borderRadius: pill.radius, backgroundColor: theme.fillHover, transform: [{ translateY: pill.shift }] },
        text: { fontFamily: fontFamily.mono, fontSize: pill.fontSize, lineHeight: pill.lineHeight, color: theme.text },
      }),
      fontSize: pill.fontSize, padH: pill.padH, icon: pill.icon,
    };
  }
  return pills;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  body: { color: theme.textSecondary, fontSize: font.body, lineHeight: lineHeight.markdown },
  quoteText: { color: theme.textSecondary, fontStyle: 'italic', fontSize: font.body, lineHeight: lineHeight.markdown },
  strong: { color: theme.text, fontWeight: '600' },
  em: { color: theme.text, fontStyle: 'italic' },
  strike: { textDecorationLine: 'line-through' },
  link: { color: theme.link },
  muted: { color: theme.textTertiary },
  heading: { color: theme.text, fontWeight: '600' },
  h1: { fontSize: HEADINGS.h1[0], lineHeight: HEADINGS.h1[1] },
  h2: { fontSize: HEADINGS.h2[0], lineHeight: HEADINGS.h2[1] },
  h3: { fontSize: HEADINGS.h3[0], lineHeight: HEADINGS.h3[1] },
  h4: { fontSize: HEADINGS.h4[0], lineHeight: HEADINGS.h4[1] },
  h5: { fontSize: HEADINGS.h5[0], lineHeight: HEADINGS.h5[1] },
  h6: { fontSize: HEADINGS.h6[0], lineHeight: HEADINGS.h6[1] },
  quote: { paddingLeft: QUOTE_INSET - 4, borderLeftWidth: 4, borderColor: theme.strokeStrong },
  // Desktop `li` `py-1`; a margin, not padding, so the markers' offsets start at the item's top.
  item: { marginLeft: LIST_INDENT, marginVertical: 4 },
  marker: { position: 'absolute', right: '100%' },
  dot: { backgroundColor: theme.textSecondary },
  number: { top: 0, marginRight: 6, color: theme.textSecondary, fontSize: font.body, lineHeight: lineHeight.markdown },
  box: { marginRight: 6, width: BOX, height: BOX, borderRadius: radius.xs, borderWidth: 1.5, borderColor: theme.textTertiary, alignItems: 'center', justifyContent: 'center' },
  boxDone: { backgroundColor: theme.fillSelected, borderColor: theme.textTertiary },
  rule: { height: 1, backgroundColor: theme.strokeControl },
  table: { borderRadius: radius.sm, borderWidth: 1, borderColor: theme.strokeControl, backgroundColor: theme.fillSubtle, overflow: 'hidden' },
  tableRow: { flexDirection: 'row' },
  tableRule: { borderTopWidth: 1, borderColor: theme.fillSubtle },
  // Full-strength text; the header row is only bolder.
  cell: { paddingVertical: 8, paddingHorizontal: CELL_PAD, color: theme.text, fontSize: CELL_FONT, lineHeight: 20 },
  headCell: { fontWeight: '600' },
  center: { textAlign: 'center' },
  right: { textAlign: 'right' },
  codeBox: { borderRadius: radius.sm, borderWidth: 1, borderColor: theme.strokeControl, backgroundColor: theme.fillSubtle, overflow: 'hidden' },
  codeHeader: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 36, paddingLeft: 10, paddingRight: COPY_ROOM, borderBottomWidth: 1, borderColor: theme.strokeControl },
  codeLang: { flexShrink: 1, color: theme.textSecondary, fontFamily: fontFamily.mono, fontSize: 12, fontWeight: '500', textTransform: 'lowercase' },
  codeCopy: { position: 'absolute', top: COPY_TOP, right: COPY_RIGHT, width: COPY_SIZE, height: COPY_SIZE, borderRadius: radius.sm, backgroundColor: theme.surfaceRaise, alignItems: 'center', justifyContent: 'center', zIndex: 1 },
  pressed: { opacity: OPACITY.pressed },
});
/** Reasoning, as the desktop's `.agent-reasoning`: text at 48% of the content colour, bold and italic at 62%. */
const makeQuietStyles = (theme: ThemeTokens) => {
  const styles = makeStyles(theme);
  return StyleSheet.create({
    ...styles,
    body: { ...styles.body, color: theme.textTertiary },
    quoteText: { ...styles.quoteText, color: theme.textTertiary },
    strong: { ...styles.strong, color: theme.textSecondary },
    em: { ...styles.em, color: theme.textSecondary },
    number: { ...styles.number, color: theme.textTertiary },
    dot: { ...styles.dot, backgroundColor: theme.textTertiary },
  });
};
