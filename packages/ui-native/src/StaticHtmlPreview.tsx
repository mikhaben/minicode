import { useMemo, type ReactNode } from 'react';
import { ScrollView, StyleSheet, Text, View, type TextStyle } from 'react-native';
import { inspectHtmlForPreview, parseStaticHtml, type StaticHtmlBlock, type StaticHtmlInline } from '@minicode/core';
import { RADIUS } from '@minicode/theme';
import { PreviewNotice, type PreviewTone } from './PreviewNotice';

const HEADING_SIZES = [24, 20, 18, 16, 15, 14] as const;

function renderRuns(runs: readonly StaticHtmlInline[], base: TextStyle, tone: PreviewTone): ReactNode[] {
  return runs.map((run, index) => (
    <Text
      key={index}
      style={[
        base,
        run.bold && styles.bold,
        run.italic && styles.italic,
        run.strike && styles.strike,
        run.underline && styles.underline,
        run.code && tone.mono,
        (run.code || run.mark) && { backgroundColor: tone.surface },
      ]}
    >
      {run.text}
    </Text>
  ));
}

function renderBlock(block: StaticHtmlBlock, key: number, tone: PreviewTone): ReactNode {
  switch (block.kind) {
    case 'heading': {
      const size = HEADING_SIZES[block.level - 1] ?? 16;
      const style: TextStyle = { ...tone.body, ...tone.title, fontSize: size, lineHeight: Math.round(size * 1.3), fontWeight: '600', textAlign: 'left' };
      return <Text key={key} selectable accessibilityRole="header" style={styles.heading}>{renderRuns(block.runs, style, tone)}</Text>;
    }
    case 'paragraph':
      return <Text key={key} selectable style={styles.paragraph}>{renderRuns(block.runs, tone.body, tone)}</Text>;
    case 'quote':
      return <View key={key} style={[styles.quote, { borderLeftColor: tone.border }]}>{block.blocks.map((child, idx) => renderBlock(child, idx, tone))}</View>;
    case 'code':
      return (
        <ScrollView key={key} horizontal style={[styles.codeBox, { backgroundColor: tone.surface, borderColor: tone.border }]} contentContainerStyle={styles.codeInner}>
          <Text selectable style={tone.mono}>{block.text}</Text>
        </ScrollView>
      );
    case 'list':
      return (
        <View key={key} style={styles.list}>
          {block.items.map((item, idx) => (
            <View key={idx} style={styles.listRow}>
              <Text style={[tone.body, styles.listMarker]}>{block.ordered ? `${idx + 1}.` : '\u2022'}</Text>
              <Text selectable style={styles.listText}>{renderRuns(item, tone.body, tone)}</Text>
            </View>
          ))}
        </View>
      );
    case 'table':
      return (
        <ScrollView key={key} horizontal style={styles.tableScroll}>
          <View style={[styles.table, { borderColor: tone.border }]}>
            {block.rows.map((row, rowIndex) => (
              <View key={rowIndex} style={[styles.tableRow, rowIndex > 0 && { borderTopWidth: 1, borderTopColor: tone.border }, row.header && { backgroundColor: tone.surface }]}>
                {row.cells.map((cell, cellIndex) => (
                  <Text key={cellIndex} selectable style={[tone.body, styles.tableCell, cellIndex > 0 && { borderLeftWidth: 1, borderLeftColor: tone.border }, row.header && styles.bold]}>
                    {cell || ' '}
                  </Text>
                ))}
              </View>
            ))}
          </View>
        </ScrollView>
      );
    case 'rule':
      return <View key={key} style={[styles.rule, { backgroundColor: tone.border }]} />;
  }
}

export function StaticHtmlPreview({
  source,
  topPadding,
  bottomPadding,
  tone,
  onViewSource,
}: {
  source: string;
  topPadding: number;
  bottomPadding: number;
  tone: PreviewTone;
  onViewSource: () => void;
}) {
  const safety = useMemo(() => inspectHtmlForPreview(source), [source]);
  const doc = useMemo(() => (safety.ok ? parseStaticHtml(source) : undefined), [safety.ok, source]);
  const viewSource = [{ label: 'View source', primary: true, onPress: onViewSource }];

  if (!safety.ok) {
    return <PreviewNotice testID="html-preview-blocked" alert message={safety.reason} topPadding={topPadding} bottomPadding={bottomPadding} tone={tone} actions={viewSource} />;
  }
  if (!doc || (!doc.title && !doc.blocks.length)) {
    return <PreviewNotice testID="html-preview-empty" message="This HTML file has no visible static content." topPadding={topPadding} bottomPadding={bottomPadding} tone={tone} actions={viewSource} />;
  }

  return (
    <ScrollView testID="html-preview-static" contentContainerStyle={[styles.doc, { paddingTop: topPadding, paddingBottom: bottomPadding }]}>
      {doc.title ? <View style={[styles.titleBar, { borderBottomColor: tone.border }]}><Text selectable style={[tone.title, styles.docTitle]}>{doc.title}</Text></View> : null}
      {doc.blocks.map((block, index) => renderBlock(block, index, tone))}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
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
