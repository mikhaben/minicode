import { Fragment, type ComponentType, type ReactNode } from 'react';
import { Pressable, Text as NativeText, View, type StyleProp, type TextProps, type TextStyle, type ViewStyle } from 'react-native';
import { resolveFilePreviewLink, type FilePreviewLocation } from '@minicode/core';
import type Token from 'markdown-it/lib/token.mjs';
import { highlightCode, type HighlightedLine, type HighlightKind } from './codeHighlight';
import { fileRef, fileRefLocation } from './fileRef';
import { blockGap, blockOf, segmentTokens, type Block, type MarkdownSegment } from './segments';
import { compactReplyLink, feedLinkPress, replyLinkMark } from './feedLinks';
import { SideScroll } from './SideScroll';
import { columnWidths, textWidth, type ColumnExtent, type FontAdvances } from './tableWidths';
import { textViewAccessibility } from './textViewAccessibility';

// One reply segment's views on the phone (D16, D44): the walk both phone apps share. Each app
// injects its look and its pieces in a `MarkdownKit`; the memo boundary per segment stays in the app.

type Node = { token: Token; children: Node[] };
export type MarkdownHeading = 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'h6';
/** The text inline code sits in: body text, a table cell or a heading. */
export type MarkdownAround = 'body' | 'cell' | MarkdownHeading;
/** Inline code's pill in one kind of text: its View and Text, and the sizes its line breaks are planned with. */
export type MarkdownPill = { box: ViewStyle; text: TextStyle; fontSize: number; padH: number; icon: number };
export type MarkdownStyles = Readonly<Record<'body' | 'quoteText' | 'strong' | 'em' | 'strike' | 'link' | 'muted' | 'heading' | MarkdownHeading | 'number' | 'cell' | 'headCell' | 'center' | 'right', TextStyle>
  & Record<'quote' | 'item' | 'marker' | 'dot' | 'box' | 'boxDone' | 'rule' | 'table' | 'tableRow' | 'tableRule', ViewStyle>>;
export type MarkdownCodeBlockProps = { lang: string; code: string; highlighted?: readonly HighlightedLine[]; style?: StyleProp<ViewStyle> };
export type MarkdownAlertKind = 'note' | 'tip' | 'important' | 'warning' | 'caution';
export type MarkdownAlertProps = { kind: MarkdownAlertKind; style?: StyleProp<ViewStyle>; children: ReactNode };
/** What a block's text offers: whether it is selectable, and its message's VoiceOver actions. */
export type MarkdownTextProps = Pick<TextProps, 'selectable' | 'accessibilityActions' | 'onAccessibilityAction'>;

/** An app's look and pieces for its markdown. */
export type MarkdownKit = {
  styles: MarkdownStyles;
  pills: Readonly<Record<MarkdownAround, MarkdownPill>>;
  /** The inline code font's advance in ems, the same for every glyph of a monospaced font. */
  monoAdvance: number;
  /**
   * A list item's indent, its first line's height at the default text size, a bullet's diameter,
   * the bullet centre's distance from the text, and a task box's side.
   */
  list: { indent: number; line: number; dot: number; dotCenter: number; box: number };
  /** The width a quote's border and padding take from its text. */
  quoteInset: number;
  /** A table cell's text size, side padding and font. */
  cell: { size: number; pad: number; font: FontAdvances; showLinkMarks?: boolean };
  text: MarkdownTextProps;
  Text?: ComponentType<TextProps & { uiTextView?: boolean }>;
  /** The long press of the message around the markdown, which links and scrollers keep, and its delay. */
  longPress?: () => void;
  delayLongPress?: number;
  /** The mark in a done task's box. */
  check: ReactNode;
  fileIcon: (name: string, size: number) => ReactNode;
  fileLinkIcon?: (path: string) => ReactNode;
  /** Opens a file reference that has a preview; without it a reference is only its pill. */
  onFile?: (reference: string, location?: FilePreviewLocation) => void;
  feedLinkCwd?: string;
  feedLinkInk?: string;
  compactReplyLinks?: boolean;
  /** A paragraph that is only an image: the app's view of it, or nothing for its "[Image: alt]" text. */
  image?: (image: { src: string; alt: string }) => ReactNode | undefined;
  CodeBlock: ComponentType<MarkdownCodeBlockProps>;
  /** GitHub alerts (`> [!NOTE]`); without them, an alert is a quote. `inset` is the width its frame takes from its text. */
  alert?: { inset: number; Frame: ComponentType<MarkdownAlertProps> };
};
/**
 * Where a segment sits: `gap` is the space above it, `room` the width one line of inline code or a
 * table may take, `scale` the text size multiplier, and `bleed` how far a wide table's scroller
 * runs out past the text on each side, to the page's edges.
 */
export type MarkdownPlace = { gap: number; room: number; scale: number; bleed: number };

const TEXT_VIEW_ROOT = { selectable: true, uiTextView: true } as const;
const textViewRoot = (kit: Pick<MarkdownKit, 'Text' | 'text'>, content: ReactNode, role?: 'header') => kit.Text ? { ...TEXT_VIEW_ROOT, ...textViewAccessibility(content, role, kit.text) } : undefined;

type Context = { kit: MarkdownKit; settled: boolean; around: MarkdownAround; room: number; scale: number; bleed: number; quote: boolean; item: boolean };

/** A zero-width space before each pill: a paragraph opening with a View has no line height of its own. */
const PILL_LEAD = '​';

function tree(tokens: readonly Token[]): Node[] {
  const root: Node[] = [];
  const stack = [root];
  for (const token of tokens) {
    if (token.nesting === -1) { stack.pop(); continue; }
    const node = { token, children: token.children ? tree(token.children) : [] };
    stack[stack.length - 1].push(node);
    if (token.nesting === 1) stack.push(node.children);
  }
  return root;
}

/** Character cells of one character: CJK and other wide characters take two. */
const cellsOf = (char: string) => (char.codePointAt(0) ?? 0) >= 0x1100 ? 2 : 1;
/** Characters a long value may break after: path, word and parameter separators. */
const BREAK_AFTER = /[-/\\_.,:;=&?@#+ ]/;

/**
 * `text` in pieces of at most `fits` cells each, the first at most `first`. A piece ends after its
 * last separator when that keeps at least half the line, else at the line's last character, and
 * drops the spaces it ends with, which would only widen its right padding.
 */
function codePieces(text: string, first: number, fits: number): string[] {
  const chars = [...text];
  const pieces: string[] = [];
  let start = 0;
  while (start < chars.length) {
    const limit = pieces.length === 0 ? first : fits;
    let used = 0, end = start, after = -1;
    while (end < chars.length && used + cellsOf(chars[end]!) <= limit) {
      used += cellsOf(chars[end]!);
      end++;
      if (BREAK_AFTER.test(chars[end - 1]!)) after = end;
    }
    if (end < chars.length && after - start >= (end - start) / 2) end = after;
    end = Math.max(end, start + 1);
    const piece = chars.slice(start, end).join('');
    pieces.push(end < chars.length ? piece.trimEnd() || piece : piece);
    start = end;
  }
  return pieces;
}

/**
 * Inline code: a pill, an inline View that iOS never breaks across lines. Code too long for one
 * line becomes one pill per line's worth, split after its separators, so every line of it keeps
 * the pill's padding and radius; a nested Text would draw flat rectangles, since iOS ignores
 * padding and radius on a Text inside another. Pills never wrap inside themselves, which would
 * draw over the lines above.
 */
function code(text: string, key: number, context: Context): ReactNode {
  const pill = context.kit.pills[context.around];
  const ref = fileRefLocation(text);
  const file = ref?.path;
  const { onFile, Text: Span } = context.kit;
  const opens = onFile && ref ? () => ref.location ? onFile(ref.path, ref.location) : onFile(ref.path) : undefined;
  const linkStyle = opens && context.kit.fileLinkIcon ? context.kit.styles.link : undefined;
  if (Span) {
    const { fontFamily, fontSize, color } = pill.text;
    const mark = opens && file && context.around !== 'cell' && context.kit.fileLinkIcon?.(file);
    return <Fragment key={key}>{mark}<Span testID="inline-code" {...(opens ? { accessibilityRole: 'link' as const, onPress: opens } : {})}
      style={[{ fontFamily, fontSize, color, backgroundColor: pill.box.backgroundColor }, linkStyle]}>{text}</Span></Fragment>;
  }
  const cell = context.kit.monoAdvance * pill.fontSize * context.scale;
  const icon = file ? pill.icon + 4 : 0;
  const line = context.room - 2 * pill.padH;
  const pieces = codePieces(text, Math.floor((line - icon) / cell), Math.floor(line / cell));
  return <Fragment key={key}>{pieces.map((piece, index) => {
    const body = <>
      {file && index === 0 ? context.kit.fileIcon(file, pill.icon) : null}
      <NativeText numberOfLines={1} style={[pill.text, linkStyle]}>{piece}</NativeText>
    </>;
    return <Fragment key={index}>{PILL_LEAD}{opens
      ? <Pressable testID="inline-code" accessibilityRole="button" accessibilityLabel={`Open ${file}`} onPress={opens} style={pill.box}>{body}</Pressable>
      : <View testID="inline-code" style={pill.box}>{body}</View>}</Fragment>;
  })}</Fragment>;
}

function linkDisplay(token: Token, children: readonly Node[], kit: MarkdownKit) {
  const href = token.attrGet('href') ?? '';
  if (href.startsWith('file://') && (!kit.onFile || kit.feedLinkCwd === undefined)) {
    const label = labelText(children);
    return label && label !== href ? `${label} (${href})` : href;
  }
  if (!kit.compactReplyLinks || children.length !== 1 || children[0].token.type !== 'text') return;
  const display = children[0].token.content;
  if (token.markup !== 'linkify' && token.markup !== 'autolink' && display !== href) return;
  return compactReplyLink(href, display);
}

function labelText(nodes: readonly Node[]): string {
  return nodes.map(({ token, children }) => children.length ? labelText(children) : token.content).join('');
}

function inline(nodes: readonly Node[], context: Context, inLink = false): ReactNode[] {
  const { styles, Text = NativeText } = context.kit;
  const linkStyle = inLink ? styles.link : undefined;
  return nodes.map(({ token, children }, index) => {
    const content = children.length ? inline(children, context, inLink || token.type === 'link_open') : token.content;
    switch (token.type) {
      case 'softbreak': return ' ';
      case 'hardbreak': return '\n';
      case 'code_inline': return inLink
        ? <Text key={index} style={[context.kit.pills[context.around].text, linkStyle]}>{token.content}</Text>
        : code(token.content, index, context);
      case 'strong_open': return <Text key={index} style={[styles.strong, linkStyle]}>{content}</Text>;
      case 'em_open': return <Text key={index} style={[styles.em, linkStyle]}>{content}</Text>;
      case 's_open': return <Text key={index} style={styles.strike}>{content}</Text>;
      case 'link_open': {
        const href = token.attrGet('href') ?? '';
        // A long press on a link is the message's, so it never opens the link once the finger lifts.
        const { cell, feedLinkCwd, feedLinkInk, onFile, longPress } = context.kit;
        const file = feedLinkCwd === undefined || !onFile ? undefined : resolveFilePreviewLink(href, feedLinkCwd);
        const onPress = file && onFile ? () => file.navigation ? onFile(file.path, file.navigation) : onFile(file.path) : feedLinkPress(href);
        const label = linkDisplay(token, children, context.kit);
        if (!onPress && label) return <Text key={index}>{label}</Text>;
        const link = <Text accessibilityRole="link" accessibilityLabel={label ? href : undefined} style={styles.link} onPress={onPress} onLongPress={longPress}>{label ?? content}</Text>;
        const showMark = context.around !== 'cell' || cell.showLinkMarks !== false;
        const typed = showMark && file && fileRef(labelText(children)) ? context.kit.fileLinkIcon?.(file.path) : undefined;
        return <Fragment key={index}>{showMark && (typed ?? replyLinkMark(href, !!file, feedLinkInk))}{link}</Fragment>;
      }
      case 'image': return <Text key={index} style={[styles.muted, linkStyle]}>[Image: {token.content || 'unavailable'}]</Text>;
      default: return children.length ? <Text key={index}>{content}</Text> : context.kit.Text ? token.content : <NativeText key={index}>{token.content}</NativeText>;
    }
  });
}

/** Items indent their content; the marker hangs outside it, as the desktop's `list-style-position: outside`. */
function list(token: Token, items: readonly Node[], context: Context, key: number, space: StyleProp<ViewStyle>): ReactNode {
  const { styles, list: geometry } = context.kit;
  const ordered = token.type === 'ordered_list_open';
  const start = Number(token.attrGet('start') ?? 1);
  const inner: Context = { ...context, item: true, room: context.room - geometry.indent };
  // Centred on the first line, which grows with the text size.
  const line = geometry.line * context.scale;
  const dot = geometry.dot * context.scale;
  const dotAt = { top: (line - dot) / 2, marginRight: geometry.dotCenter - dot / 2, width: dot, height: dot, borderRadius: dot / 2 };
  const boxAt = { top: (line - geometry.box) / 2 };
  return <View key={key} style={space}>
    {items.map((item, index) => {
      const checked = item.token.attrGet('data-task-checked');
      return <View key={index} style={styles.item}>
        {checked !== null ? <View testID="list-marker" accessible accessibilityRole="checkbox" accessibilityLabel="Task" accessibilityState={{ checked: checked === 'true', disabled: true }} style={[styles.marker, styles.box, boxAt, checked === 'true' && styles.boxDone]}>{checked === 'true' && context.kit.check}</View>
          : ordered ? <NativeText testID="list-marker" style={[styles.marker, styles.number]}>{`${start + index}.`}</NativeText>
          : <View testID="list-marker" style={[styles.marker, styles.dot, dotAt]} />}
        {blocks(item.children, inner)}
      </View>;
    })}
  </View>;
}

const ALIGN = /text-align:(center|right)/;

/** One cell's text on one line and its widest piece no line break splits, in points, padding left out. */
function cellExtent(nodes: readonly Node[], head: boolean, context: Context): ColumnExtent {
  const { cell: font, pills, monoAdvance } = context.kit;
  const extent = { line: 0, word: 0 };
  let line = 0, word = 0;
  const endWord = () => { extent.word = Math.max(extent.word, word); word = 0; };
  const endLine = () => { endWord(); extent.line = Math.max(extent.line, line); line = 0; };
  const text = (value: string, bold: boolean) => {
    for (const char of value) {
      const width = textWidth(char, font.size * context.scale, font.font, bold);
      line += width;
      if (/\s/.test(char)) endWord(); else word += width;
    }
  };
  const walk = (list: readonly Node[], bold: boolean, inLink = false) => {
    for (const { token, children } of list) {
      switch (token.type) {
        case 'softbreak': text(' ', bold); break;
        case 'hardbreak': endLine(); break;
        case 'code_inline': {
          // A pill is a word of its own: a line breaks before or after it, and it splits only when wider than its column (D111).
          endWord();
          const pill = pills.cell;
          let cells = 0;
          for (const char of token.content) cells += cellsOf(char);
          const icon = !context.kit.Text && fileRef(token.content) ? pill.icon + 4 : 0;
          const width = (inLink ? 0 : 2 * pill.padH + icon) + cells * monoAdvance * pill.fontSize * context.scale;
          line += width;
          extent.word = Math.max(extent.word, width);
          break;
        }
        case 'link_open': {
          const label = linkDisplay(token, children, context.kit);
          if (label === undefined) walk(children, bold, true); else text(label, bold);
          break;
        }
        case 'strong_open': walk(children, true, inLink); break;
        case 'image': text(`[Image: ${token.content || 'unavailable'}]`, bold); break;
        default: if (children.length) walk(children, bold, inLink); else text(token.content, bold);
      }
    }
  };
  walk(nodes, head);
  endLine();
  return extent;
}

/**
 * Row by row, each column one width in every row from `columnWidths` (D113), so rows line up and
 * long cells wrap. A table that fits sits in the text; one that does not scrolls sideways out to
 * the page's edges, its first column aligned with the text.
 */
function table(nodes: readonly Node[], context: Context, key: number, space: StyleProp<ViewStyle>): ReactNode {
  const { styles, cell: { pad }, Text = NativeText } = context.kit;
  const rows = nodes.flatMap(section => section.children.map(row => ({ head: section.token.type === 'thead_open', cells: row.children })));
  const columns = rows[0]?.cells.length ?? 0;
  const extents = Array.from({ length: columns }, (_, column) => rows.reduce<ColumnExtent>((widest, row) => {
    const cell = cellExtent(row.cells[column]?.children[0]?.children ?? [], row.head, context);
    return { line: Math.max(widest.line, cell.line + 2 * pad), word: Math.max(widest.word, cell.word + 2 * pad) };
  }, { line: 0, word: 0 }));
  const { widths, scrolls } = columnWidths(extents, context.room);
  const body = (style?: StyleProp<ViewStyle>) => <View key={key} testID="table" style={[styles.table, style]}>
    {rows.map((row, index) => <View key={index} testID="table-row" style={[styles.tableRow, index > 0 && styles.tableRule]}>
      {widths.map((width, column) => {
        const node = row.cells[column];
        const align = ALIGN.exec(node?.token.attrGet('style') ?? '')?.[1];
        const content = node?.children[0];
        const cell: Context = { ...context, around: 'cell', room: width - 2 * pad };
        // Each column grows by its share of any room left; an empty Text measures no height, which would collapse an empty row.
        // A scroller gives its row no width, and Yoga then ignores a flex basis and sizes each cell to its text (computeFlexBasisForChild in CalculateLayout.cpp).
        const text = content?.token.content ? inline(content.children, cell) : PILL_LEAD;
        return <Text key={column} {...textViewRoot(context.kit, text)} style={[styles.cell, scrolls ? { width } : { flexBasis: width, flexGrow: width }, row.head && styles.headCell, align === 'center' ? styles.center : align === 'right' ? styles.right : null]}>
          {text}
        </Text>;
      })}
    </View>)}
  </View>;
  if (!scrolls) return body(space);
  return <SideScroll key={key} testID="table-scroll" style={[{ marginHorizontal: -context.bleed }, space]} contentStyle={{ paddingHorizontal: context.bleed }}
    onLongPress={context.kit.longPress} delayLongPress={context.kit.delayLongPress}>{body()}</SideScroll>;
}

/** The space above a block, from `blockGap`. */
export const BLOCK_SPACE: Readonly<Record<number, ViewStyle>> = { 8: { marginTop: 8 }, 16: { marginTop: 16 }, 24: { marginTop: 24 } };

/** A paragraph that is only an image, else nothing. */
function loneImage(nodes: readonly Node[]): { src: string; alt: string } | undefined {
  const parts = nodes.filter(({ token }) => !(token.type === 'text' && !token.content.trim()) && token.type !== 'softbreak');
  const token = parts.length === 1 ? parts[0]!.token : undefined;
  return token?.type === 'image' ? { src: token.attrGet('src') ?? '', alt: token.content } : undefined;
}

const ALERT_MARKER = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\](?:[ \t]*\n|[ \t]+|$)/i;
/** A quote that opens with an alert marker: its kind and its blocks without the marker, else nothing. */
function alertOf(nodes: readonly Node[]): { kind: MarkdownAlertKind; body: Node[] } | undefined {
  const [first, ...rest] = nodes;
  const inlineNode = first?.token.type === 'paragraph_open' ? first.children[0] : undefined;
  const [marker, ...after] = inlineNode?.children ?? [];
  const match = marker?.token.type === 'text' ? ALERT_MARKER.exec(marker.token.content) : null;
  if (!first || !inlineNode || !marker || !match) return undefined;
  const remainder = marker.token.content.slice(match[0].length);
  const words = remainder ? [{ token: { ...marker.token, content: remainder } as Token, children: [] }, ...after]
    : after[0]?.token.type === 'softbreak' || after[0]?.token.type === 'hardbreak' ? after.slice(1) : after;
  const paragraph = words.length ? [{ token: first.token, children: [{ token: inlineNode.token, children: words }] }] : [];
  return { kind: match[1]!.toLowerCase() as MarkdownAlertKind, body: [...paragraph, ...rest] };
}

/** Sibling blocks; `first` is the space above the first, which a segment takes from the block before it. */
function blocks(nodes: readonly Node[], context: Context, first = 0): ReactNode[] {
  const { kit } = context;
  const { styles, text, Text = NativeText } = kit;
  let previous: Block | undefined;
  return nodes.map(({ token, children }, index) => {
    const block = blockOf(token.type);
    // An item's nested list follows its text as the desktop's does, with only the items' own space.
    const gap = previous === undefined ? first : context.item && block === 'list' ? 0 : blockGap(previous, block);
    previous = block;
    const space = BLOCK_SPACE[gap];
    switch (token.type) {
      case 'paragraph_open': {
        const image = kit.image && loneImage(children[0]?.children ?? []);
        const drawn = image && kit.image!(image);
        if (drawn) return <View key={index} style={space}>{drawn}</View>;
        const content = inline(children[0]?.children ?? [], context);
        return <Text key={index} {...text} {...textViewRoot(kit, content)} style={[context.quote ? styles.quoteText : styles.body, space]}>{content}</Text>;
      }
      case 'inline': {
        const content = inline(children, context);
        return <Text key={index} {...text} {...textViewRoot(kit, content)} style={[styles.body, space]}>{content}</Text>;
      }
      case 'heading_open': {
        const level = token.tag as MarkdownHeading;
        const content = inline(children[0]?.children ?? [], { ...context, around: level });
        return <Text key={index} accessibilityRole="header" {...text} {...textViewRoot(kit, content, 'header')} style={[styles.heading, styles[level], space]}>{content}</Text>;
      }
      case 'fence': case 'code_block': {
        const lang = token.info.trim().split(/\s+/)[0] ?? '';
        const source = token.content.replace(/\n$/, '');
        return <kit.CodeBlock key={index} lang={lang} code={source} highlighted={context.settled ? highlightCode(source, lang) : undefined} style={space} />;
      }
      case 'blockquote_open': {
        const alert = kit.alert && alertOf(children);
        if (kit.alert && alert) return <kit.alert.Frame key={index} kind={alert.kind} style={space}>{blocks(alert.body, { ...context, quote: false, item: false, room: context.room - kit.alert.inset })}</kit.alert.Frame>;
        return <View key={index} style={[styles.quote, space]}>{blocks(children, { ...context, quote: true, item: false, room: context.room - kit.quoteInset })}</View>;
      }
      case 'bullet_list_open': case 'ordered_list_open': return list(token, children, context, index, space);
      case 'table_open': return table(children, context, index, space);
      case 'hr': return <View key={index} style={[styles.rule, space]} />;
      default: return children.length ? <View key={index} style={space}>{blocks(children, context)}</View> : token.content ? <Text key={index} {...text} {...textViewRoot(kit, token.content)} style={[styles.body, space]}>{token.content}</Text> : null;
    }
  });
}

/** One markdown segment of a reply as views: its own parse, with the reply's link reference definitions it uses. */
export function markdownBlocks(segment: MarkdownSegment, kit: MarkdownKit, { gap, room, scale, bleed }: MarkdownPlace): ReactNode[] {
  return blocks(tree(segmentTokens(segment)), { kit, settled: segment.settled, around: 'body', room, scale, bleed, quote: false, item: false }, gap);
}

/** A code block's look: its scroller's padding, its text, optional line numbers and the highlight of each kind of run. */
export type MarkdownCodeLook = { scroll: StyleProp<ViewStyle>; text: TextStyle; lineNumber?: TextStyle; highlight: Readonly<Record<HighlightKind, TextStyle>> };

/**
 * A code block's lines in a sideways scroller, so a long line scrolls instead of wrapping:
 * highlighted runs once the block is settled, plain text while it streams.
 */
export function codeScroll({ code: source, highlighted, look, kit }: { code: string; highlighted?: readonly HighlightedLine[]; look: MarkdownCodeLook; kit: Pick<MarkdownKit, 'text' | 'longPress' | 'delayLongPress'> }): ReactNode {
  const lines: readonly HighlightedLine[] = highlighted ?? source.split('\n').map(line => [{ text: line }]);
  const width = String(lines.length).length;
  return <SideScroll contentStyle={look.scroll} onLongPress={kit.longPress} delayLongPress={kit.delayLongPress}>
    <NativeText {...kit.text} style={look.text}>
      {lines.map((runs, index) => <NativeText key={index}>
        {look.lineNumber ? <NativeText style={look.lineNumber}>{String(index + 1).padStart(width, ' ')}  </NativeText> : null}
        {runs.map((run, part) => run.kind ? <NativeText key={part} style={look.highlight[run.kind]}>{run.text}</NativeText> : run.text)}
        {index < lines.length - 1 ? '\n' : ''}
      </NativeText>)}
    </NativeText>
  </SideScroll>;
}
