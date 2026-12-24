import { useMemo, type ReactNode } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View, type ColorValue, type TextStyle } from 'react-native';
import {
  inspectHtmlForPreview,
  parseStaticHtml,
  type StaticHtmlBlock,
  type StaticHtmlInline,
} from '@minicode/core';
import { RADIUS } from '@minicode/theme';

const HEADING_SIZES: Readonly<Record<1 | 2 | 3 | 4 | 5 | 6, number>> = {
  1: 24,
  2: 20,
  3: 18,
  4: 16,
  5: 15,
  6: 14,
};

function renderRuns(
  runs: readonly StaticHtmlInline[],
  baseStyle: TextStyle,
  mono: TextStyle,
  surface: ColorValue,
): ReactNode[] {
  return runs.map((run, index) => {
    const decorated: TextStyle[] = [baseStyle];
    if (run.bold) decorated.push(styles.bold);
    if (run.italic) decorated.push(styles.italic);
    if (run.strike) decorated.push(styles.strike);
    if (run.underline) decorated.push(styles.underline);
    if (run.code) decorated.push(mono, { backgroundColor: surface });
    if (run.mark) decorated.push({ backgroundColor: surface });
    return <Text key={index} style={decorated}>{run.text}</Text>;
  });
}

function renderBlock(
  block: StaticHtmlBlock,
  key: number,
  body: TextStyle,
  title: TextStyle,
  mono: TextStyle,
  surface: ColorValue,
  border: ColorValue,
): ReactNode {
  switch (block.kind) {
    case 'heading': {
      const size = HEADING_SIZES[block.level];
      const headingStyle: TextStyle = { ...body, ...title, fontSize: size, lineHeight: Math.round(size * 1.3), fontWeight: '600', textAlign: 'left' };
      return (
        <Text key={key} selectable accessibilityRole="header" style={styles.heading}>
          {renderRuns(block.runs, headingStyle, mono, surface)}
        </Text>
      );
    }
    case 'paragraph':
      return (
        <Text key={key} selectable style={styles.paragraph}>
          {renderRuns(block.runs, body, mono, surface)}
        </Text>
      );
    case 'quote':
      return (
        <View key={key} style={[styles.quote, { borderLeftColor: border }]}>
          {block.blocks.map((child, idx) => renderBlock(child, idx, body, title, mono, surface, border))}
        </View>
      );
    case 'code':
      return (
        <ScrollView key={key} horizontal style={[styles.codeBox, { backgroundColor: surface, borderColor: border }]} contentContainerStyle={styles.codeInner}>
          <Text selectable style={mono}>{block.text}</Text>
        </ScrollView>
      );
    case 'list':
      return (
        <View key={key} style={styles.list}>
          {block.items.map((item, idx) => (
            <View key={idx} style={styles.listRow}>
              <Text style={[body, styles.listMarker]}>{block.ordered ? `${idx + 1}.` : '\u2022'}</Text>
              <Text selectable style={styles.listText}>{renderRuns(item, body, mono, surface)}</Text>
            </View>
          ))}
        </View>
      );
    case 'table':
      return (
        <ScrollView key={key} horizontal style={styles.tableScroll}>
          <View style={[styles.table, { borderColor: border }]}>
            {block.rows.map((row, rowIndex) => (
              <View
                key={rowIndex}
                style={[
                  styles.tableRow,
                  rowIndex > 0 && { borderTopWidth: 1, borderTopColor: border },
                  row.header && { backgroundColor: surface },
                ]}
              >
                {row.cells.map((cell, cellIndex) => (
                  <Text
                    key={cellIndex}
                    selectable
                    style={[
                      body,
                      styles.tableCell,
                      cellIndex > 0 && { borderLeftWidth: 1, borderLeftColor: border },
                      row.header && styles.bold,
                    ]}
                  >
                    {cell || ' '}
                  </Text>
                ))}
              </View>
            ))}
          </View>
        </ScrollView>
      );
    case 'rule':
      return <View key={key} style={[styles.rule, { backgroundColor: border }]} />;
  }
}

export function StaticHtmlPreview({
  source,
  topPadding,
  bottomPadding,
  title,
  body,
  mono,
  surface,
  border,
  accent,
  accentText,
  onViewSource,
  htmlRenderer,
}: {
  source: string;
  topPadding: number;
  bottomPadding: number;
  title: TextStyle;
  body: TextStyle;
  mono: TextStyle;
  surface: ColorValue;
  border: ColorValue;
  accent: ColorValue;
  accentText: ColorValue;
  onViewSource: () => void;
  htmlRenderer?: (props: { html: string; onError: (message: string) => void }) => ReactNode;
}) {
  const safety = useMemo(() => inspectHtmlForPreview(source), [source]);
  const document = useMemo(() => (safety.ok ? parseStaticHtml(source) : undefined), [safety.ok, source]);

  if (!safety.ok) {
    return (
      <View testID="html-preview-blocked" style={[styles.center, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
        <Text accessibilityRole="alert" style={[body, styles.message]}>{safety.reason}</Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="View source"
          onPress={onViewSource}
          style={[styles.button, { backgroundColor: accent }]}
        >
          <Text style={[styles.buttonText, { color: accentText }]}>View source</Text>
        </Pressable>
      </View>
    );
  }

  if (htmlRenderer) {
    return (
      <View testID="html-preview-custom" style={[styles.customWrap, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
        {htmlRenderer({ html: source, onError: onViewSource })}
      </View>
    );
  }

  if (!document || (!document.title && document.blocks.length === 0)) {
    return (
      <View testID="html-preview-empty" style={[styles.center, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
        <Text style={[body, styles.message]}>This HTML file has no visible static content.</Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="View source"
          onPress={onViewSource}
          style={[styles.button, { backgroundColor: accent }]}
        >
          <Text style={[styles.buttonText, { color: accentText }]}>View source</Text>
        </Pressable>
      </View>
    );
  }

  return (
    <ScrollView
      testID="html-preview-static"
      contentContainerStyle={[styles.doc, { paddingTop: topPadding, paddingBottom: bottomPadding }]}
    >
      {document.title ? (
        <View style={[styles.titleBar, { borderBottomColor: border }]}>
          <Text selectable style={[title, styles.docTitle]}>{document.title}</Text>
        </View>
      ) : null}
      {document.blocks.map((block, index) => renderBlock(block, index, body, title, mono, surface, border))}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 24, gap: 14 },
  message: { textAlign: 'center' },
  button: { paddingHorizontal: 16, paddingVertical: 10, borderRadius: RADIUS.native.pill, minHeight: 40, justifyContent: 'center' },
  buttonText: { fontSize: 14, fontWeight: '600' },
  customWrap: { flex: 1 },
  doc: { paddingHorizontal: 16, gap: 12 },
  titleBar: { paddingBottom: 10, borderBottomWidth: 1, marginBottom: 4 },
  docTitle: { textAlign: 'left', fontSize: 13, opacity: 0.75 },
  heading: { marginTop: 6 },
  paragraph: { lineHeight: 22 },
  bold: { fontWeight: '600' },
  italic: { fontStyle: 'italic' },
  strike: { textDecorationLine: 'line-through' },
  underline: { textDecorationLine: 'underline' },
  quote: { borderLeftWidth: 3, paddingLeft: 12, gap: 8 },
  codeBox: { borderRadius: RADIUS.native.sm, borderWidth: 1 },
  codeInner: { padding: 12 },
  list: { gap: 6 },
  listRow: { flexDirection: 'row', alignItems: 'flex-start', gap: 8 },
  listMarker: { minWidth: 18, textAlign: 'right' },
  listText: { flex: 1, lineHeight: 22 },
  tableScroll: { alignSelf: 'stretch' },
  table: { borderWidth: 1, borderRadius: RADIUS.native.sm, overflow: 'hidden' },
  tableRow: { flexDirection: 'row' },
  tableCell: { minWidth: 96, paddingHorizontal: 10, paddingVertical: 8 },
  rule: { height: 1, marginVertical: 4 },
});
