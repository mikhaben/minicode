import { useMemo } from 'react';
import { ScrollView, StyleSheet, View, useWindowDimensions } from 'react-native';
import { SvgAst } from 'react-native-svg';
import { inspectSvgForPreview } from '@minicode/core';
import { RADIUS } from '@minicode/theme';
import { PreviewNotice, type PreviewTone } from './PreviewNotice';
import { drawnSafeSvg } from './visuals/Drawing';

export function SvgFilePreview({
  source,
  name,
  topPadding,
  bottomPadding,
  tone,
  onViewSource,
}: {
  source: string;
  name: string;
  topPadding: number;
  bottomPadding: number;
  tone: PreviewTone;
  onViewSource: () => void;
}) {
  const { width, height } = useWindowDimensions();
  const safety = useMemo(() => inspectSvgForPreview(source), [source]);
  const drawn = useMemo(
    () => (safety.ok ? drawnSafeSvg(source, { allowDimensionsFallback: true }) : undefined),
    [safety.ok, source],
  );
  const viewSource = [{ label: 'View source', primary: true, onPress: onViewSource }];

  if (!safety.ok) {
    return <PreviewNotice testID="svg-preview-blocked" alert message={safety.reason} topPadding={topPadding} bottomPadding={bottomPadding} tone={tone} actions={viewSource} />;
  }
  if (!drawn) {
    return <PreviewNotice testID="svg-preview-invalid" alert message="Could not render this SVG preview. Switch to Source to inspect it." topPadding={topPadding} bottomPadding={bottomPadding} tone={tone} actions={viewSource} />;
  }

  const scale = Math.min(Math.max(120, width - 48) / drawn.width, Math.max(120, height - topPadding - bottomPadding - 48) / drawn.height, 4);
  return (
    <ScrollView
      testID="svg-preview-canvas"
      maximumZoomScale={4}
      minimumZoomScale={1}
      centerContent
      contentContainerStyle={[styles.canvas, { paddingTop: topPadding, paddingBottom: bottomPadding }]}
    >
      <View
        accessible
        accessibilityRole="image"
        accessibilityLabel={`SVG preview of ${name}`}
        style={[styles.frame, { backgroundColor: tone.surface, borderColor: tone.border }]}
      >
        <SvgAst ast={drawn.ast} override={{ width: Math.max(1, Math.round(drawn.width * scale)), height: Math.max(1, Math.round(drawn.height * scale)) }} />
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  canvas: { flexGrow: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 16 },
  frame: { padding: 12, borderRadius: RADIUS.native.md, borderWidth: 1, overflow: 'hidden' },
});
